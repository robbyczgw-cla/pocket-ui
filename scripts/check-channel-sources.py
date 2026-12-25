#!/usr/bin/env python3
"""Check production source order without downloading or changing signed bytes."""
import json
import re
import sys
from pathlib import Path
from urllib.parse import urlsplit

MODELS = {'rg28xx', 'rg34xx', 'rg34xxsp', 'rg35xxh', 'rg35xxplus', 'rg35xxpro',
          'rg35xxsp', 'rg40xxh', 'rg40xxv', 'rgcubexx', 'rgsp'}
BASEOS = ('baseos', 'baseos-beta', 'beta-baseos')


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


def check(manifest, channel, repo):
    if channel in BASEOS:
        return check_baseos(manifest)
    app = manifest['app']
    version = app['version']
    github = f'https://github.com/{repo}/releases/download/v{version}/'
    website = f'https://pocketui.xyz/updates/{channel}/'
    if channel == 'stable':
        assert app['url'].startswith(website), 'legacy clients require the website in url'
        name = app['url'].rsplit('/', 1)[1]
        assert app.get('preferred_sources') == [github + name], 'new clients require a signed GitHub preference'
        assert github + name in app.get('mirrors', []), '0.3.0/0.3.1 retain the GitHub fallback'
        if 'hakux' in manifest:
            hakux = manifest['hakux']
            assert hakux['url'].startswith(github), 'hakuX companion archive must live on GitHub Releases'
    elif channel == 'brick':
        assert app['url'].startswith(github), 'Brick requires GitHub first'
        name = app['url'].rsplit('/', 1)[1]
        assert app.get('mirrors') == [website + name], 'Brick requires the identical website fallback'
    else:
        raise ValueError('production channel must be stable, brick or baseos')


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
            check(data, mode, options[0] if options else '')
            print('signed source policy: OK', mode)
    except (ValueError, KeyError, TypeError, AttributeError) as error:
        sys.exit(f'channel source policy: {error}')
