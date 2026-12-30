#!/usr/bin/env python3
"""Tests of scripts/package-complete.py with tiny fake packages; no build, no device: python3 -I scripts/test-package-complete.py

Red before (20.11.2026): the 0.6 Brick card had ppsspp_libretro.so without PPSSPP's system files (every PSP game ended
after 1 s); the same check on the real card and its card-update zip reported the 5 files missing."""
import importlib.util
import io
import json
import tarfile
import tempfile
import unittest
import zipfile
from contextlib import redirect_stdout
from pathlib import Path

spec = importlib.util.spec_from_file_location('complete', Path(__file__).with_name('package-complete.py'))
complete = importlib.util.module_from_spec(spec)
spec.loader.exec_module(complete)

SCUMM = ['scummvm/extra/sky.cpt', 'scummvm/theme/scummmodern.zip']


def tree(root, names, data=b'x'):
    for name in names:
        p = Path(root) / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(data)


def run(*args):
    out = io.StringIO()
    with redirect_stdout(out):
        rc = complete.main(['package-complete.py', *map(str, args)])
    return rc, out.getvalue()


class Brick(unittest.TestCase):
    def card(self, root, cores, data):
        app = 'pocket-ui/app/'
        tree(root, [app + f'cores/{c}_libretro.so' for c in cores] + [app + 'bios-data/' + d for d in data])
        return Path(root)

    def test_psp_without_its_system_files_fails_like_the_060_card(self):
        with tempfile.TemporaryDirectory() as t:
            card = self.card(t, ['gambatte', 'ppsspp', 'scummvm'], SCUMM)
            rc, out = run('brick', card)
            self.assertEqual(rc, 1)
            self.assertIn('MISSING ppsspp: 4 of 4', out)
            self.assertIn('PPSSPP/ppge_atlas.zim', out)

    def test_card_with_every_core_s_files_is_complete(self):
        with tempfile.TemporaryDirectory() as t:
            card = self.card(t, ['gambatte', 'ppsspp', 'scummvm', 'flycast', 'nodosumi'], SCUMM + complete.PSP)
            self.assertEqual(run('brick', card)[0], 0)

    def test_an_empty_system_file_counts_as_missing(self):
        with tempfile.TemporaryDirectory() as t:
            card = self.card(t, ['ppsspp'], complete.PSP)
            (card / 'pocket-ui/app/bios-data/PPSSPP/ppge_atlas.zim').write_bytes(b'')
            rc, out = run('brick', card)
            self.assertEqual(rc, 1)
            self.assertIn('1 of 4', out)

    def test_files_only_in_roms_bios_do_not_count_and_prepopulated_roms_bios_is_refused(self):
        # A Wi-Fi update replaces app/ only; Roms/bios is seeded from app/bios-data by start.sh.
        # Shipping Roms/bios/PPSSPP, Roms/bios/scummvm, or Roms/bios/.pocket-ui-data in the card archive is refused.
        with tempfile.TemporaryDirectory() as t:
            card = self.card(t, ['ppsspp'], [])
            tree(t, ['Roms/bios/' + f for f in complete.PSP])
            rc, out = run('brick', card)
            self.assertEqual(rc, 1)
            self.assertIn('pre-populates Roms/bios', out)
        for bad in ('Roms/bios/PPSSPP/compat.ini', 'roms/BIOS/scummvm/extra/sky.cpt', 'Roms/bios/.pocket-ui-data'):
            with tempfile.TemporaryDirectory() as t:
                card = self.card(t, ['ppsspp'], complete.PSP)
                tree(t, [bad])
                rc, out = run('brick', card)
                self.assertEqual(rc, 1, bad)
                self.assertIn('pre-populates Roms/bios', out)

    def test_version_aware_vfpu_and_psp_manifest_validation(self):
        with tempfile.TemporaryDirectory() as t:
            root = Path(t)
            # 1.20.4 pin requires vfpu/
            c1204 = self.card(root / 'c1204', ['ppsspp'], complete.PSP)
            tree(c1204, ['pocket-ui/app/licences/cores/CORES.txt'], data=b'ppsspp fa50bb1976065c4f8b1b47af227d367fe9771555 ppsspp_libretro.so 00\n')
            rc, out = run('brick', c1204)
            self.assertEqual(rc, 1, out)
            self.assertIn('1.20.4 pin', out)
            tree(c1204, ['pocket-ui/app/bios-data/' + complete.PSP_VFPU_1204])
            self.assertEqual(run('brick', c1204)[0], 0)
            # 2.0.2 pin passes without vfpu/ and refuses stray vfpu/
            c202 = self.card(root / 'c202', ['ppsspp'], complete.PSP)
            tree(c202, ['pocket-ui/app/licences/cores/CORES.txt'], data=b'ppsspp facf1f401c5fe1cf56c66463352c80ec1f2f7419 ppsspp_libretro.so 00\n')
            self.assertEqual(run('brick', c202)[0], 0)
            tree(c202, ['pocket-ui/app/bios-data/' + complete.PSP_VFPU_1204])
            rc, out = run('brick', c202)
            self.assertEqual(rc, 1, out)
            self.assertIn('must not ship legacy vfpu/', out)
            # --psp-manifest verifies exact paths, sizes, hashes, and rejects extra/damaged files
            manifest = root / 'psp.tsv'
            import hashlib
            rows = []
            for f in complete.PSP:
                rel = f[len('PPSSPP/'):]
                rows.append(f'{rel}\t1\t{hashlib.sha256(b"x").hexdigest()}')
            manifest.write_text('\n'.join(rows) + '\n', encoding='utf-8')
            cm = self.card(root / 'cm', ['ppsspp'], complete.PSP)
            self.assertEqual(run('brick', cm, '--psp-manifest', manifest)[0], 0)
            tree(cm, ['pocket-ui/app/bios-data/PPSSPP/extra.ini'])
            rc, out = run('brick', cm, '--psp-manifest', manifest)
            self.assertEqual(rc, 1)
            self.assertIn('unexpected file(s)', out)
            (cm / 'pocket-ui/app/bios-data/PPSSPP/extra.ini').unlink()
            (cm / 'pocket-ui/app/bios-data/PPSSPP/compat.ini').write_bytes(b'y')
            rc, out = run('brick', cm, '--psp-manifest', manifest)
            self.assertEqual(rc, 1)
            self.assertIn('sha256 mismatch', out)

    def test_wifi_update_asset_packages_verified_against_psp_manifest(self):
        import hashlib
        with tempfile.TemporaryDirectory() as t:
            root = Path(t)
            good_sha = hashlib.sha256(b'x').hexdigest()
            bad_sha = hashlib.sha256(b'y').hexdigest()
            manifest = root / 'psp.tsv'
            manifest.write_text(
                '\n'.join(f'{f[len("PPSSPP/"):]}\t1\t{good_sha}' for f in complete.PSP) + '\n',
                encoding='utf-8',
            )

            def make_update(assets):
                buf = io.BytesIO()
                with tarfile.open(fileobj=buf, mode='w:gz') as tar:
                    body = json.dumps({'format': 1, 'assets': assets}).encode()
                    info = tarfile.TarInfo('asset-packages.json')
                    info.size = len(body)
                    tar.addfile(info, io.BytesIO(body))
                up = root / 'update.zip'
                with zipfile.ZipFile(up, 'w') as z:
                    z.writestr('pocket-ui-brick-1.1.0.tar.gz', buf.getvalue())
                return up

            good_assets = [{'path': 'cores/ppsspp_libretro.so', 'size': 9, 'sha256': good_sha}] + [
                {'path': 'bios-data/' + f, 'size': 1, 'sha256': good_sha} for f in complete.PSP
            ]
            self.assertEqual(run('brick', make_update(good_assets), '--psp-manifest', manifest)[0], 0)
            bad_hash_assets = [dict(a, sha256=bad_sha) if a['path'].endswith('compat.ini') else a for a in good_assets]
            rc, out = run('brick', make_update(bad_hash_assets), '--psp-manifest', manifest)
            self.assertEqual(rc, 1)
            self.assertIn('sha256 mismatch', out)
            no_hash_assets = [{k: v for k, v in a.items() if k != 'sha256'} if a['path'].endswith('compat.ini') else a for a in good_assets]
            rc, out = run('brick', make_update(no_hash_assets), '--psp-manifest', manifest)
            self.assertEqual(rc, 1)
            self.assertIn('no bytes or sha256', out)

    def test_baseos_card_and_ota_tarball(self):
        with tempfile.TemporaryDirectory() as t:
            root = Path(t)
            buf = io.BytesIO()
            with tarfile.open(fileobj=buf, mode='w:gz') as tar:
                for rel in ['cores/ppsspp_libretro.so'] + ['bios-data/' + f for f in complete.PSP]:
                    info = tarfile.TarInfo('./' + rel)
                    info.size = 1
                    tar.addfile(info, io.BytesIO(b'x'))
            ota = root / 'pocket-ui-baseos-1.1.0-beta.1.tar.gz'
            ota.write_bytes(buf.getvalue())
            rc, out = run('baseos', ota)
            self.assertEqual(rc, 0, out)

    def test_a_new_core_must_say_what_it_needs(self):
        with tempfile.TemporaryDirectory() as t:
            card = self.card(t, ['gambatte', 'brandnew'], [])
            rc, out = run('brick', card)
            self.assertEqual(rc, 1)
            self.assertIn('brandnew: new core without an entry in NEEDS', out)

    def test_a_core_es_systems_offers_must_be_on_the_card(self):
        with tempfile.TemporaryDirectory() as t:
            card = self.card(t, ['gpsp'], [])
            (card / 'pocket-ui/app/es_systems.cfg').write_text(
                '<systemList><system><name>gba</name><emulators><emulator name="pocket-core"><cores>'
                '<core default="true">gpsp</core><core>mgba</core></cores></emulator></emulators></system></systemList>')
            rc, out = run('brick', card)
            self.assertEqual(rc, 1)
            self.assertIn('mgba: es_systems.cfg offers it', out)

    def test_card_zip_and_wifi_update_are_read_like_the_folder(self):
        with tempfile.TemporaryDirectory() as t:
            card = self.card(Path(t) / 'card', ['ppsspp'], [])
            with zipfile.ZipFile(Path(t) / 'card.zip', 'w') as z:
                for p in card.rglob('*'):
                    if p.is_file():
                        z.write(p, p.relative_to(card).as_posix())
            self.assertEqual(run('brick', Path(t) / 'card.zip')[0], 1)
            # The Wi-Fi update: cores and bios-data are separate packages listed in asset-packages.json.
            assets = [{'path': 'cores/ppsspp_libretro.so', 'size': 9}] + [{'path': 'bios-data/' + f, 'size': 9} for f in complete.PSP]
            for listed, want in ((assets, 0), (assets[:1], 1)):
                buf = io.BytesIO()
                with tarfile.open(fileobj=buf, mode='w:gz') as tar:
                    body = json.dumps({'format': 1, 'assets': listed}).encode()
                    info = tarfile.TarInfo('asset-packages.json')
                    info.size = len(body)
                    tar.addfile(info, io.BytesIO(body))
                update = Path(t) / 'update.zip'
                with zipfile.ZipFile(update, 'w') as z:
                    z.writestr('pocket-ui-brick-9.9.9.tar.gz', buf.getvalue())
                    z.writestr('update.json', '{}')
                self.assertEqual(run('brick', update)[0], want, listed)


