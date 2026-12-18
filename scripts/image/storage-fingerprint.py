#!/usr/bin/env python3
"""Canonical STORAGE fingerprinting and fail-closed grow-check reference verification.

Standard library only. Computes a deterministic SHA-256 fingerprint of an SD image's
STORAGE partition (MBR/GPT partition table, ext4 superblock geometry, and every file,
directory, symlink, mode, owner, and content hash), normalizing only the verified
single `NAME=<image_hostname(model)>` line in
`.pocket-seed/.config/autostart/pocket-ui-image-defaults`.
"""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import stat
import struct
import subprocess
import sys
import tempfile
import zlib

sys.dont_write_bytecode = True

VALID_FAMILIES = ('H700', 'SM8250', 'SM8550', 'RK3566', 'RK3566A', 'RK3326', 'RK3576', 'SM4450')
ALLOWED_HOSTNAME_PATH = '.pocket-seed/.config/autostart/pocket-ui-image-defaults'
REQUIRED_SUPERBLOCK_KEYS = (
    'Filesystem volume name',
    'Filesystem revision #',
    'Filesystem features',
    'Filesystem state',
    'Inode count',
    'Block count',
    'Reserved block count',
    'Free blocks',
    'Free inodes',
    'First block',
    'Block size',
    'Fragment size',
    'Blocks per group',
    'Fragments per group',
    'Inodes per group',
    'Inode blocks per group',
    'First inode',
    'Inode size',
)
OPTIONAL_SUPERBLOCK_KEYS = (
    'Filesystem flags',
    'Default mount options',
    'Overhead clusters',
    'Group descriptor size',
    'Reserved GDT blocks',
    'RAID stride',
    'RAID stripe width',
    'Flex block group size',
    'Reserved blocks uid',
    'Reserved blocks gid',
    'Required extra isize',
    'Desired extra isize',
    'Default directory hash',
    'Checksum type',
    'Journal inode',
    'Journal features',
    'Total journal size',
    'Total journal blocks',
    'Max transaction length',
    'Fast commit length',
)
HEX64_RE = re.compile(r'^[0-9a-f]{64}$')
MODEL_RE = re.compile(r'^[a-z0-9-]+$')


def _raise_oserror(exc):
    raise exc


def _find_tool(name: str):
    found = shutil.which(name)
    if found:
        return found
    for prefix in ('/usr/sbin', '/sbin', '/usr/bin', '/bin'):
        cand = Path(prefix) / name
        if cand.is_file() and os.access(cand, os.X_OK):
            return str(cand)
    return None


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open('rb') as f:
        for chunk in iter(lambda: f.read(1 << 20), b''):
            h.update(chunk)
    return h.hexdigest()


def sha256_slice(path: Path, offset: int, length: int) -> str:
    h = hashlib.sha256()
    with path.open('rb') as f:
        f.seek(offset)
        rem = length
        while rem > 0:
            chunk = f.read(min(1 << 20, rem))
            if not chunk:
                raise ValueError(f'{path.name}: truncated inside partition slice (short by {rem} bytes)')
            h.update(chunk)
            rem -= len(chunk)
    return h.hexdigest()


def image_hostname(model: str) -> str:
    """Matches scripts/image/pins.sh image_hostname."""
    if not model or model == 'rp-mini-v2':
        return 'pocket-mini-v2'
    return f'pocket-{model}'


def normalize_image_defaults(raw: bytes, model: str):
    """Validate and normalize only the single LF-terminated NAME=<hostname> line in pocket-ui-image-defaults."""
    try:
        text = raw.decode('utf-8')
    except UnicodeDecodeError as exc:
        return False, None, f'non-utf8 {ALLOWED_HOSTNAME_PATH}: {exc}'
    want_line = f'NAME={image_hostname(model)}'
    # Split strictly on LF so CRLF or non-LF line breaks are never silently equated to LF.
    lines = text.split('\n')
    name_indices = [i for i, ln in enumerate(lines) if ln.startswith('NAME=')]
    if len(name_indices) != 1:
        return False, None, f'{ALLOWED_HOSTNAME_PATH}: expected 1 NAME= line, found {len(name_indices)}'
    idx = name_indices[0]
    actual = lines[idx]
    if '\r' in actual:
        return False, None, f'{ALLOWED_HOSTNAME_PATH}: CRLF line ending not allowed on NAME= line'
    if actual != want_line:
        return False, None, f'{ALLOWED_HOSTNAME_PATH}: hostname mismatch (got {actual!r}, want {want_line!r})'
    lines[idx] = 'NAME=@MODEL_HOSTNAME@'
    return True, '\n'.join(lines).encode('utf-8'), None


