#!/usr/bin/env python3
"""Check where a production list sends devices, without downloading or changing signed bytes.

  check-channel-sources.py stable|brick|darkos LIST [OWNER/NAME] [--app TARBALL] [--site-mirror]
  check-channel-sources.py baseos LIST [OWNER/NAME]
  check-channel-sources.py --detect LIST CHANNEL

Every address in `url`, `preferred_sources` and `mirrors` must be a file of the public repository's GitHub Releases.
--app TARBALL       the app archive the list names: the same rule for every part in its asset-packages.json
--site-mirror       emergency lists only: also allow https://pocketui.xyz/updates/<channel>/"""
import hashlib
import json
import re
import sys
import tarfile
from pathlib import Path
from urllib.parse import urlsplit

MODELS = {'rg28xx', 'rg34xx', 'rg34xxsp', 'rg35xxh', 'rg35xxplus', 'rg35xxpro',
          'rg35xxsp', 'rg40xxh', 'rg40xxv', 'rgcubexx', 'rgsp'}
BASEOS = ('baseos', 'baseos-beta', 'beta-baseos')
REPO = 'robbyczgw-cla/pocket-ui'
FIELDS = ('url', 'preferred_sources', 'mirrors')
KINDS = ('app', 'hakux', 'os', 'sd_image', 'install_zip')


def require(ok, message):
    if not ok:
        raise ValueError(message)


def number(value):
    return (isinstance(value, str) and re.fullmatch(r'(?:0|[1-9][0-9]{0,9})(?:\.(?:0|[1-9][0-9]{0,9})){2,3}', value)
            and all(int(x) <= 4294967295 for x in value.split('.')))


def system_version(value):
    return number(value) and value != '1.7.0' and not value.startswith('1.7.0.')


def source(url, *, payload=False):
    require(isinstance(url, str) and url.startswith('https://') and re.fullmatch('[!-~]+', url)
            and not any(c in url for c in '#\\{}[]'), 'expected an HTTPS URL')
    parsed = urlsplit(url)
    if payload:
        require(not any(parsed.hostname == site or (parsed.hostname or '').endswith('.' + site)
                        for site in ('pocketui.xyz', 'vercel.app')), 'system files must stay off the website')
    require(parsed.hostname and parsed.username is None and not parsed.netloc.endswith(':')
            and parsed.port != 0 and parsed.path.strip('/')
            and all(re.fullmatch('[a-z0-9](?:[a-z0-9-]*[a-z0-9])?', label)
                    for label in parsed.hostname.split('.')), 'invalid HTTPS URL')


def check_baseos(feed):
    require(type(feed.get('format')) is int and feed['format'] == 1, 'expected format 1')
    require(feed.get('target') == 'baseos-h700', 'expected target baseos-h700')
    require('os' not in feed, 'BaseOS forbids os')
    app = feed['app']
    require(isinstance(app['version'], str) and app['version'].strip(), 'invalid app version')
    source(app['url'])
    for url in app.get('mirrors', []) + app.get('preferred_sources', []):
        source(url)
    system = feed.get('system')
    if system is None or system == {} or system == {'targets': {}}:
        return
    require(system['kind'] == 'baseos-bosupd/1', 'invalid system kind')
    version = system['version']
    require(system_version(version) and version.count('.') == 3 and not version.endswith('.0'), 'invalid system version')
    base, revision = version.rsplit('.', 1)
    require(system['build'] == f'v{base}-pocket.{revision}', 'invalid system build')
    require(number(system['min_app']), 'invalid min_app')
    require(isinstance(system['from'], list) and system['from'] and all(map(system_version, system['from'])), 'invalid from')
    require(isinstance(system['notes'], str) and system['notes'].strip(), 'missing system notes')
    require(isinstance(system['targets'], dict), 'expected system targets')
    for model, entry in system['targets'].items():
        require(model in MODELS, 'unknown H700 target')
        source(entry['url'], payload=True)
        mirrors = entry.get('mirrors', [])
        require(isinstance(mirrors, list) and len(mirrors) <= 3, 'invalid mirrors')
        for mirror in mirrors:
            source(mirror, payload=True)
        require(type(entry['size']) is int and 0 < entry['size'] <= 544 << 20, 'invalid size')
        for field in ('sha256', 'image_sha256', 'native_generation'):
            require(isinstance(entry[field], str) and re.fullmatch('[0-9a-f]{64}', entry[field]), 'invalid ' + field)
        require(entry['native_generation'] != '0' * 64, 'missing native generation')