class Android(unittest.TestCase):
    def apk(self, path, cores, system, listed=None):
        with zipfile.ZipFile(path, 'w') as z:
            for c in cores:
                z.writestr(f'lib/arm64-v8a/lib{c}_libretro.so', b'x')
            for f in system:
                z.writestr('assets/system/' + f, b'x')
            if listed is not None:
                z.writestr('assets/cores.json', json.dumps({'cores': [{'id': c} for c in listed]}))
        return path

    def test_apk_with_psp_files_is_complete_and_without_fails(self):
        with tempfile.TemporaryDirectory() as t:
            self.assertEqual(run('android', self.apk(Path(t) / 'a.apk', ['mgba', 'ppsspp'], complete.PSP))[0], 0)
            self.assertEqual(run('android', self.apk(Path(t) / 'b.apk', ['mgba', 'ppsspp'], []))[0], 1)

    def test_a_listed_core_must_be_in_the_apk(self):
        with tempfile.TemporaryDirectory() as t:
            rc, out = run('android', self.apk(Path(t) / 'a.apk', ['mgba'], [], ['mgba', 'dsperate']))
            self.assertEqual(rc, 1)
            self.assertIn('dsperate: assets/cores.json lists it', out)

    def test_a_core_the_lock_pins_must_be_in_the_apk(self):
        # 01.12.2026: the kit's android-060 core cache had no armGBA; cores.json came from that cache, so only the lock
        # (what Runs on offers) shows the gap.
        with tempfile.TemporaryDirectory() as t:
            lock = Path(t) / 'cores.lock.json'
            lock.write_text(json.dumps({'cores': [{'id': 'mgba'}, {'id': 'armgba'}]}))
            rc, out = run('android', self.apk(Path(t) / 'a.apk', ['mgba'], [], ['mgba']), '--lock', lock)
            self.assertEqual(rc, 1)
            self.assertIn('armgba: ', out)
            self.assertIn('pins it', out)
            self.assertEqual(run('android', self.apk(Path(t) / 'b.apk', ['mgba', 'armgba'], [], ['mgba', 'armgba']),
                                 '--lock', lock)[0], 0)
            self.assertEqual(run('android', self.apk(Path(t) / 'c.apk', ['mgba'], [], ['mgba']), '--lock', Path(t) / 'none.json')[0], 2)
            # only the lock's abi counts: an armGBA for another abi is none the app can load
            lock.write_text(json.dumps({'abi': 'arm64-v8a', 'cores': [{'id': 'mgba'}, {'id': 'armgba'}]}))
            d = self.apk(Path(t) / 'd.apk', ['mgba'], [], ['mgba'])
            with zipfile.ZipFile(d, 'a') as z:
                z.writestr('lib/armeabi-v7a/libarmgba_libretro.so', b'x')
            rc, out = run('android', d, '--lock', lock)
            self.assertEqual(rc, 1)
            self.assertIn('lib/arm64-v8a/libarmgba_libretro.so', out)

    def test_the_real_lock_pins_armgba(self):
        lock = json.loads((Path(__file__).resolve().parents[1] / 'android/cores.lock.json').read_text())
        self.assertIn('armgba', {c['id'] for c in lock['cores']})

    def test_every_core_in_the_real_android_lock_has_a_needs_entry(self):
        lock = json.loads((Path(__file__).resolve().parents[1] / 'android/cores.lock.json').read_text())
        ids = sorted(c['id'] for c in lock['cores'])
        bundled = sorted(c['id'] for c in lock['cores'] if c.get('delivery') != 'download')
        self.assertIn('gba_ds', ids)
        self.assertIn('picodrive', ids)
        self.assertIn('swanstation', ids)
        self.assertIn('mednafen_pce_fast', ids)
        self.assertIn('nestopia', ids)
        missing = [cid for cid in ids if cid not in complete.NEEDS]
        self.assertEqual(missing, [], f'android/cores.lock.json cores missing from NEEDS: {missing}')
        needed_files = sorted({f for cid in bundled for f in complete.NEEDS[cid]})
        with tempfile.TemporaryDirectory() as t:
            apk = self.apk(Path(t) / 'all.apk', bundled, needed_files, bundled)
            rc, out = run('android', apk, '--lock', Path(__file__).resolve().parents[1] / 'android/cores.lock.json')
            self.assertEqual(rc, 0, out)


