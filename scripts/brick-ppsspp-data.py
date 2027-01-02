#!/usr/bin/env python3
"""PPSSPP's system files for Linux packages: what the libretro core reads from <system dir>/PPSSPP
(ppge_atlas.zim, ppge_atlas.meta, flash0 fonts, lang/*.ini, shaders/, compat.ini, ...).

  python3 -I scripts/brick-ppsspp-data.py SOURCE OUT_ASSETS [--pin COMMIT] [--manifest FILE]

SOURCE is a PPSSPP source tree (containing assets/), a raw PPSSPP assets directory (e.g. a 170-file
build kit's assets/bios/PPSSPP), or a source archive from brick-build-cores.sh (sources/ppsspp-<commit>.tar.gz).
Files are selected through scripts/ppsspp/system-files.txt (125 files / 12,669,102 bytes for v2.0.2,
139 files / 15,811,990 bytes for v1.20.4). When --manifest is passed (or --pin resolves to a checked-in
scripts/ppsspp/system-manifest-<pin>.tsv), every file's size and SHA-256 are verified against the manifest."""
from __future__ import annotations

import argparse
import hashlib
import importlib.util
from pathlib import Path, PurePosixPath
import shutil
import sys
import tarfile

HERE = Path(__file__).resolve().parent


def _load_hashes_module():
    path = HERE / 'ppsspp' / 'system-hashes.py'
    spec = importlib.util.spec_from_file_location('ppsspp_system_hashes', path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


_HASHES = _load_hashes_module()
REQUIRED = ['ppge_atlas.zim', 'compat.ini', 'flash0/font/ltn0.pgf', 'lang/en_US.ini']
VFPU_1204 = 'vfpu/vfpu_asin_lut65536.dat'


def wanted(rel):
    return _HASHES.matches_allowlist(rel)


def resolve_manifest(pin: str | None, explicit: Path | None) -> Path | None:
    if explicit is not None:
        return explicit
    if not pin:
        return None
    ppsspp_dir = HERE / 'ppsspp'
    exact = ppsspp_dir / f'system-manifest-{pin}.tsv'
    if exact.is_file():
        return exact
    if len(pin) >= 7:
        matches = sorted(ppsspp_dir.glob(f'system-manifest-{pin}*.tsv'))
        if len(matches) == 1:
            return matches[0]
    return None


def load_manifest_file(path: Path) -> dict[str, tuple[int, str]]:
    entries: dict[str, tuple[int, str]] = {}
    for raw in path.read_text(encoding='utf-8').splitlines():
        line = raw.strip()
        if not line or line.startswith('#'):
            continue
        rel, size_s, digest = line.split('\t')
        entries[rel] = (int(size_s), digest)
    return entries


def from_tree(source: Path):
    root = source / 'assets' if (source / 'assets').is_dir() else source
    for p in sorted(root.rglob('*')):
        rel = p.relative_to(root).as_posix()
        if p.is_symlink():
            raise ValueError(f'symlink not allowed in PPSSPP assets: {rel}')
        if p.is_file() and wanted(rel):
            yield rel, p.read_bytes()


def from_archive(source: Path):
    with tarfile.open(source) as t:
        members = [m for m in t.getmembers() if m.isfile()]
        names = {m.name for m in members}
        prefix = next((p for p in ('assets/', './assets/') if p + 'ppge_atlas.zim' in names), None)
        if prefix is None:
            prefix = next((n[:-len('ppge_atlas.zim')] for n in sorted(names)
                           if n.endswith('/assets/ppge_atlas.zim') and n.count('/') == 2), 'assets/')
        for m in sorted(members, key=lambda m: m.name):
            if m.name.startswith(prefix):
                rel = m.name[len(prefix):]
                if wanted(rel):
                    yield rel, t.extractfile(m).read()


def main(argv):
    parser = argparse.ArgumentParser(description='Stage verified PPSSPP system files')
    parser.add_argument('source', type=Path)
    parser.add_argument('out_assets', type=Path)
    parser.add_argument('--pin', default='', help='Optional PPSSPP commit hash (full or 7+ char prefix)')
    parser.add_argument('--manifest', type=Path, default=None, help='Optional explicit system-manifest-<pin>.tsv')
    args = parser.parse_args(argv[1:])

    source = args.source
    out = args.out_assets / 'bios' / 'PPSSPP'
    try:
        files = list(from_tree(source) if source.is_dir() else from_archive(source))
    except (OSError, ValueError, tarfile.TarError) as exc:
        print(f'brick-ppsspp-data: {exc}', file=sys.stderr)
        return 1

    by_rel = dict(files)
    manifest_file = resolve_manifest(args.pin or None, args.manifest)
    if manifest_file is not None:
        if not manifest_file.is_file():
            print(f'brick-ppsspp-data: missing manifest {manifest_file}', file=sys.stderr)
            return 1
        manifest = load_manifest_file(manifest_file)
        missing = [rel for rel in sorted(manifest) if rel not in by_rel]
        if missing:
            print(f'brick-ppsspp-data: {source} lacks {len(missing)} manifest file(s): {", ".join(missing[:5])}', file=sys.stderr)
            return 1
        damaged = []
        selected = []
        for rel in sorted(manifest):
            want_bytes, want_sha = manifest[rel]
            data = by_rel[rel]
            if len(data) != want_bytes or hashlib.sha256(data).hexdigest() != want_sha:
                damaged.append(rel)
            else:
                selected.append((rel, data))
        if damaged:
            print(f'brick-ppsspp-data: {source} has damaged manifest file(s): {", ".join(damaged[:5])}', file=sys.stderr)
            return 1
        files = selected
    else:
        required = list(REQUIRED)
        if args.pin.startswith('fa50bb1'):
            required.append(VFPU_1204)
        missing = [r for r in required if r not in by_rel]
        if missing:
            print(f'brick-ppsspp-data: {source} lacks {", ".join(missing)}', file=sys.stderr)
            return 1
        if args.pin.startswith('facf1f4'):
            vfpu_files = [rel for rel, _ in files if PurePosixPath(rel).parts[0] == 'vfpu']
            if vfpu_files:
                print(f'brick-ppsspp-data: unexpected vfpu/ files for PPSSPP 2.0.2: {", ".join(vfpu_files[:5])}', file=sys.stderr)
                return 1

    if out.exists():
        shutil.rmtree(out)
    for rel, data in files:
        target = out / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)
    print(f'PPSSPP: {len(files)} system files into {out}')
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv))