def baseos_list(path, channel, data):
    return (channel in BASEOS or path.parent.name in BASEOS or path.name == 'baseos-update.json'
            or data.get('target') == 'baseos-h700' or 'system' in data
            or '/pocket-ui-baseos-' in (data.get('app') or {}).get('url', ''))


def unique(items):
    result = dict(items)
    require(len(items) == len(result), 'duplicate JSON key')
    return result


def archive_file(url, prefixes):
    """Whether `url` is a plainly written file below one of `prefixes` (no `..`, no escapes, no query)."""
    if not isinstance(url, str):
        return False
    for prefix in prefixes:
        if url.startswith(prefix):
            parts = url[len(prefix):].split('/')
            return all(re.fullmatch('[A-Za-z0-9._+~-]+', part) and part not in ('.', '..') for part in parts)
    return False


def check_release(where, release, prefixes):
    require(isinstance(release, dict), f'{where}: expected a release entry')
    for field in FIELDS:
        urls = [release.get('url')] if field == 'url' else release.get(field, [])
        require(isinstance(urls, list), f'{where}: {field} must be a list')
        for url in urls:
            require(archive_file(url, prefixes), f'{where}: {field} names a source that is not allowed: {url!r}')


def check_parts(app, tarball, channel, prefixes):
    """The addresses inside the app archive: devices follow them, and a new list alone cannot change them."""
    digest = hashlib.sha256()
    with tarball.open('rb') as archive:
        for block in iter(lambda: archive.read(1 << 20), b''):
            digest.update(block)
    require(tarball.stat().st_size == app['size'] and digest.hexdigest() == app['sha256'],
            f'{channel} app: {tarball.name} is not the archive the list names')
    inventories = []
    with tarfile.open(tarball, 'r|*') as archive:
        for member in archive:
            if member.name.removeprefix('./') == 'asset-packages.json':
                require(member.isfile() and member.size <= 1 << 20, f'{channel} parts: invalid asset-packages.json')
                inventories.append(json.load(archive.extractfile(member), object_pairs_hook=unique))
    if not inventories and channel == 'stable':
        return 0
    require(len(inventories) == 1, f'{channel} parts: expected one asset-packages.json')
    assets = inventories[0]['assets']
    require(isinstance(assets, list) and assets, f'{channel} parts: empty asset-packages.json')
    for asset in assets:
        check_release(f"{channel} part {asset['path']}", asset['package'], prefixes)
    return len(assets)


def check(manifest, channel, repo, tarball=None, site_mirror=False):
    if channel in BASEOS:
        require(tarball is None and not site_mirror, 'BaseOS takes neither --app nor --site-mirror')
        check_baseos(manifest)
        return 0
    require(channel in ('stable', 'brick', 'darkos'), 'production channel must be stable, brick, darkos or baseos')
    prefixes = [f'https://github.com/{repo}/releases/download/']
    if site_mirror:
        prefixes.append(f'https://pocketui.xyz/updates/{channel}/')
    require(isinstance(manifest.get('app'), dict), f'{channel}: the list names no app')
    for kind in KINDS:
        if manifest.get(kind) is not None:
            check_release(f'{channel} {kind}', manifest[kind], prefixes)
    return check_parts(manifest['app'], tarball, channel, prefixes) if tarball else 0


def arguments(options):
    repo, tarball, site_mirror = REPO, None, False
    options = list(options)
    while options:
        option = options.pop(0)
        if option == '--site-mirror':
            site_mirror = True
        elif option == '--app':
            require(options, '--app needs the app archive')
            tarball = Path(options.pop(0))
        else:
            require(re.fullmatch('[A-Za-z0-9._-]+/[A-Za-z0-9._-]+', option), f'unknown argument: {option}')
            repo = option
    return repo, tarball, site_mirror


if __name__ == '__main__':
    try:
        mode, filename, *options = sys.argv[1:]
        path = Path(filename)
        with path.open() as source_file:
            data = json.load(source_file, object_pairs_hook=unique)
        if mode == '--detect':
            if baseos_list(path, options[0], data):
                check_baseos(data)
                print('baseos')
        else:
            parts = check(data, mode, *arguments(options))
            print('signed source policy: OK', mode, *([f'({parts} parts)'] if parts else []))
    except (ValueError, KeyError, TypeError, AttributeError, OSError, tarfile.TarError) as error:
        sys.exit(f'channel source policy: {error}')
