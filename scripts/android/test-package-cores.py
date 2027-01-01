#!/usr/bin/env python3
"""Exercise the Android core packages, licence notices and release source bundle."""
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
spec = importlib.util.spec_from_file_location('package_cores', Path(__file__).with_name('package-cores.py'))
builder = importlib.util.module_from_spec(spec)
spec.loader.exec_module(builder)


class CorePackages(unittest.TestCase):
    def test_cache_checks_systems_at_the_same_revision_and_refreshes_only_stale_cores(self):
        import json, shutil, subprocess, tempfile
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            lock = root / 'android/cores.lock.json'
            manifest = root / 'cache dir/manifest.json'
            checker = root / 'scripts/android/check-core-cache.py'
            for path in (lock, manifest, checker):
                path.parent.mkdir(parents=True)
            shutil.copyfile(Path(__file__).with_name(checker.name), checker)
            records = [{'id': 'picodrive', 'revision': 'one', 'systems': ['sega32x', 'segacd']},
                       {'id': 'mgba', 'revision': 'two', 'systems': ['gba']}]
            lock.write_text(json.dumps({'cores': records}))

            def run(*args):
                return subprocess.run([sys.executable, '-I', checker, lock, manifest, *args], capture_output=True, text=True)

            for change in ({'systems': ['sega32x']}, {'systems': ['sega32x', 'segacd', 'other']},
                           {'systems': None}, {'revision': 'old'}):
                manifest.write_text(json.dumps({'cores': [dict(records[0], **change), records[1]]}))
                result = run()
                self.assertEqual(result.returncode, 1)
                self.assertIn('picodrive ' + next(iter(change)), result.stderr)
            manifest.write_text(json.dumps({'cores': [dict(records[0], systems=['sega32x']), records[1]]}))
            self.assertIn('segacd', run().stderr)
            builder = checker.with_name('build-cores.sh')
            builder.write_text('#!/bin/sh\nexit 0\n')
            builder.chmod(0o755)
            self.assertEqual(run('--refresh').returncode, 1, 'a successful command must still produce a matching cache')
            builder.write_text('#!/bin/sh\nset -eu\ntest "$ANDROID_CORES" = picodrive\n'
                               'cp android/cores.lock.json "$ANDROID_CORE_CACHE/manifest.json"\n')
            result = run('--refresh')
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(run().returncode, 0)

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
        lock = json.loads((Path(__file__).resolve().parents[2] / 'android/cores.lock.json').read_text())
        with tempfile.TemporaryDirectory() as d:
            out = Path(d) / 'android/build'
            cache = out / 'cores'
            for sub in ('lib', 'licences', 'corresponding-source'):
                (cache / sub).mkdir(parents=True)
            (out / 'apk/lib/arm64-v8a').mkdir(parents=True)
            (out / 'core-downloads').mkdir(parents=True)
            (out / 'core-downloads/ppsspp-old.tar.gz').write_bytes(b'a download of an earlier build')
            manifest = dict(abi=lock['abi'], ndk=lock['ndk'], cores=[])
            psp_assets = {'compat.ini': b'pinned compat', 'flash0/font/ltn0.pgf': b'pinned font',
                          'ppge_atlas.zim': b'atlas', 'lang/en_US.ini': b'english',
                          'font_atlas.zim': b'excluded-ui-atlas', 'themes/alpine.ini': b'excluded-theme',
                          'lang/README.md': b'excluded-readme'}
            psp_expected = {'compat.ini', 'flash0/font/ltn0.pgf', 'ppge_atlas.zim', 'lang/en_US.ini'}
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
                    'evidence': [{'path': e, 'sha256': hashlib.sha256(b'licence ' + cid.encode()).hexdigest()} for e in core['evidence']],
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
            # Without a full 125-file cache, the real checked-in pin manifest must refuse packaging.
            try:
                with self.assertRaisesRegex(AssertionError, 'PPSSPP packaged assets differ from pin manifest'):
                    builder.package(out)
                psp_rev = next(c['revision'] for c in lock['cores'] if c['id'] == 'ppsspp')
                syn_manifest = Path(d) / f'system-manifest-{psp_rev}.tsv'
                syn_manifest.write_text(
                    '\n'.join(f'{k}\t{len(psp_assets[k])}\t{hashlib.sha256(psp_assets[k]).hexdigest()}' for k in sorted(psp_expected)) + '\n',
                    encoding='utf-8',
                )
                orig_here = builder._PPSSPP_HASHES.HERE
                builder._PPSSPP_HASHES.HERE = Path(d)
                try:
                    builder.package(out)
                finally:
                    builder._PPSSPP_HASHES.HERE = orig_here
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
            for k in psp_expected:
                self.assertEqual((out / 'apk/assets/system/PPSSPP' / k).read_bytes(), psp_assets[k], 'PSP system files beside the core')
            for excluded in ('font_atlas.zim', 'themes/alpine.ini', 'lang/README.md'):
                self.assertFalse((out / 'apk/assets/system/PPSSPP' / excluded).exists(), f'excluded asset must not be packaged: {excluded}')
            apk_psp_entry = next(c for c in json.loads((out / 'apk/assets/cores.json').read_text())['cores'] if c['id'] == 'ppsspp')
            self.assertEqual({a['path'] for a in apk_psp_entry['system_assets']}, psp_expected)
            self.check_release_sources(Path(d), lock)

    def check_release_sources(self, tree, lock):
        """Run the release script on the staged fixture, replacing only the SDK build and signing step."""
        root = Path(__file__).resolve().parents[2]
        patches = [p for core in lock['cores'] for p in core.get('patches', [])]
        files = ['LICENSE', 'NOTICE.md', 'android/AndroidManifest.xml', 'android/CORE-LICENCES.md',
                 'android/SOURCE-OFFER.txt.in', 'android/cores.lock.json', 'scripts/android/core_licences.py',
                 'scripts/android/release-apk.sh', 'scripts/package-complete.py']
        files.extend(p['path'] for p in patches)
        files.extend(e['src'] for core in lock['cores'] for e in core.get('extra_files', []))
        for name in files:
            (tree / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(root / name, tree / name)
        unlisted = tree / 'android/patches/unlisted.patch'
        unlisted.parent.mkdir(exist_ok=True)
        unlisted.write_bytes(b'not applied')
        build = tree / 'android/build'
        archive = shutil.make_archive(str(build / 'staged'), 'zip', build / 'apk')
        Path(archive).rename(build / 'pocket-android-mvp.apk')
        stub = tree / 'scripts/android/build-apk.sh'
        stub.write_text('#!/bin/sh\nexit 0\n')
        stub.chmod(0o755)
        (tree / 'release.jks').touch()
        (tree / 'store-password').touch()
        env = dict(os.environ, ANDROID_SIGNING_DIR=str(tree), ANDROID_CORE_CACHE=str(build / 'cores'))
        dest = tree / 'release'
        result = subprocess.run(['bash', 'scripts/android/release-apk.sh', '--version', '1.0.0', '--out', str(dest)],
                                cwd=tree, env=env, text=True, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        with tarfile.open(dest / 'pocket-ui-android-core-sources.tar') as tar:
            self.assertCountEqual([n for n in tar.getnames() if n.startswith('patches/')],
                                  {'patches/' + Path(p['path']).name for p in patches})
            for patch in patches:
                data = tar.extractfile('patches/' + Path(patch['path']).name).read()
                self.assertEqual(hashlib.sha256(data).hexdigest(), patch['sha256'], patch['path'])

        # The release offer and the app's licence list must agree even without a local download catalog.
        cli = [sys.executable, '-I', 'scripts/android/core_licences.py']
        cache = ['--cache', str(build / 'cores')]
        listing = build / 'CORES.tsv'
        subprocess.run(cli + ['list', *cache, '--out', str(listing)], cwd=tree, check=True)
        rows = [line.split('\t') for line in listing.read_text().splitlines()]
        offer = (dest / 'pocket-ui-android-SOURCE-OFFER.txt').read_text()
        intro, entries = offer.split('\nThe cores\n')
        self.assertIn('PicoDrive', intro)
        self.assertIn('MAME-NonCommercial', intro)
        self.assertIn('%d cores in the APK' % sum(r[5] == 'apk' for r in rows), intro)
        self.assertIn('%d optional downloads' % sum(r[5] == 'download' for r in rows), intro)
        self.assertEqual({r[0] for r in rows if r[5] == 'download'}, {'azahar', 'dolphin'})
        for cid, systems, licence, _, _, delivery, _ in rows:
            how = 'optional download' if delivery == 'download' else 'in the APK'
            self.assertIn('%s (%s), %s\n    licence:  %s\n' % (cid, systems.replace(',', ', '), how, licence), entries)
        (build / 'core-downloads/catalog.json').write_text('{"packages": []}')
        result = subprocess.run(cli + ['check', *cache, '--downloads', str(build / 'core-downloads')],
                                cwd=tree, text=True, capture_output=True)
        self.assertEqual(result.returncode, 1)
        self.assertIn('optional downloads differ', result.stdout)


def aligned_elf(tag):
    """A minimal AArch64 ELF64 whose LOAD segments are 16 KB aligned (as build-cores.py links them), `tag` after it."""
    import struct
    header = b"\x7fELF" + bytes([2, 1, 1, 0]) + bytes(8) + struct.pack("<HHIQQQIHHHHHH", 3, 183, 1, 0, 64, 0, 0, 64, 56, 2, 0, 0, 0)
    phdrs = b"".join(struct.pack("<IIQQQQQQ", 1, 5, i * 16384, i * 16384, i * 16384, 100, 100, 16384) for i in range(2))
    return header + phdrs + bytes(64) + tag


if __name__ == '__main__':
    unittest.main()