class DarkOS(unittest.TestCase):
    def test_own_cores_pass_and_host_psp_is_a_device_check(self):
        with tempfile.TemporaryDirectory() as t:
            tree(t, ['pocket-ui/app/bin/cores/dsperate_libretro.so'])
            rc, out = run('darkos', t)
            self.assertEqual(rc, 0)
            self.assertIn("device check (dArkOS's own ppsspp): roms/bios/PPSSPP/ppge_atlas.zim", out)

    def test_a_shipped_psp_core_without_a_bios_folder_fails(self):
        with tempfile.TemporaryDirectory() as t:
            tree(t, ['pocket-ui/app/bin/cores/ppsspp_libretro.so'])
            self.assertEqual(run('darkos', t)[0], 1)


class ArmgbaNeeds(unittest.TestCase):
    def test_armgba_is_a_known_core_with_its_own_bios_on_the_brick_and_darkos(self):
        for platform, core in [('brick', 'app/cores/armgba_libretro.so'), ('darkos', 'app/bin/cores/armgba_libretro.so')]:
            with self.subTest(platform=platform), tempfile.TemporaryDirectory() as t:
                tree(t, [core])
                rc, out = run(platform, t)
                self.assertEqual(rc, 0, out)
                self.assertNotIn('new core without an entry in NEEDS', out)


