#!/usr/bin/env python3
"""Only changed Brick components move to a new release; every part names GitHub only, unless the emergency switch keeps the website."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
WEBSITE = 'https://pocketui.xyz/updates/brick/assets/'


@unittest.skipUnless(os.environ.get('STORE_TOOL'), 'needs the built store-tool')
class RepointParts(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.tool = os.environ['STORE_TOOL']
        self.key = self.root / 'test-key'
        subprocess.run([self.tool, 'keygen', str(self.key)], check=True, stdout=subprocess.DEVNULL)
        self.env = dict(os.environ, POCKETUI_SIGNING_KEY=str(self.key), BRICK_PUBLISH_VERIFY_KEY=str(self.key), POCKETUI_PUBLIC_REPO='owner/repo')
        self.app = self.root / 'app'
        for name, data in [('bin/pocket-ui', b'program'), ('cores/stable.so', b'stable'), ('cores/changed.so', b'old')]:
            path = self.app / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        self.live_names = self.root / 'live-names'
        self.live_names.write_text('placeholder\n')

    def prepare(self, channel, version, mirrored):
        """What the publisher leaves: archives, packages and a signed list."""
        base = f'https://github.com/owner/repo/releases/download/v{version}'
        release, website = channel / 'release', channel / 'updates/brick'
        subprocess.run(['python3', str(ROOT / 'scripts/brick-update-pack.py'), *(['--site-mirror'] if mirrored else []),
            str(self.app), str(release), str(website), base, version], check=True, stdout=subprocess.DEVNULL)
        archive = release / f'pocket-ui-brick-{version}.tar.gz'
        app_url = f'https://pocketui.xyz/updates/brick/{archive.name}' if mirrored else f'{base}/{archive.name}'
        subprocess.run([self.tool, 'update', str(self.key), str(website / 'update.json'), 'app', version, str(archive), app_url],
            check=True, stdout=subprocess.DEVNULL)
        # The optional cheat pack sits beside the packages and is no tar; repointing must leave it alone.
        self.pack = website / 'assets' / ('cheats-' + hashlib.sha256(b'cheat pack').hexdigest() + '.pack')
        self.pack.write_bytes(b'cheat pack')
        return archive

    def repoint(self, channel, version, prior, switch):
        return subprocess.run(['python3', str(ROOT / 'scripts/brick-repoint-parts.py'), str(channel), version, prior,
            '--live-names', str(self.live_names), *(['--site-mirror'] if switch else [])], env=self.env, capture_output=True, text=True)

    def packages(self, archive):
        with tarfile.open(archive) as tar:
            self.assertEqual(tar.extractfile('bin/pocket-ui').read(), b'program')
            return {a['path']: a['package'] for a in json.load(tar.extractfile('asset-packages.json'))['assets']}

    def policy(self, channel, archive, *options):
        return subprocess.run(['python3', str(ROOT / 'scripts/check-channel-sources.py'), 'brick', str(channel / 'updates/brick/update.json'),
            'owner/repo', '--app', str(archive), *options], capture_output=True, text=True)

    def test_unchanged_package_keeps_old_tag_and_hash_and_github_is_the_only_source(self):
        for mirrored in (False, True):
            with self.subTest(input_names_the_website=mirrored):
                self.live_names.write_text('placeholder\n')
                (self.app / 'cores/changed.so').write_bytes(b'old')
                prior, previous = 'brick-parts-older', None
                for version in ['9.9.8', '9.9.9']:
                    if previous:
                        (self.app / 'cores/changed.so').write_bytes(b'new')
                    channel = self.root / f'{version}-{mirrored}'
                    archive = self.prepare(channel, version, mirrored)
                    result = self.repoint(channel, version, prior, False)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(self.pack.read_bytes(), b'cheat pack', 'the cheat pack stays as it is')
                    inventory = self.packages(archive)
                    for package in inventory.values():
                        name = package['url'].rsplit('/', 1)[1]
                        self.assertEqual(hashlib.sha256((channel / 'updates/brick/assets' / name).read_bytes()).hexdigest(), package['sha256'])
                        self.assertEqual(package['mirrors'], [], 'the website is no source, whatever the input said')
                    checked = self.policy(channel, archive)
                    self.assertEqual(checked.returncode, 0, checked.stderr)
                    app = json.loads((channel / 'updates/brick/update.json').read_text())['app']
                    self.assertEqual(app['url'], f'https://github.com/owner/repo/releases/download/v{version}/{archive.name}')
                    self.assertEqual(app.get('mirrors', []), [])
                    if previous:
                        self.assertEqual(inventory['cores/stable.so']['url'], previous['cores/stable.so']['url'])
                        self.assertEqual(inventory['cores/stable.so']['sha256'], previous['cores/stable.so']['sha256'])
                        self.assertIn('/brick-parts-9.9.9/', inventory['cores/changed.so']['url'])
                        report = json.loads((channel / 'parts-report.json').read_text())
                        self.assertEqual(report['stay_in'], {'brick-parts-9.9.8': 1})
                        self.assertEqual(report['new_in'], {'brick-parts-9.9.9': 1})
                        self.assertEqual(len(list((channel / 'parts-new').iterdir())), 1)
                    previous = inventory
                    prior = 'brick-parts-' + version
                    self.live_names.write_text('\n'.join(p['url'].rsplit('/', 1)[1] for p in inventory.values()) + '\n')

    def test_the_emergency_switch_keeps_the_website_mirror_of_every_package(self):
        channel = self.root / 'emergency'
        archive = self.prepare(channel, '9.9.9', True)
        result = self.repoint(channel, '9.9.9', 'brick-parts-older', True)
        self.assertEqual(result.returncode, 0, result.stderr)
        for package in self.packages(archive).values():
            name = package['url'].rsplit('/', 1)[1]
            self.assertIn('/brick-parts-9.9.9/', package['url'], 'GitHub stays the first source')
            self.assertEqual(package['mirrors'], [WEBSITE + name])
        self.assertEqual(self.policy(channel, archive, '--site-mirror').returncode, 0)
        self.assertNotEqual(self.policy(channel, archive).returncode, 0, 'such a list is no normal release')
        app = json.loads((channel / 'updates/brick/update.json').read_text())['app']
        self.assertEqual(app['url'], f'https://pocketui.xyz/updates/brick/{archive.name}')

    def test_the_emergency_switch_refuses_packages_without_a_mirror_and_changes_nothing(self):
        channel = self.root / 'bare'
        self.prepare(channel, '9.9.9', False)
        files = lambda: {p.relative_to(channel): p.read_bytes() for p in channel.rglob('*') if p.is_file()}
        before = files()
        result = self.repoint(channel, '9.9.9', 'brick-parts-older', True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('2 of 2 packages name no mirror', result.stderr)
        self.assertEqual(files(), before)


if __name__ == '__main__':
    unittest.main()
