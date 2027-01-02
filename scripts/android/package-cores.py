#!/usr/bin/env python3
"""Puts the cores into the APK, and any core listed in DOWNLOADS into a normal pocket-store tar package instead.

Since 0.5.x every core is in the APK (bundled is cleaner than a download): PSP with its pinned system files in
assets/system/PPSSPP, DS, N64 and Dreamcast as plain libraries. DOWNLOADS is empty, so core-downloads/catalog.json and the
APK's assets/core-downloads.json list no package. The download path stays for a core that may need it later; the
catalog that 0.5.0-android.5 and older read stays on the site for them (docs/ANDROID-MVP.md, "Optional core downloads").
No publishing or key access happens here. Corresponding sources stay beside the packages.
"""
import gzip
import hashlib
import importlib.util
import io
import os
import time
import json
import shutil
import sys
import tarfile
from pathlib import Path
from apk_audit import check_elf, problems

ROOT = Path(__file__).resolve().parents[2]


def _load_ppsspp_hashes():
    path = ROOT / 'scripts/ppsspp/system-hashes.py'
    spec = importlib.util.spec_from_file_location('ppsspp_system_hashes', path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


_PPSSPP_HASHES = _load_ppsspp_hashes()

# Cores packaged as optional channel downloads instead of bundled in the base APK (keeps the base APK slim).
# Must stay in sync with `"delivery": "download"` entries in android/cores.lock.json.
DOWNLOADS = {'azahar', 'dolphin'}
NAMES = {'dsperate': 'DS', 'ppsspp': 'PSP', 'melondsds': 'DS', 'mupen64plus_next': 'N64',
         'flycast': 'Dreamcast', 'yabasanshiro': 'Saturn', 'swanstation': 'PlayStation (SwanStation)',
         'fake08': 'PICO-8', 'dosbox_pure': 'DOS', 'azahar': 'Nintendo 3DS', 'dolphin': 'GameCube / Wii'}
# Cores whose pinned source tree ships required runtime system data: (source subdir, target prefix inside APK/package).
SYSTEM_ASSETS = {
    'ppsspp': ('assets', 'system/PPSSPP/'),
    'dolphin': ('Data/Sys', 'system/dolphin-emu/Sys/'),
}


def make_archive(files):
    archive = io.BytesIO()
    with gzip.GzipFile(fileobj=archive, mode='wb', mtime=0) as zipped:
        # Licence basenames can exceed USTAR's 100-byte limit. The shared extractor accepts PAX path records.
        with tarfile.open(fileobj=zipped, mode='w', format=tarfile.PAX_FORMAT) as tar:
            for name, data in sorted(dict(files).items()):
                entry = tarfile.TarInfo(name)
                entry.size, entry.mode, entry.mtime = len(data), 0o644, 0
                tar.addfile(entry, io.BytesIO(data))
    return archive.getvalue()


def package(out):
    cores = Path(os.environ.get('ANDROID_CORE_CACHE', str(out / 'cores')))
    manifest = json.loads((cores / 'manifest.json').read_text())
    lock = json.loads((Path(__file__).resolve().parents[2] / 'android/cores.lock.json').read_text())
    assert manifest['abi'] == lock['abi'] and manifest['ndk'] == lock['ndk']
    assert {c['id'] for c in manifest['cores']} == {c['id'] for c in lock['cores']}, 'Stale core cache'
    lock_downloads = {c['id'] for c in lock['cores'] if c.get('delivery') == 'download'}
    assert lock_downloads == DOWNLOADS, 'DOWNLOADS differs from lock delivery=download: %r vs %r' % (DOWNLOADS, lock_downloads)
    for recorded in lock['cores']:
        actual = next(c for c in manifest['cores'] if c['id'] == recorded['id'])
        assert all(actual.get(k) == v for k,v in recorded.items() if k != 'evidence'), 'Core cache does not match lock: '+recorded['id']
        assert [e['path'] for e in actual['evidence']] == recorded['evidence'], 'Core licence evidence differs from lock'
    target = out / 'core-downloads'
    target.mkdir(exist_ok=True)
    # Packages of an earlier build (a core that was a download then) never stay beside the new catalog.
    for old in target.glob('*.tar.gz'):
        old.unlink()
    packages, bundled = [], []
    for core in manifest['cores']:
        cid = core['id']
        source = cores / 'lib' / ('lib' + cid + '_libretro.so')
        assert hashlib.sha256(source.read_bytes()).hexdigest() == core['sha256'], cid
        assert check_elf(source.name, source.read_bytes()) and not problems, cid
        if cid not in DOWNLOADS:
            shutil.copyfile(source, out / 'apk/lib/arm64-v8a' / source.name)
            # Bundled core system files (such as PPSSPP's) go beside the APK assets.
            if cid in SYSTEM_ASSETS:
                src_sub, dst_prefix = SYSTEM_ASSETS[cid]
                all_assets = core.get('system_assets', [])
                # Verify every cached asset matches its recorded hash before selecting the packaged subset.
                verified_bytes = {}
                for asset in all_assets:
                    rel = Path(asset['path'])
                    assert not rel.is_absolute() and '..' not in rel.parts
                    src_file = cores / 'source' / cid / src_sub / rel
                    assert not src_file.is_symlink(), 'Symlink not allowed in system assets: ' + asset['path']
                    data = src_file.read_bytes()
                    assert hashlib.sha256(data).hexdigest() == asset['sha256'], 'Changed system file ' + asset['path']
                    verified_bytes[asset['path']] = data
                if cid == 'ppsspp':
                    selected = [a for a in all_assets if _PPSSPP_HASHES.matches_allowlist(a['path'])]
                    manifest_file = _PPSSPP_HASHES.manifest_path(core.get('revision', ''))
                    if manifest_file.is_file():
                        want_manifest = _PPSSPP_HASHES.load_manifest(core['revision'])
                        selected_by_path = {a['path']: a for a in selected}
                        assert set(selected_by_path) == set(want_manifest), 'PPSSPP packaged assets differ from pin manifest'
                        for m_rel, (want_sz, want_sha) in want_manifest.items():
                            assert len(verified_bytes[m_rel]) == want_sz and selected_by_path[m_rel]['sha256'] == want_sha, \
                                'PPSSPP asset hash/size mismatch against manifest: ' + m_rel
                    core = {**core, 'system_assets': selected}
                else:
                    selected = all_assets
                for asset in selected:
                    rel = Path(asset['path'])
                    dest = out / 'apk/assets' / dst_prefix / rel
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    dest.write_bytes(verified_bytes[asset['path']])
            bundled.append(core)
            continue
        assert core.get('corresponding_source') and core.get('source_sha256'), 'Build with ANDROID_RELEASE_SOURCES=1'
        files = [(source.name, source.read_bytes()), ('core.json', (json.dumps(core, indent=2)+'\n').encode())]
        for notice in core['notices']:
            path = cores / 'licences' / notice['asset']
            files.append(('licences/' + path.name, path.read_bytes()))
        # The patches that were applied to this core's source sit beside its licences, so a downloaded core is complete by itself.
        for patch in core.get('patches', []):
            data = (Path(__file__).resolve().parents[2] / patch['path']).read_bytes()
            assert hashlib.sha256(data).hexdigest() == patch['sha256'], 'Changed recorded core patch'
            files.append(('licences/PATCH--' + Path(patch['path']).name, data))
        if cid in SYSTEM_ASSETS:
            src_sub, dst_prefix = SYSTEM_ASSETS[cid]
            assert core.get('system_assets'), cid + ' system files missing'
            for asset in core['system_assets']:
                rel = Path(asset['path'])
                assert not rel.is_absolute() and '..' not in rel.parts
                data = (cores / 'source' / cid / src_sub / rel).read_bytes()
                assert hashlib.sha256(data).hexdigest() == asset['sha256'], 'Changed system file ' + asset['path']
                files.append((dst_prefix + rel.as_posix(), data))
        data = make_archive(files)
        archive_hash = hashlib.sha256(data).hexdigest()
        filename = cid + '-' + archive_hash[:16] + '.tar.gz'
        (target / filename).write_bytes(data)
        source_archive = cores / 'corresponding-source' / core['corresponding_source']
        assert hashlib.sha256(source_archive.read_bytes()).hexdigest() == core['source_sha256']
        # Keep a reference, not a second copy of a large source tree.
        packages.append(dict(id='android-core-'+cid, name=NAMES[cid], category='android-cores',
            version=os.environ.get('ANDROID_CORE_VERSION', '1.'+str(int(time.time()))), description='Additional system for the built-in player',
            size=len(data), url=filename, sha256=archive_hash, kind='tar', dest='/android-cores',
            core=cid, systems=core['systems'], library_sha256=core['sha256'], license=core['licence'],
            corresponding_source=core['corresponding_source'], source_sha256=core['source_sha256']))
    catalog = dict(version=1, serial=int(os.environ.get('ANDROID_CORE_SERIAL', str(int(time.time())))), packages=packages)
    (target / 'catalog.json').write_text(json.dumps(catalog, indent=2)+'\n')
    (out / 'apk/assets').mkdir(exist_ok=True)
    (out / 'apk/assets/core-downloads.json').write_text(json.dumps(catalog, indent=2)+'\n')
    (out / 'apk/assets/cores.json').write_text(json.dumps({**manifest, 'cores':bundled}, indent=2)+'\n')
    print('APK cores:', ', '.join(c['id'] for c in bundled))
    for p in packages:
        print('Download:', p['name'], p['size'], 'bytes')


if __name__ == '__main__':
    package(Path(sys.argv[1]))