def _format_gpt_guid(raw: bytes) -> str:
    d1, d2, d3 = struct.unpack('<IHH', raw[:8])
    d4 = raw[8:10].hex().upper()
    d5 = raw[10:16].hex().upper()
    return f'{d1:08X}-{d2:04X}-{d3:04X}-{d4}-{d5}'


def parse_partition_table(header: bytes) -> dict:
    """Parse MBR (dos) or GPT partition table from disk header bytes; fail closed on invalid tables."""
    if len(header) < 512:
        raise ValueError(f'image header too short for partition table ({len(header)} bytes)')
    if header[510:512] != b'\x55\xaa':
        raise ValueError('invalid partition table: missing 0x55AA MBR signature')

    mbr_entries = []
    for i in range(4):
        off = 446 + i * 16
        boot_ind, _, _, _, ptype, _, _, _, start_lba, size_lba = struct.unpack_from('<BBBBBBBBII', header, off)
        mbr_entries.append((boot_ind, ptype, start_lba, size_lba))

    is_gpt = any(ptype == 0xEE and size_lba > 0 for _, ptype, _, size_lba in mbr_entries)
    if is_gpt:
        if len(header) < 1024 or header[512:520] != b'EFI PART':
            raise ValueError('protective MBR without valid GPT header at LBA 1')
        (sig, _rev, hdr_size, hdr_crc, _rsv, my_lba, _alt_lba,
         first_usable, last_usable, _disk_guid, part_lba,
         num_entries, entry_size, array_crc) = struct.unpack_from('<8sIIIIQQQQ16sQIII', header, 512)
        if sig != b'EFI PART' or hdr_size < 92 or hdr_size > 512 or my_lba != 1:
            raise ValueError('malformed GPT header')
        if first_usable == 0 or last_usable < first_usable:
            raise ValueError(f'malformed GPT usable LBA range ({first_usable}..{last_usable})')
        if num_entries < 2 or entry_size < 128 or part_lba < 2:
            raise ValueError('malformed GPT partition array descriptor')
        hdr_buf = bytearray(header[512:512 + hdr_size])
        hdr_buf[16:20] = b'\x00\x00\x00\x00'
        if (zlib.crc32(hdr_buf) & 0xFFFFFFFF) != hdr_crc:
            raise ValueError('corrupt GPT header CRC32')
        arr_off = part_lba * 512
        arr_len = num_entries * entry_size
        if len(header) < arr_off + arr_len:
            raise ValueError(f'GPT partition array extends beyond read header ({arr_off + arr_len} > {len(header)})')
        arr = header[arr_off:arr_off + arr_len]
        if (zlib.crc32(arr) & 0xFFFFFFFF) != array_crc:
            raise ValueError('corrupt GPT partition array CRC32')
        parts = []
        p1 = None
        p2 = None
        for i in range(num_entries):
            e = arr[i * entry_size:(i + 1) * entry_size]
            type_guid = e[:16]
            if type_guid == b'\x00' * 16:
                continue
            first_lba, last_lba, attrs = struct.unpack_from('<QQQ', e, 32)
            if first_lba == 0 or last_lba < first_lba:
                raise ValueError(f'invalid GPT partition {i + 1} range ({first_lba}..{last_lba})')
            if first_lba < first_usable or last_lba > last_usable:
                raise ValueError(
                    f'GPT partition {i + 1} ({first_lba}..{last_lba}) outside usable range ({first_usable}..{last_usable})'
                )
            name = e[56:128].decode('utf-16le', errors='replace').split('\x00', 1)[0]
            info = {
                'slot': i + 1,
                'start': first_lba,
                'size': last_lba - first_lba + 1,
                'type': _format_gpt_guid(type_guid),
                'name': name,
                'attrs': attrs,
            }
            parts.append(info)
            if i == 0:
                p1 = info
            elif i == 1:
                p2 = info
        if len(parts) < 2 or p1 is None or p2 is None:
            raise ValueError('GPT partition table must have valid partitions 1 and 2')
        ordered_gpt = sorted(parts, key=lambda x: (x['start'], x['slot']))
        for a, b in zip(ordered_gpt, ordered_gpt[1:]):
            if a['start'] + a['size'] > b['start']:
                raise ValueError(f"GPT partition table has overlapping partitions (slot {a['slot']} and slot {b['slot']})")
        return {
            'scheme': 'gpt',
            'partition_count': len(parts),
            'first_usable_lba': first_usable,
            'last_usable_lba': last_usable,
            'partitions': parts,
            'p1_start': p1['start'],
            'p1_size': p1['size'],
            'p1_type': p1['type'],
            'p1_name': p1['name'],
            'p2_start': p2['start'],
            'p2_size': p2['size'],
            'p2_type': p2['type'],
            'p2_name': p2['name'],
        }

    active = [(idx + 1, boot_ind, ptype, start_lba, size_lba)
              for idx, (boot_ind, ptype, start_lba, size_lba) in enumerate(mbr_entries)
              if ptype != 0 and size_lba > 0]
    p1_entry = mbr_entries[0]
    p2_entry = mbr_entries[1]
    if len(active) < 2 or p1_entry[1] == 0 or p1_entry[2] == 0 or p1_entry[3] == 0:
        raise ValueError('MBR partition table has no valid partition 1')
    if p2_entry[1] == 0 or p2_entry[2] == 0 or p2_entry[3] == 0:
        raise ValueError('MBR partition table has no valid partition 2')
    for slot, _boot_ind, _ptype, start_lba, _size_lba in active:
        if start_lba == 0:
            raise ValueError(f'MBR partition {slot} starts at LBA 0 (overlaps MBR)')
    ordered_mbr = sorted(active, key=lambda x: (x[3], x[0]))
    for (s1, _, _, st1, sz1), (s2, _, _, st2, _sz2) in zip(ordered_mbr, ordered_mbr[1:]):
        if st1 + sz1 > st2:
            raise ValueError(f'MBR partition table has overlapping partitions (slot {s1} and slot {s2})')
    mbr_parts = [
        {
            'slot': slot,
            'bootable': boot_ind == 0x80,
            'boot_ind': boot_ind,
            'type': f'0x{ptype:02x}',
            'start': start_lba,
            'size': size_lba,
        }
        for slot, boot_ind, ptype, start_lba, size_lba in active
    ]
    return {
        'scheme': 'dos',
        'partition_count': len(mbr_parts),
        'partitions': mbr_parts,
        'p1_start': p1_entry[2],
        'p1_size': p1_entry[3],
        'p1_type': f'0x{p1_entry[1]:02x}',
        'p1_bootable': p1_entry[0] == 0x80,
        'p2_start': p2_entry[2],
        'p2_size': p2_entry[3],
        'p2_type': f'0x{p2_entry[1]:02x}',
    }


