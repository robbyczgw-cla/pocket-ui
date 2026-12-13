#!/usr/bin/env python3
"""Real notice names must fit the downloadable archive without dropping licence files."""
import importlib.util
import io
from pathlib import Path
import sys
import tarfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
spec = importlib.util.spec_from_file_location('package_cores', Path(__file__).with_name('package-cores.py'))
builder = importlib.util.module_from_spec(spec)
spec.loader.exec_module(builder)


class CorePackages(unittest.TestCase):
    def test_long_notices_and_psp_system_files_survive_roundtrip(self):
        files = [('licences/ppsspp-' + 'source-header-' * 14 + '.txt', b'licence text'),
                 ('system/PPSSPP/flash0/font/ltn0.pgf', b'pinned font'),
                 ('libppsspp_libretro.so', b'core')]
        data = builder.make_archive(files)
        with tarfile.open(fileobj=io.BytesIO(data), mode='r:gz') as tar:
            self.assertEqual(sorted(tar.getnames()), sorted(name for name, _ in files))
            for name, contents in files:
                self.assertEqual(tar.extractfile(name).read(), contents)
        self.assertEqual(data, builder.make_archive(reversed(files)), 'the same payload has the same archive hash')

    def test_bundled_cores_go_into_apk_and_optional_cores_into_channel_downloads(self):
        """Bundled cores (with PSP system files) go into the APK; optional download cores (Azahar, Dolphin + Sys/) go into core-downloads."""
        import hashlib, json, os, tempfile
        lock = json.loads((Path(__file__).resolve().parents[2] / 'android/cores.lock.json').read_text())
        with tempfile.TemporaryDirectory() as d:
            out = Path(d) / 'build'
            cache = out / 'cores'
            for sub in ('lib', 'licences', 'corresponding-source'):
                (cache / sub).mkdir(parents=True)
            (out / 'apk/lib/arm64-v8a').mkdir(parents=True)
            (out / 'core-downloads').mkdir(parents=True)
            (out / 'core-downloads/ppsspp-old.tar.gz').write_bytes(b'a download of an earlier build')
            manifest = dict(abi=lock['abi'], ndk=lock['ndk'], cores=[])
            psp_assets = {'compat.ini': b'pinned compat', 'flash0/font/ltn0.pgf': b'pinned font'}
            dolphin_assets = {'codehandler.bin': b'pinned gecko', 'GameSettings/GALE01.ini': b'[Core]\n'}
            for core in lock['cores']:
                cid = core['id']
                lib = aligned_elf(cid.encode())
                (cache / 'lib' / ('lib%s_libretro.so' % cid)).write_bytes(lib)
                notice_name = cid + '--LICENSE'
                (cache / 'licences' / notice_name).write_bytes(b'licence ' + cid.encode())
                src_name = cid + '-' + core['revision'] + '.tar.gz'
                src_bytes = b'source ' + cid.encode()
                (cache / 'corresponding-source' / src_name).write_bytes(src_bytes)
                entry = {
                    **core,
                    'sha256': hashlib.sha256(lib).hexdigest(),
                    'notices': [{'path': 'LICENSE', 'sha256': hashlib.sha256(b'licence ' + cid.encode()).hexdigest(), 'asset': notice_name}],
                    'evidence': [{'path': e} for e in core['evidence']],
                    'corresponding_source': src_name,
                    'source_sha256': hashlib.sha256(src_bytes).hexdigest(),
                }
                if cid == 'ppsspp':
                    entry['system_assets'] = [{'path': k, 'sha256': hashlib.sha256(v).hexdigest(), 'bytes': len(v)} for k, v in psp_assets.items()]
                    for k, v in psp_assets.items():
                        f = cache / 'source/ppsspp/assets' / k
                        f.parent.mkdir(parents=True, exist_ok=True)
                        f.write_bytes(v)
                elif cid == 'dolphin':
                    entry['system_assets'] = [{'path': k, 'sha256': hashlib.sha256(v).hexdigest(), 'bytes': len(v)} for k, v in dolphin_assets.items()]
                    for k, v in dolphin_assets.items():
                        f = cache / 'source/dolphin/Data/Sys' / k
                        f.parent.mkdir(parents=True, exist_ok=True)
                        f.write_bytes(v)
                manifest['cores'].append(entry)
            (cache / 'manifest.json').write_text(json.dumps(manifest))
            os.environ['ANDROID_CORE_CACHE'] = str(cache)
            try:
                builder.package(out)
            finally:
                del os.environ['ANDROID_CORE_CACHE']
            bundled_ids = {c['id'] for c in lock['cores'] if c.get('delivery') != 'download'}
            download_ids = {c['id'] for c in lock['cores'] if c.get('delivery') == 'download'}
            self.assertEqual(download_ids, {'azahar', 'dolphin'})
            self.assertTrue({'ppsspp', 'melondsds', 'mupen64plus_next', 'flycast', 'gba_ds', 'swanstation', 'fake08', 'dosbox_pure', 'picodrive'} <= bundled_ids)
            packed = {p.name[3:-len('_libretro.so')] for p in (out / 'apk/lib/arm64-v8a').glob('lib*_libretro.so')}
            self.assertEqual(packed, bundled_ids, 'only bundled cores go into the base APK')
            self.assertEqual({c['id'] for c in json.loads((out / 'apk/assets/cores.json').read_text())['cores']}, bundled_ids)
            apk_offers = json.loads((out / 'apk/assets/core-downloads.json').read_text())['packages']
            cat_offers = json.loads((out / 'core-downloads/catalog.json').read_text())['packages']
            self.assertEqual(apk_offers, cat_offers)
            self.assertEqual({p['core'] for p in cat_offers}, download_ids)
            self.assertFalse((out / 'core-downloads/ppsspp-old.tar.gz').exists(), 'stale package of an earlier build is removed')
            # Verify Dolphin download archive carries its pinned Data/Sys assets under system/dolphin-emu/Sys/.
            dolphin_pkg = next(p for p in cat_offers if p['core'] == 'dolphin')
            with tarfile.open(out / 'core-downloads' / dolphin_pkg['url'], mode='r:gz') as tar:
                names = set(tar.getnames())
                self.assertIn('libdolphin_libretro.so', names)
                self.assertIn('core.json', names)
                for k, v in dolphin_assets.items():
                    self.assertEqual(tar.extractfile('system/dolphin-emu/Sys/' + k).read(), v)
            for k, v in psp_assets.items():
                self.assertEqual((out / 'apk/assets/system/PPSSPP' / k).read_bytes(), v, 'PSP system files beside the core')


def aligned_elf(tag):
    """A minimal AArch64 ELF64 whose LOAD segments are 16 KB aligned (as build-cores.py links them), `tag` after it."""
    import struct
    header = b"\x7fELF" + bytes([2, 1, 1, 0]) + bytes(8) + struct.pack("<HHIQQQIHHHHHH", 3, 183, 1, 0, 64, 0, 0, 64, 56, 2, 0, 0, 0)
    phdrs = b"".join(struct.pack("<IIQQQQQQ", 1, 5, i * 16384, i * 16384, i * 16384, 100, 100, 16384) for i in range(2))
    return header + phdrs + bytes(64) + tag


if __name__ == '__main__':
    unittest.main()