class RocknixOnly(unittest.TestCase):
    def test_brick_card_and_darkos_port_reject_hakux(self):
        for platform, core in [('brick', 'app/cores/gpsp_libretro.so'), ('darkos', 'app/bin/cores/gpsp_libretro.so')]:
            with self.subTest(platform=platform), tempfile.TemporaryDirectory() as t:
                tree(t, [core, 'app/hakux/hakux_libretro.so'])
                rc, out = run(platform, t)
                self.assertEqual(rc, 1)
                self.assertIn('ROCKNIX hakuX bundle', out)


class RocknixBundle(unittest.TestCase):
    """Red before (25.11.2026, AUDIT-071): the real 0.7.1 install zip, card zip, OTA tarball and offline update had no hakuX
    and no bsnes-hd, and nothing said so; the check on them names both (the 0.7.2 ones: bsnes-hd). armGBA joined them on
    01.12.2026. 0.9: SOURCE-OFFER.txt replaces bundled source.tar.gz, and hakuX moves out of the base OTA tarball into its
    own companion pocket-ui-hakux-*-aarch64.tar.gz archive (and inside the offline update zip alongside the base OTA)."""
    PARTS = [rel for rel, _ in complete.ROCKNIX_BUNDLE]
    HAKUX_PARTS = [rel for rel, _ in complete.HAKUX_BUNDLE]

    def layouts(self, t, skip=None):
        """The four ROCKNIX payloads with everything but `skip` in them."""
        def files(home, hakux_home=None):
            names = {home + 'pocket-ui': b'x', home + 'pocket-core': b'x'}
            for rel in self.PARTS:
                if rel != skip:
                    names[home + rel] = b'x'
            if hakux_home is not None:
                for rel in self.HAKUX_PARTS:
                    if rel != skip:
                        names[hakux_home + rel] = b'x'
            return names

        def tgz(names):
            buf = io.BytesIO()
            with tarfile.open(fileobj=buf, mode='w:gz') as tf:
                for name, data in names.items():
                    info = tarfile.TarInfo('./' + name)
                    info.size = len(data)
                    tf.addfile(info, io.BytesIO(data))
            return buf.getvalue()

        out = {}
        install = Path(t) / 'pocket-ui-9.8.7-rocknix-install.zip'
        with zipfile.ZipFile(install, 'w') as z:
            for name, data in files('pocket-ui-9.8.7-rocknix-install/files/', 'pocket-ui-9.8.7-rocknix-install/').items():
                z.writestr(name, data)
        out['install zip'] = install
        seed = tgz(files('pocket-ui/releases/9.8.7/', 'pocket-ui/releases/9.8.7/'))
        card = Path(t) / 'pocket-ui-9.8.7-rocknix-card.zip'
        with zipfile.ZipFile(card, 'w') as z:
            z.writestr('mount-storage.sh', 'hook')
            z.writestr('pocket-ui-seed.tar.gz', seed)
        out['card zip'] = card
        ota = Path(t) / 'pocket-ui-9.8.7-aarch64.tar.gz'
        ota.write_bytes(tgz(files('', None)))
        out['OTA tarball'] = ota
        hakux_tar = Path(t) / 'pocket-ui-hakux-0.38.0-aarch64.tar.gz'
        hakux_tar.write_bytes(tgz({rel: b'x' for rel, _ in complete.HAKUX_COMPANION_REQUIRED if rel != skip}))
        offline = Path(t) / 'pocket-ui-update-9.8.7-rocknix.zip'
        with zipfile.ZipFile(offline, 'w') as z:
            z.writestr('update.json', '{}')
            z.writestr(ota.name, ota.read_bytes())
            z.writestr(hakux_tar.name, hakux_tar.read_bytes())
        out['offline update'] = offline
        return out

    def test_every_rocknix_package_with_all_five_is_complete(self):
        with tempfile.TemporaryDirectory() as t:
            for what, path in self.layouts(t).items():
                with self.subTest(package=what):
                    rc, out = run('rocknix', path)
                    self.assertEqual(rc, 0, out)
                    self.assertIn('hakuX, gpSP, DSperate, bsnes-hd and armGBA', out)

    def test_each_missing_part_is_red_in_every_package(self):
        for skip, what in complete.ROCKNIX_BUNDLE + complete.HAKUX_BUNDLE:
            with tempfile.TemporaryDirectory() as t:
                for package, path in self.layouts(t, skip).items():
                    if package == 'OTA tarball' and skip.startswith('hakux/'):
                        continue
                    with self.subTest(missing=skip, package=package):
                        rc, out = run('rocknix', path)
                        self.assertEqual(rc, 1, out)
                        self.assertIn(f'MISSING {what}: ', out)
                        self.assertIn(skip, out)

    def test_base_ota_rejects_hakux_and_packages_reject_source_tarballs(self):
        with tempfile.TemporaryDirectory() as t:
            # Base OTA must never carry hakux/
            buf = io.BytesIO()
            with tarfile.open(fileobj=buf, mode='w:gz') as tf:
                for name in ['pocket-ui', 'pocket-core'] + self.PARTS + self.HAKUX_PARTS:
                    info = tarfile.TarInfo('./' + name)
                    info.size = 1
                    tf.addfile(info, io.BytesIO(b'x'))
            bad_ota = Path(t) / 'pocket-ui-9.8.7-aarch64.tar.gz'
            bad_ota.write_bytes(buf.getvalue())
            rc, out = run('rocknix', bad_ota)
            self.assertEqual(rc, 1, out)
            self.assertIn('base ROCKNIX OTA must not carry', out)
            # Bundled source.tar.gz is forbidden in ROCKNIX, Brick, and dArkOS
            tree(Path(t) / 'folder', ['pocket-ui', 'pocket-core'] + self.PARTS + self.HAKUX_PARTS + ['cores/gpsp/source.tar.gz'])
            rc, out = run('rocknix', Path(t) / 'folder')
            self.assertEqual(rc, 1, out)
            self.assertIn('bundled GPL source tarball', out)
            # Companion rocknix-hakux archive check
            comp = Path(t) / 'pocket-ui-hakux-0.38.0-aarch64.tar.gz'
            buf = io.BytesIO()
            with tarfile.open(fileobj=buf, mode='w:gz') as tf:
                for rel, _ in complete.HAKUX_COMPANION_REQUIRED:
                    info = tarfile.TarInfo('./' + rel)
                    info.size = 1
                    tf.addfile(info, io.BytesIO(b'x'))
            comp.write_bytes(buf.getvalue())
            self.assertEqual(run('rocknix-hakux', comp)[0], 0)
            buf2 = io.BytesIO()
            with tarfile.open(fileobj=buf2, mode='w:gz') as tf:
                for rel, _ in complete.HAKUX_COMPANION_REQUIRED[1:]:
                    info = tarfile.TarInfo('./' + rel)
                    info.size = 1
                    tf.addfile(info, io.BytesIO(b'x'))
            comp.write_bytes(buf2.getvalue())
            self.assertEqual(run('rocknix-hakux', comp)[0], 1)
            # Offline update ZIP with split/duplicate companion tars must fail
            split_zip = Path(t) / 'pocket-ui-update-0.9.0-rocknix.zip'
            app_buf = io.BytesIO()
            with tarfile.open(fileobj=app_buf, mode='w:gz') as tf:
                for rel in ['pocket-ui', 'pocket-core'] + self.PARTS:
                    info = tarfile.TarInfo('./' + rel)
                    info.size = 1
                    tf.addfile(info, io.BytesIO(b'x'))
            h1, h2 = io.BytesIO(), io.BytesIO()
            with tarfile.open(fileobj=h1, mode='w:gz') as tf:
                info = tarfile.TarInfo('./hakux/hakux_libretro.so'); info.size = 1; tf.addfile(info, io.BytesIO(b'x'))
            with tarfile.open(fileobj=h2, mode='w:gz') as tf:
                info = tarfile.TarInfo('./hakux/hakux_libretro.info'); info.size = 1; tf.addfile(info, io.BytesIO(b'x'))
            with zipfile.ZipFile(split_zip, 'w') as z:
                z.writestr('pocket-ui-0.9.0-aarch64.tar.gz', app_buf.getvalue())
                z.writestr('pocket-ui-hakux-0.38.0-aarch64.tar.gz', h1.getvalue())
                z.writestr('pocket-ui-hakux-0.39.0-aarch64.tar.gz', h2.getvalue())
            rc, out = run('rocknix', split_zip)
            self.assertEqual(rc, 1, out)
            self.assertIn('expected exactly one companion', out)

    def test_an_empty_file_counts_as_missing_and_a_non_package_is_red(self):
        with tempfile.TemporaryDirectory() as t:
            tree(t, ['pocket-ui', 'pocket-core'] + [rel for rel in self.PARTS + self.HAKUX_PARTS if rel != 'cores/gpsp_libretro.so'])
            tree(t, ['cores/gpsp_libretro.so'], data=b'')
            rc, out = run('rocknix', t)
            self.assertEqual(rc, 1)
            self.assertIn('gpSP', out)
        with tempfile.TemporaryDirectory() as t:
            tree(t, ['cores/gpsp_libretro.so'])
            rc, out = run('rocknix', t)
            self.assertEqual(rc, 1)
            self.assertIn('not a ROCKNIX package', out)


class Tree(unittest.TestCase):
    def test_unpacked_storage_tree(self):
        with tempfile.TemporaryDirectory() as t:
            tree(t, ['pocket-ui/releases/0.6.0/cores/ppsspp_libretro.so'] + ['roms/bios/' + f for f in complete.PSP])
            args = ('tree', t, '--cores', 'pocket-ui/releases/*/cores', '--system', 'roms/bios')
            self.assertEqual(run(*args)[0], 0)
            (Path(t) / 'roms/bios/PPSSPP/compat.ini').unlink()
            self.assertEqual(run(*args)[0], 1)

    def test_wrong_call_is_2(self):
        self.assertEqual(run('nope', '.')[0], 2)
        self.assertEqual(run('brick', '/does/not/exist')[0], 2)


if __name__ == '__main__':
    unittest.main()