def _read_exact(stream, count: int) -> bytes:
    buf = bytearray()
    while len(buf) < count:
        chunk = stream.read(count - len(buf))
        if not chunk:
            break
        buf.extend(chunk)
    return bytes(buf)


def _read_image_header(stream, image_name: str) -> bytes:
    header = _read_exact(stream, 34 * 512)
    if len(header) < 512:
        raise ValueError(f'{image_name}: truncated before MBR header ({len(header)} bytes)')
    if len(header) >= 1024 and header[512:520] == b'EFI PART':
        _, _, _, _, _, _, _, _, _, _, part_lba, num_entries, entry_size, _ = struct.unpack_from(
            '<8sIIIIQQQQ16sQIII', header, 512
        )
        need = part_lba * 512 + num_entries * entry_size
        if need > 1 << 20:
            raise ValueError(f'{image_name}: GPT partition array unexpectedly large ({need} bytes)')
        if need > len(header):
            header += _read_exact(stream, need - len(header))
    return header


def read_partition_table_from_image(image_path: Path) -> dict:
    if image_path.name.endswith('.xz'):
        xz = _find_tool('xz')
        if not xz:
            raise ValueError('xz unavailable to read compressed image')
        proc = subprocess.Popen([xz, '-dc', str(image_path)], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            header = _read_image_header(proc.stdout, image_path.name)
            return parse_partition_table(header)
        finally:
            proc.stdout.close()
            proc.terminate()
            proc.wait()
    with image_path.open('rb') as src:
        header = _read_image_header(src, image_path.name)
        return parse_partition_table(header)


def extract_p2_from_image(image_path: Path, out_p2: Path) -> dict:
    def _extract_stream(stream):
        header = _read_image_header(stream, image_path.name)
        pt = parse_partition_table(header)
        offset = pt['p2_start'] * 512
        length = pt['p2_size'] * 512
        pos = len(header)
        with out_p2.open('wb') as dst:
            rem_read = length
            if offset < pos:
                overlap = header[offset:min(pos, offset + rem_read)]
                dst.write(overlap)
                rem_read -= len(overlap)
            elif offset > pos:
                rem_skip = offset - pos
                while rem_skip > 0:
                    chunk = stream.read(min(1 << 20, rem_skip))
                    if not chunk:
                        raise ValueError(f'{image_path.name}: truncated before p2 offset {offset}')
                    rem_skip -= len(chunk)
            while rem_read > 0:
                chunk = stream.read(min(1 << 20, rem_read))
                if not chunk:
                    raise ValueError(f'{image_path.name}: truncated inside p2 (short by {rem_read} bytes)')
                dst.write(chunk)
                rem_read -= len(chunk)
        return pt

    if image_path.name.endswith('.xz'):
        xz = _find_tool('xz')
        if not xz:
            raise ValueError('xz unavailable to extract compressed image')
        proc = subprocess.Popen([xz, '-dc', str(image_path)], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            return _extract_stream(proc.stdout)
        finally:
            proc.stdout.close()
            proc.terminate()
            proc.wait()
    with image_path.open('rb') as src:
        return _extract_stream(src)


def inspect_ext4_superblock(p2_path: Path):
    dumpe2fs = _find_tool('dumpe2fs')
    if not dumpe2fs:
        return None, 'dumpe2fs unavailable'
    proc = subprocess.run([dumpe2fs, '-h', str(p2_path)], capture_output=True, text=True)
    if proc.returncode != 0:
        return None, f'dumpe2fs failed (rc={proc.returncode}): {proc.stderr.strip()[:200]}'
    wanted = {}
    all_keys = REQUIRED_SUPERBLOCK_KEYS + OPTIONAL_SUPERBLOCK_KEYS
    for line in proc.stdout.splitlines():
        for key in all_keys:
            if line.startswith(key + ':'):
                val = ' '.join(line.split(':', 1)[1].split())
                if val:
                    wanted[key] = val
                break
    missing = [k for k in REQUIRED_SUPERBLOCK_KEYS if k not in wanted]
    if missing:
        return None, f'dumpe2fs output missing required fields: {", ".join(missing)}'
    return wanted, None


def inspect_ext4_inodes(p2_path: Path, dir_rels: list):
    """Query real ext4 inode numbers for all regular files via a single debugfs ls -p batch.

    Needed because `debugfs rdump` duplicates hardlinked files into separate host inodes.
    Returns (inodes_by_rel: dict[str, int] | None, error: str | None).
    """
    debugfs = _find_tool('debugfs')
    if not debugfs:
        return None, 'debugfs unavailable to inspect ext4 hardlink inodes'
    ordered_dirs = [''] + sorted(d for d in set(dir_rels) if d)
    cmd_lines = []
    for d in ordered_dirs:
        if any(ch in d for ch in ('\n', '\r', '\0')):
            return None, f'unsafe directory name for debugfs inspection: {d!r}'
        abs_dir = '/' if not d else '/' + d
        escaped = abs_dir.replace('\\', '\\\\').replace('"', '\\"')
        cmd_lines.append(f'ls -p "{escaped}"\n')
    with tempfile.NamedTemporaryFile(mode='w', prefix='p2-ls-', suffix='.cmds', delete=False, encoding='utf-8') as f:
        cmd_path = Path(f.name)
        f.writelines(cmd_lines)
    try:
        proc = subprocess.run([debugfs, '-f', str(cmd_path), str(p2_path)], capture_output=True, text=True)
    finally:
        if cmd_path.exists():
            cmd_path.unlink()
    if proc.returncode != 0:
        return None, f'debugfs ls -p failed (rc={proc.returncode}): {proc.stderr.strip()[:200]}'

    inodes = {}
    dir_idx = -1
    for line in proc.stdout.splitlines():
        if line.startswith('debugfs: ls -p '):
            dir_idx += 1
            if dir_idx >= len(ordered_dirs):
                return None, 'unexpected extra debugfs ls -p section'
            continue
        if not line.startswith('/') or not line.endswith('/') or dir_idx < 0:
            continue
        parts = line.split('/')
        if len(parts) != 8:
            continue
        ino_s, mode_s, _uid_s, _gid_s, name, _size_s = parts[1:7]
        if name in ('', '.', '..'):
            continue
        try:
            ino = int(ino_s)
            mode = int(mode_s, 8)
        except ValueError:
            continue
        if ino <= 0:
            continue
        if stat.S_ISREG(mode):
            cur_dir = ordered_dirs[dir_idx]
            rel = f'{cur_dir}/{name}' if cur_dir else name
            inodes[rel] = ino
    if dir_idx + 1 != len(ordered_dirs):
        return None, f'debugfs ls -p returned {dir_idx + 1} directories, expected {len(ordered_dirs)}'
    return inodes, None


def fingerprint_storage_dir(storage_dir: Path, family: str, version: str, model: str,
                            geometry=None, source_kind='dir', ext4_p2_path=None):
    result = {
        'ok': False,
        'family': family,
        'version': version,
        'model': model,
        'source_kind': source_kind,
        'geometry': dict(geometry) if isinstance(geometry, dict) else {},
        'entries': {},
        'canonical_sha256': None,
        'error': None,
    }
    if not storage_dir.is_dir():
        result['error'] = f'missing storage directory: {storage_dir}'
        return result

    entries = {}
    dir_rels = []
    reg_stat_inodes = {}
    saw_defaults = False
    try:
        for root, dirs, files in os.walk(storage_dir, followlinks=False, onerror=_raise_oserror):
            dirs.sort()
            files.sort()
            rpath = Path(root)
            for name in dirs + files:
                p = rpath / name
                rel = p.relative_to(storage_dir).as_posix()
                st = os.lstat(p)
                mode = oct(stat.S_IMODE(st.st_mode))
                uid = st.st_uid
                gid = st.st_gid
                if stat.S_ISLNK(st.st_mode):
                    entries[rel] = {
                        'kind': 'symlink',
                        'mode': mode,
                        'uid': uid,
                        'gid': gid,
                        'target': os.readlink(p),
                    }
                elif stat.S_ISDIR(st.st_mode):
                    dir_rels.append(rel)
                    entries[rel] = {
                        'kind': 'dir',
                        'mode': mode,
                        'uid': uid,
                        'gid': gid,
                    }
                elif stat.S_ISREG(st.st_mode):
                    reg_stat_inodes[rel] = ((st.st_dev, st.st_ino), st.st_nlink)
                    if rel == ALLOWED_HOSTNAME_PATH:
                        saw_defaults = True
                        raw = p.read_bytes()
                        ok, canon, err = normalize_image_defaults(raw, model)
                        if not ok:
                            result['error'] = err
                            return result
                        entries[rel] = {
                            'kind': 'file',
                            'mode': mode,
                            'uid': uid,
                            'gid': gid,
                            'sha256': sha256_bytes(canon),
                        }
                        result['verified_hostname'] = image_hostname(model)
                    else:
                        entries[rel] = {
                            'kind': 'file',
                            'mode': mode,
                            'uid': uid,
                            'gid': gid,
                            'size': st.st_size,
                            'sha256': sha256_file(p),
                        }
                else:
                    result['error'] = f'unsupported inode type at {rel}'
                    return result
    except OSError as exc:
        result['error'] = f'storage walk error: {exc}'
        return result

    if not entries:
        result['error'] = f'empty storage directory: {storage_dir}'
        return result
    if not saw_defaults:
        result['error'] = f'missing required {ALLOWED_HOSTNAME_PATH}'
        return result

    # Hardlink identity (nlink > 1 grouping): use real ext4 inodes when p2 is available (since
    # debugfs rdump breaks hardlinks), and fall back to host lstat (st_dev, st_ino, st_nlink)
    # for direct directory trees.
    if ext4_p2_path is not None:
        ext4_inodes, ino_err = inspect_ext4_inodes(ext4_p2_path, dir_rels)
        if ino_err or ext4_inodes is None:
            result['error'] = f'ext4 hardlink inspection failed: {ino_err or "empty"}'
            return result
        groups = {}
        for rel in sorted(reg_stat_inodes):
            ino = ext4_inodes.get(rel)
            if ino is None:
                result['error'] = f'ext4 inode lookup missing regular file: {rel}'
                return result
            groups.setdefault(ino, []).append(rel)
        for rels in groups.values():
            if len(rels) > 1:
                canon_group = min(rels)
                for rel in rels:
                    entries[rel]['hardlink_group'] = canon_group
                    entries[rel]['nlink'] = len(rels)
    else:
        groups = {}
        for rel, (dev_ino, nlink) in sorted(reg_stat_inodes.items()):
            if nlink > 1:
                groups.setdefault(dev_ino, []).append((rel, nlink))
        for members in groups.values():
            rels = [r for r, _ in members]
            if len(rels) > 1:
                canon_group = min(rels)
                for rel, nlink in members:
                    entries[rel]['hardlink_group'] = canon_group
                    entries[rel]['nlink'] = nlink
            else:
                rel, nlink = members[0]
                entries[rel]['nlink'] = nlink

    payload = {
        'format': 1,
        'family': family,
        'version': version,
        'geometry': result['geometry'],
        'entries': entries,
    }
    blob = json.dumps(payload, sort_keys=True, separators=(',', ':')).encode('utf-8')
    result['entries'] = entries
    result['canonical_sha256'] = sha256_bytes(blob)
    result['ok'] = True
    return result


def fingerprint_p2_and_dir(p2_path: Path, storage_dir, family: str, version: str, model: str,
                           partition_table=None, source_kind='p2-ext4'):
    geo = {}
    if partition_table is not None:
        geo['partition_table'] = partition_table
        geo['p2_start'] = partition_table['p2_start']
        geo['p2_size'] = partition_table['p2_size']
    result = {
        'ok': False,
        'family': family,
        'version': version,
        'model': model,
        'source_kind': source_kind,
        'geometry': geo,
        'entries': {},
        'raw_sha256': None,
        'canonical_sha256': None,
        'error': None,
    }
    if not p2_path.is_file() or p2_path.stat().st_size == 0:
        result['error'] = f'missing or empty p2 file: {p2_path}'
        return result
    p2_bytes = p2_path.stat().st_size
    if partition_table is not None and p2_bytes != partition_table['p2_size'] * 512:
        result['error'] = f"p2 byte size {p2_bytes} != partition table size {partition_table['p2_size'] * 512}"
        return result
    geo['p2_bytes'] = p2_bytes
    raw_sha = sha256_file(p2_path)
    sb, sb_err = inspect_ext4_superblock(p2_path)
    if sb_err or not sb:
        result['error'] = f'ext4 superblock inspection failed: {sb_err or "empty"}'
        return result
    geo['superblock'] = sb

    if storage_dir is not None:
        sub = fingerprint_storage_dir(
            storage_dir, family, version, model,
            geometry=geo, source_kind=source_kind, ext4_p2_path=p2_path,
        )
        sub['raw_sha256'] = raw_sha
        return sub

    debugfs = _find_tool('debugfs')
    if not debugfs:
        result['error'] = 'debugfs unavailable to inspect ext4 STORAGE'
        return result
    with tempfile.TemporaryDirectory(prefix='p2-rdump-') as tmp:
        dump_dir = Path(tmp) / 'root'
        dump_dir.mkdir()
        proc = subprocess.run([debugfs, '-R', f'rdump / {dump_dir}', str(p2_path)], capture_output=True, text=True)
        if proc.returncode != 0:
            result['error'] = f'debugfs rdump failed: {proc.stderr.strip()[:200]}'
            return result
        sub = fingerprint_storage_dir(
            dump_dir, family, version, model,
            geometry=geo, source_kind=source_kind, ext4_p2_path=p2_path,
        )
        sub['raw_sha256'] = raw_sha
        return sub


def fingerprint_image(img_path: Path, p2_path, storage_dir, family: str, version: str, model: str,
                      expected_p2_start=None):
    try:
        if p2_path is not None:
            pt = read_partition_table_from_image(img_path)
            if expected_p2_start is not None and pt['p2_start'] != expected_p2_start:
                raise ValueError(f"partition 2 start {pt['p2_start']} != expected {expected_p2_start}")
            if not img_path.name.endswith('.xz'):
                if not p2_path.is_file():
                    raise ValueError(f'missing p2 file: {p2_path}')
                want_len = pt['p2_size'] * 512
                if p2_path.stat().st_size != want_len:
                    raise ValueError(f'p2 size {p2_path.stat().st_size} != partition 2 size {want_len}')
                img_p2_sha = sha256_slice(img_path, pt['p2_start'] * 512, want_len)
                p2_sha = sha256_file(p2_path)
                if img_p2_sha != p2_sha:
                    raise ValueError('p2 file bytes differ from image partition 2')
            return fingerprint_p2_and_dir(
                p2_path, storage_dir, family, version, model, partition_table=pt, source_kind='image'
            )
        with tempfile.TemporaryDirectory(prefix='p2-extract-') as tmp:
            extracted = Path(tmp) / 'p2.ext4'
            pt = extract_p2_from_image(img_path, extracted)
            if expected_p2_start is not None and pt['p2_start'] != expected_p2_start:
                raise ValueError(f"partition 2 start {pt['p2_start']} != expected {expected_p2_start}")
            return fingerprint_p2_and_dir(
                extracted, storage_dir, family, version, model, partition_table=pt, source_kind='image'
            )
    except Exception as exc:
        return {
            'ok': False,
            'family': family,
            'version': version,
            'model': model,
            'source_kind': 'image',
            'geometry': {},
            'entries': {},
            'canonical_sha256': None,
            'error': str(exc),
        }


def compare_fingerprints(ref_fp: dict, cand_fp: dict):
    """Fail-closed equality guard between reference STORAGE and a sibling model's STORAGE."""
    diffs = []
    if not isinstance(ref_fp, dict) or not ref_fp.get('ok'):
        diffs.append(f"ref fingerprint invalid: {ref_fp.get('error') if isinstance(ref_fp, dict) else 'malformed'}")
    if not isinstance(cand_fp, dict) or not cand_fp.get('ok'):
        diffs.append(f"model fingerprint invalid: {cand_fp.get('error') if isinstance(cand_fp, dict) else 'malformed'}")
    if diffs:
        return False, diffs
    if ref_fp.get('family') != cand_fp.get('family'):
        diffs.append(f"family differs: {cand_fp.get('family')} != {ref_fp.get('family')}")
    if ref_fp.get('version') != cand_fp.get('version'):
        diffs.append(f"version differs: {cand_fp.get('version')} != {ref_fp.get('version')}")
    for label, fp_obj in (('ref', ref_fp), ('model', cand_fp)):
        sk = fp_obj.get('source_kind')
        geo = fp_obj.get('geometry') or {}
        if sk in ('p2-ext4', 'image'):
            sb = geo.get('superblock')
            if not isinstance(sb, dict) or any(not sb.get(k) for k in REQUIRED_SUPERBLOCK_KEYS):
                diffs.append(f'{label} missing required ext4 superblock geometry')
        if sk == 'image':
            pt = geo.get('partition_table')
            if not isinstance(pt, dict) or not all(
                k in pt for k in ('scheme', 'partitions', 'p1_start', 'p1_size', 'p2_start', 'p2_size', 'p2_type')
            ):
                diffs.append(f'{label} missing required partition table geometry')
    ref_geo = ref_fp.get('geometry') or {}
    cand_geo = cand_fp.get('geometry') or {}
    if ref_geo != cand_geo:
        for k in sorted(set(ref_geo) | set(cand_geo)):
            if ref_geo.get(k) != cand_geo.get(k):
                diffs.append(f"~ geometry.{k}: {cand_geo.get(k)!r} != {ref_geo.get(k)!r}")
    ref_e = ref_fp.get('entries') or {}
    cand_e = cand_fp.get('entries') or {}
    for p in sorted(set(cand_e) - set(ref_e)):
        diffs.append(f'+ {p}')
    for p in sorted(set(ref_e) - set(cand_e)):
        diffs.append(f'- {p}')
    for p in sorted(set(ref_e) & set(cand_e)):
        a, b = ref_e[p], cand_e[p]
        if a != b:
            changed = [k for k in sorted(set(a) | set(b)) if a.get(k) != b.get(k)]
            diffs.append(f"~ {p} ({','.join(changed)})")
    if not diffs and ref_fp.get('canonical_sha256') != cand_fp.get('canonical_sha256'):
        diffs.append(f"canonical sha256 mismatch: {cand_fp.get('canonical_sha256')} != {ref_fp.get('canonical_sha256')}")
    return (len(diffs) == 0), diffs


def _load_receipt_module():
    rp = Path(__file__).resolve().with_name('receipt.py')
    spec = importlib.util.spec_from_file_location('pocket_image_receipt', rp)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def verify_ref_receipt(receipt_path: Path, version: str, model: str,
                       expected_sha256=None, expected_json=None):
    """Fail-closed verifier proving a reference model ran full grow-check with a canonical STORAGE hash."""
    if not MODEL_RE.fullmatch(model):
        return False, None, f'invalid reference model name: {model!r}'
    if expected_sha256 is not None and not HEX64_RE.fullmatch(expected_sha256):
        return False, None, f'invalid expected sha256: {expected_sha256!r}'
    if not receipt_path.is_file() or receipt_path.is_symlink():
        return False, None, f'missing reference receipt: {receipt_path.name}'
    want_receipt_name = f'pocket-ui-{version}-{model}.img.xz.receipt.json'
    if receipt_path.name != want_receipt_name:
        return False, None, f'reference receipt name {receipt_path.name} != {want_receipt_name}'
    image_path = receipt_path.with_name(f'pocket-ui-{version}-{model}.img.xz')
    log_path = receipt_path.with_name(f'pocket-ui-{version}-{model}.img.xz.check.log')
    if not log_path.is_file() or log_path.is_symlink() or log_path.stat().st_size == 0:
        return False, None, f'missing or empty reference check log: {log_path.name}'

    rmod = _load_receipt_module()
    try:
        files, _ = rmod.verify_image(image_path, version, {})
        rcpt = rmod.load(receipt_path)
    except Exception as exc:
        return False, None, f'reference receipt refused: {exc}'

    proof = rcpt.get('check')
    if not isinstance(proof, dict) or proof.get('grow_check') is not True:
        return False, None, 'reference receipt lacks grow_check == true'
    if 'grow_check_ref' in proof:
        return False, None, 'reference model did not run its own full grow-check'
    ref_sha = proof.get('storage', {}).get('canonical_sha256')
    if not isinstance(ref_sha, str) or not HEX64_RE.fullmatch(ref_sha):
        return False, None, 'reference receipt lacks canonical STORAGE sha256'
    if expected_sha256 is not None and ref_sha != expected_sha256:
        return False, None, f'reference receipt sha256 {ref_sha[:12]} != expected {expected_sha256[:12]}'

    raw_log = log_path.read_bytes()
    if sha256_bytes(raw_log) != proof.get('log_sha256'):
        return False, None, 'reference check.log sha256 does not match receipt'
    try:
        ev = rmod.evidence(raw_log, image_path, version, files)
    except Exception as exc:
        return False, None, f'reference check.log refused: {exc}'
    if ev != proof or 'grow_check_ref' in ev:
        return False, None, 'reference check.log evidence does not match receipt'

    if expected_json is not None:
        if not expected_json.is_file() or expected_json.is_symlink():
            return False, None, f'missing build fingerprint JSON: {expected_json.name}'
        try:
            fp_data = json.loads(expected_json.read_text(encoding='utf-8'))
        except Exception as exc:
            return False, None, f'unreadable build fingerprint JSON: {exc}'
        if not isinstance(fp_data, dict) or not fp_data.get('ok'):
            return False, None, 'build fingerprint JSON is invalid'
        if fp_data.get('canonical_sha256') != ref_sha:
            return False, None, 'reference receipt sha256 differs from assembled STORAGE fingerprint'

    return True, ref_sha, 'ok'


def write_json_atomic(path: Path, data: dict):
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp_name = None
    try:
        with tempfile.NamedTemporaryFile(mode='w', dir=path.parent, prefix=path.name + '.', delete=False, encoding='utf-8') as f:
            tmp_name = f.name
            json.dump(data, f, indent=2, sort_keys=True)
            f.write('\n')
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp_name, path)
        tmp_name = None
    finally:
        if tmp_name is not None and os.path.exists(tmp_name):
            os.unlink(tmp_name)


def main(argv):
    p = argparse.ArgumentParser(description=__doc__)
    sub = p.add_subparsers(dest='cmd', required=True)

    fp = sub.add_parser('fingerprint')
    fp.add_argument('--family', required=True)
    fp.add_argument('--version', required=True)
    fp.add_argument('--model', required=True)
    fp.add_argument('--img', type=Path, default=None)
    fp.add_argument('--p2', type=Path, default=None)
    fp.add_argument('--storage-dir', type=Path, default=None)
    fp.add_argument('--p2-start', type=int, default=None)
    fp.add_argument('--out', type=Path, default=None)
    fp.add_argument('--print-sha256', action='store_true')

    cp = sub.add_parser('compare-json')
    cp.add_argument('ref_json', type=Path)
    cp.add_argument('target_json', type=Path)

    vr = sub.add_parser('verify-ref')
    vr.add_argument('--receipt', type=Path, required=True)
    vr.add_argument('--version', required=True)
    vr.add_argument('--model', required=True)
    vr.add_argument('--expected-sha256', default=None)
    vr.add_argument('--expected-json', type=Path, default=None)
    vr.add_argument('--print-sha256', action='store_true')

    a = p.parse_args(argv)
    if a.cmd == 'fingerprint':
        if a.family not in VALID_FAMILIES:
            print(f'storage-fingerprint: unknown family {a.family!r}', file=sys.stderr)
            return 2
        if not MODEL_RE.fullmatch(a.model):
            print(f'storage-fingerprint: invalid model {a.model!r}', file=sys.stderr)
            return 2
        if a.img is not None:
            res = fingerprint_image(a.img, a.p2, a.storage_dir, a.family, a.version, a.model, expected_p2_start=a.p2_start)
        elif a.p2 is not None:
            res = fingerprint_p2_and_dir(a.p2, a.storage_dir, a.family, a.version, a.model, source_kind='p2-ext4')
        elif a.storage_dir is not None:
            res = fingerprint_storage_dir(a.storage_dir, a.family, a.version, a.model, source_kind='dir')
        else:
            print('storage-fingerprint: pass --img, --p2, or --storage-dir', file=sys.stderr)
            return 2
        if a.out is not None and res.get('ok'):
            write_json_atomic(a.out, res)
        if not res.get('ok'):
            print(f"storage-fingerprint: {res.get('error')}", file=sys.stderr)
            return 1
        if a.print_sha256:
            print(res['canonical_sha256'])
        else:
            print(json.dumps(res, indent=2, sort_keys=True))
        return 0

    if a.cmd == 'compare-json':
        try:
            ref_fp = json.loads(a.ref_json.read_text(encoding='utf-8'))
            cand_fp = json.loads(a.target_json.read_text(encoding='utf-8'))
        except Exception as exc:
            print(f'diff: unreadable fingerprint JSON: {exc}', file=sys.stderr)
            return 3
        equal, diffs = compare_fingerprints(ref_fp, cand_fp)
        if equal:
            print(f"equal {cand_fp['canonical_sha256']}")
            return 0
        summary = '; '.join(diffs[:4]) + (f' (+{len(diffs) - 4} more)' if len(diffs) > 4 else '')
        print(f'diff: {summary}', file=sys.stderr)
        return 3

    ok, ref_sha, why = verify_ref_receipt(
        a.receipt, a.version, a.model,
        expected_sha256=a.expected_sha256,
        expected_json=a.expected_json,
    )
    if not ok:
        print(f'verify-ref: {why}', file=sys.stderr)
        return 1
    if a.print_sha256:
        print(ref_sha)
    else:
        print(f'ok {ref_sha}')
    return 0


if __name__ == '__main__':
    try:
        sys.exit(main(sys.argv[1:]))
    except Exception as exc:
        print(f'storage-fingerprint: REFUSED: {exc}', file=sys.stderr)
        sys.exit(1)
