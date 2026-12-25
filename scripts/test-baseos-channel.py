#!/usr/bin/env python3
"""Exercise the real channel tools with local files and a disposable Ed25519 key."""
import copy
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
TOOL = os.environ['STORE_TOOL']


def run(*args, ok=True, **kwargs):
    result = subprocess.run(args, text=True, capture_output=True, timeout=30, **kwargs)
    if (result.returncode == 0) != ok:
        raise AssertionError(f'{args[0]} returned {result.returncode}\n{result.stdout}\n{result.stderr}')
    return result.stdout if ok else result.stderr


MODELS = 'rg28xx rg34xx rg34xxsp rg35xxh rg35xxplus rg35xxpro rg35xxsp rg40xxh rg40xxv rgcubexx rgsp'.split()
NOTES = 'Starts faster.'
URL = 'https://downloads.example.org/'
MIRROR = 'https://mirror.example.org/'


def sha(data):
    return hashlib.sha256(data).hexdigest()


def archive(path, parts, mode='w'):
    with tarfile.open(path, mode, format=tarfile.USTAR_FORMAT) as tar:
        for name, data in parts.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))


def app_archive(path):
    elf = b'\x7fELF\x02\x01' + bytes(12) + b'\xb7\x00' + b'1.0.1'
    archive(path, {'./BASEOS-PORT': b'1\n', './RELEASE': b'1.0.1\n',
                   './bin/pocket-ui': elf, './bin/pocket-core': elf}, 'w:gz')


def payload(root, key, model, **changes):
    version = changes.get('version', '1.7.2.1')
    base, revision = version.rsplit('.', 1)
    build = f'v{base}-pocket.{revision}'
    name = f'pocket-ui-system-{version}-{model}.bosupd'
    gz = gzip.compress(model.encode(), mtime=0)
    image = sha(model.encode())
    generation = sha(b'loader')
    manifest = (f'format=baseos-update/1\ntarget={model}\nversion={version}\nbuild={build}\n'
                f'slot-sectors=1048576\nimage-size=536870912\nimage-sha256={image}\n'
                f'native-generation={generation}\n').encode()
    desc = dict(kind='pocket-ui-system/1', target=model, version=version, build=build,
                min_app='1.0.1', image_sha256=image, native_generation=generation,
                manifest_sha256=sha(manifest), manifest_size=len(manifest),
                rootfs_gz_sha256=sha(gz), rootfs_gz_size=len(gz))
    desc['from'] = ['1.6.0', '1.6.1', '1.7.2']
    desc.update(changes)
    description = root / 'pocket-ui-system.json'
    description.write_text(json.dumps(desc, sort_keys=True, separators=(',', ':')) + '\n')
    run(TOOL, 'sign', key, description)
    archive(root / name, {'manifest': manifest, description.name: description.read_bytes(),
                          'pocket-ui-system.sig': (root / 'pocket-ui-system.json.sig').read_bytes(),
                          'rootfs.img.gz': gz, 'baseos-update': b'fixture'})
    return ['--target', root / name, URL + name]


class Channel(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.key = self.root / 'fixture-key'
        run(TOOL, 'keygen', self.key)
        self.feed = self.root / 'update.json'
        self.app = self.root / 'pocket-ui-baseos-1.0.1.tar.gz'
        self.app.write_bytes(b'app')
        curl = self.root / 'curl'
        curl.write_text('''#!/bin/sh
set -eu
while [ "$1" != -o ]; do shift; done
folder=$(dirname "$0")
case $3 in
  https://mirror.example.org/*) if [ -f "$folder/bad-mirror" ]; then echo stale >"$2"; exit; fi ;;
  https://downloads.example.org/*|https://github.com/example/project/*) ;;
  *) exit 99 ;;
esac
cp "$folder/${3##*/}" "$2"
''')
        curl.chmod(0o755)
        self.url = 'https://downloads.example.org/' + self.app.name

    def signed(self):
        run(TOOL, 'verify', self.feed, self.key)
        return json.loads(self.feed.read_bytes())

    def test_round_trip(self):
        extra = dict(target='baseos-h700', system={'targets': {}, 'future': [True, None]},
                     future_field={'n': 123, 'items': ['one', {'two': False}]})
        initial = dict(format=1, app=dict(version='1.0.0', url=self.url, size=1, sha256='a'*64), **extra)
        for command, args, field in [
            ('update', ['1.0.1', self.app, self.url, 'New app'], 'version'),
            ('mirror', [self.url + '.mirror'], 'mirrors'),
            ('prefer', [self.url + '.first'], 'preferred_sources'),
        ]:
            with self.subTest(command=command):
                self.feed.write_text(json.dumps(initial))
                run(TOOL, command, self.key, self.feed, 'app', *args)
                data = self.signed()
                self.assertEqual({k: data.get(k) for k in extra}, extra)
                self.assertEqual(data['app'][field], '1.0.1' if command == 'update' else args)
                self.assertEqual(data['app']['url'], self.url)
                initial = data

    def test_unreadable_feed_is_not_replaced(self):
        self.feed.write_text('{"target":')
        run(TOOL, 'update', self.key, self.feed, 'app', '1.0.1', self.app, ok=False)
        self.assertEqual(self.feed.read_text(), '{"target":')

    def prepare(self):
        app_archive(self.app)
        self.feed.write_text('{"format":1,"target":"baseos-h700"}')
        run(TOOL, 'update', self.key, self.feed, 'app', '1.0.1', self.app, self.url, 'App notes')

    def system(self, *args, ok=True):
        return run(TOOL, 'system', self.key, self.feed, *args, ok=ok)

    def test_signed_payloads(self):
        self.prepare()
        app = self.signed()['app']
        targets = {model: payload(self.root, self.key, model) for model in MODELS}
        self.system(NOTES, *(arg for target in targets.values() for arg in target))
        full = self.signed()
        self.assertEqual(full['app'], app)
        self.assertEqual(set(full['system']['targets']), set(MODELS))
        self.assertNotIn('os', full)
        for model, (_, path, url) in targets.items():
            self.assertEqual(full['system']['targets'][model],
                             dict(url=url, mirrors=[], sha256=sha(path.read_bytes()), size=path.stat().st_size,
                                  image_sha256=sha(model.encode()), native_generation=sha(b'loader')))
        for cmd, args in [('update', ['1.0.1', self.app, self.url]), ('prefer', [self.url]), ('mirror', [self.url])]:
            run(TOOL, cmd, self.key, self.feed, 'app', *args)
            self.assertEqual(self.signed()['system'], full['system'])
        sp = targets['rg35xxsp']
        self.system(NOTES, *sp, MIRROR + sp[1].name)
        limited = self.signed()['system']
        self.assertEqual(list(limited['targets']), ['rg35xxsp'])
        self.assertEqual(limited['targets']['rg35xxsp']['mirrors'], [MIRROR + sp[1].name])
        self.assertEqual(limited['kind'], 'baseos-bosupd/1')
        self.assertEqual(limited['notes'], NOTES)
        self.system('--clear')
        self.assertNotIn('system', self.signed())

    def test_rejects_bad_payloads_before_resigning(self):
        self.prepare()
        before = self.signed()
        sp = payload(self.root, self.key, 'rg35xxsp')
        other = payload(self.root, self.key, 'rg28xx', min_app='1.0.2')
        for args in [(NOTES, *sp, *sp), (NOTES, *sp, *other), ('', *sp),
                     (NOTES, *sp, 'http://example.org/a'), (NOTES, *sp, *([sp[2]]*4))]:
            self.system(*args, ok=False)
        good = sp[1].read_bytes()
        for marker in [b'format=', b'"kind"', b'\x1f\x8b', b'baseos-update\0']:
            bad = bytearray(good)
            bad[bad.index(marker)] ^= 1
            sp[1].write_bytes(bad)
            self.system(NOTES, *sp, ok=False)
        for changes in [dict(kind='baseos-bosupd/1'), dict(build='bad'), dict(version='1.7.2'),
                        dict(manifest_sha256='0'*64), dict(rootfs_gz_size=1), dict(image_sha256='a'*64),
                        dict(native_generation='0'*64), dict(min_app='latest'), {'from': []}]:
            self.system(NOTES, *payload(self.root, self.key, 'rg35xxsp', **changes), ok=False)
        self.system(NOTES, *payload(self.root, self.key, 'unknown'), ok=False)
        self.assertEqual(self.signed(), before)
        self.feed.write_bytes(self.feed.read_bytes() + b' ')
        self.system('--clear', ok=False)

    def check(self, ok=True):
        env = dict(os.environ, PATH=str(self.root) + os.pathsep + os.environ['PATH'])
        return run('sh', HERE / 'release-channel.sh', '--check', self.feed, '--channel', 'baseos',
                   '--allow-foreign-key', '--key', self.key, ok=ok, env=env)

    def policy(self, ok=True):
        return run('python3', '-I', HERE / 'check-channel-sources.py', 'baseos', self.feed, ok=ok)

    def save(self, data):
        self.feed.write_text(json.dumps(data))
        run(TOOL, 'sign', self.key, self.feed)

    def test_no_os_or_unsigned_list(self):
        self.prepare()
        before = self.signed()
        run(TOOL, 'update', self.key, self.feed, 'os', '1', self.app, self.url, ok=False)
        self.assertEqual(before, self.signed())
        self.feed.write_bytes(self.feed.read_bytes() + b' ')
        self.assertIn('invalid BaseOS signature', self.check(ok=False))
        self.save(dict(before, os=before['app']))
        self.system('--clear', ok=False)
        self.policy(ok=False)
        self.assertIn('invalid channel', self.check(ok=False))

    def test_withdrawn_baseos(self):
        self.prepare()
        self.system(NOTES, *payload(self.root, self.key, 'rg35xxsp'))
        good = self.signed()
        for changes in [dict(version='1.7.0.1', build='v1.7.0-pocket.1'),
                        {'from': ['1.6.0', '1.7.0']}, {'from': ['1.7.0.2']}]:
            with self.subTest(tool='store-tool', changes=changes):
                self.system(NOTES, *payload(self.root, self.key, 'rg35xxsp', **changes), ok=False)
                self.assertEqual(self.signed(), good)
            with self.subTest(tool='source policy', changes=changes):
                feed = copy.deepcopy(good)
                feed['system'].update(changes)
                self.save(feed)
                self.policy(ok=False)
            self.save(good)

    def test_baseos_requires_previous_before_writing(self):
        self.prepare()
        out = self.root / 'out'
        out.mkdir()
        marker = out / 'keep'
        marker.touch()
        for channel in ['baseos', 'baseos-beta', 'beta-baseos']:
            with self.subTest(channel=channel):
                args = ['sh', HERE / 'release-channel.sh', '--repo', 'example/project', '--channel', channel,
                        '--allow-foreign-key', '--key', self.key, '--in', self.root, '--out', out]
                error = run(*args, ok=False)
                self.assertIn('--previous', error)
                self.assertIn('--initial', error)
                run(*args, '--previous', self.feed, '--initial', ok=False)
                self.assertTrue(marker.exists())

    def test_channel(self):
        app_archive(self.app)
        def build(folder, *args):
            run('sh', HERE / 'release-channel.sh', '--repo', 'example/project', '--channel', 'baseos-beta',
                '--allow-foreign-key', '--key', self.key, '--in', self.root, '--out', self.root / folder, *args)
            self.feed = self.root / folder / 'updates/baseos-beta/update.json'
            return self.signed()
        initial = build('app', '--initial')
        self.assertNotIn('system', initial)
        self.assertEqual(initial['target'], 'baseos-h700')
        sp = payload(self.root, self.key, 'rg35xxsp')
        mirror = MIRROR + sp[1].name
        beta = build('beta', '--previous', self.feed, '--system', NOTES, *sp, mirror)
        self.assertEqual(list(beta['system']['targets']), ['rg35xxsp'])
        carried = build('carried', '--previous', self.feed)
        self.assertEqual(carried, beta)
        self.policy()
        checked = self.check()
        self.assertIn(sp[2], checked)
        self.assertIn(mirror, checked)
        (self.root / 'bad-mirror').touch()
        self.assertIn('do not deploy', self.check(ok=False))
        self.assertNotIn('system', build('clear', '--previous', self.feed, '--system', '--clear'))

    def test_guards(self):
        self.prepare()
        self.system(NOTES, *payload(self.root, self.key, 'rg35xxsp'))
        good = self.signed()
        for empty in [None, {}, {'targets': {}}]:
            self.save(dict(good, system=empty))
            self.policy()
            self.check()
        for field, value in [
            ('os', None), ('target', None), ('target', 'other'), ('model', 'unknown'),
            ('version', '1.7.2'), ('build', 'wrong'), ('min_app', 'x'), ('from', []), ('notes', ''),
            ('kind', 'pocket-ui-system/1'), ('url', 'https:///bad'), ('mirrors', ['http://example.org/file']),
            ('url', 'https://pocketui.xyz/file'), ('mirrors', ['https://cdn.vercel.app/payload']),
            ('size', 0), ('size', True), ('size', 545 << 20), ('sha256', 'g'*64),
            ('image_sha256', 'a'*63), ('native_generation', '0'*64), ('native_generation', 'xyz'),
        ]:
            with self.subTest(field=field, value=value):
                feed = copy.deepcopy(good)
                system = feed['system']
                targets = system['targets']
                if field == 'target' and value is None:
                    del feed['target']
                elif field in ('target', 'os'):
                    feed[field] = value
                elif field == 'model':
                    targets[value] = targets.pop('rg35xxsp')
                elif field in system:
                    system[field] = value
                else:
                    targets['rg35xxsp'][field] = value
                self.save(feed)
                self.policy(ok=False)
                self.assertIn('invalid channel', self.check(ok=False))


if __name__ == '__main__':
    unittest.main()
