#!/usr/bin/env python3
"""Package completeness: every core in a package has the system files it needs to start a game, in that package.

  python3 -I scripts/package-complete.py brick   CARD_DIR | card zip | card-update zip | pocket-ui-brick-*.tar.gz [--psp-manifest FILE]
  python3 -I scripts/package-complete.py baseos  CARD_DIR | card zip | pocket-ui-baseos-*.tar.gz [--psp-manifest FILE]
  python3 -I scripts/package-complete.py android pocket-ui-android.apk [--lock android/cores.lock.json] [--psp-manifest FILE]
  python3 -I scripts/package-complete.py darkos  pocket-ui-darkos-*.zip
  python3 -I scripts/package-complete.py tree    ROOT --cores REL --system REL   (an unpacked image or a device's files)
  python3 -I scripts/package-complete.py rocknix PACKAGE   (install zip, card zip or its pocket-ui-seed.tar.gz, OTA
                                                            pocket-ui-*-aarch64.tar.gz, offline update zip, or a folder)
  python3 -I scripts/package-complete.py rocknix-hakux ARCHIVE   (companion pocket-ui-hakux-*-aarch64.tar.gz)

Runs without a device and without a build: it only reads a finished card folder, zip or APK. Exit 0 = complete,
1 = something is missing (each gap on its own line), 2 = wrong call.

Found 20.11.2026: the 0.6 Brick card had ppsspp_libretro.so but none of PPSSPP's system files, so every PSP game ended
after 1 s with "file may be damaged". Android carried them (assets/system/PPSSPP), the Brick did not; no check compared
the packages. Checks here, per package:
- every core (*_libretro.so) is in NEEDS: a new core must say what it needs, even "nothing" (the class, not just PSP);
- each needed file is in the place that core's system folder is filled from, and not empty:
    brick    app/bios-data/<file>  (app/start.sh seeds Roms/bios from it; a Wi-Fi update replaces only app/)
    android  assets/system/<file>  (the player copies it to files/bios)
    darkos   bin/cores ships our own cores only; dArkOS's own cores read dArkOS's bios folder, so their needs are
             printed as a device check (not a failure here)
    tree     <ROOT>/<system>/<file>
- brick: every core es_systems.cfg names is on the card; android: every core assets/cores.json lists is in lib/.
- android --lock (01.12.2026, armGBA device check: the release kit's core cache had no armGBA): every core the tree's
  android/cores.lock.json pins (Runs on offers each of them) is in the APK under lib/<the lock's abi>/ (every core is
  bundled since 0.5.x). assets/cores.json comes from the same cache, so it cannot see a core the cache lacks.
User-owned BIOS files (PS1, Neo Geo, ...) are not ours to ship and stay out: the app asks the player for them.

rocknix (25.11.2026, AUDIT-071): every ROCKNIX package carries pocket-ui's own emulators beside each copy of the programs
(ROCKNIX_BUNDLE): hakuX (Xbox), gpSP (H700 GBA), DSperate (DS), bsnes-hd (Mode 7 HD) and armGBA (GBA, Game Boy). hakuX
was missing from every package from 0.2.1 to 0.7.2 and Xbox went to a crashing xemu without a word; no test looked at
the real archives.
"""
import hashlib
import io
import json
import re
import stat
import sys
import tarfile
import zipfile
from pathlib import Path

PSP = ['PPSSPP/ppge_atlas.zim', 'PPSSPP/compat.ini', 'PPSSPP/flash0/font/ltn0.pgf', 'PPSSPP/lang/en_US.ini']
PSP_VFPU_1204 = 'PPSSPP/vfpu/vfpu_asin_lut65536.dat'
FORBIDDEN_ROMS_BIOS_PREFIXES = ('roms/bios/ppsspp/', 'roms/bios/scummvm/')
FORBIDDEN_ROMS_BIOS_EXACT = {'roms/bios/.pocket-ui-data'}
NEEDS = {
    'ppsspp': PSP,
    'scummvm': ['scummvm/extra/sky.cpt', 'scummvm/theme/scummmodern.zip'],
    'dolphin': ['dolphin-emu/Sys/codehandler.bin'],
}
# Cores that start a game with nothing of ours in the system folder: no system data, or a built-in/HLE BIOS
# (DSperate and melonDS DS FreeBIOS, armGBA's own GBA BIOS, mGBA and GBA DS built-in HLE GBA BIOS, Flycast, Nodosumi and
# Yabause/YabaSanshiro HLE, PCSX ReARMed HLE, SwanStation built-in OpenBIOS; a real BIOS is optional and the player's own). Listed one by one so that
# a new core lands here only by someone's decision.
for _core in ('gambatte mgba gba_ds gpsp nestopia fceumm snes9x bsnes pcsx_rearmed swanstation picodrive genesis_plus_gx clownmdemu gearsystem '
              'beetle_ngp mednafen_ngp race beetle_wswan mednafen_wswan beetle_pce_fast mednafen_pce_fast beetle_supergrafx '
              'mednafen_supergrafx beetle_vb mednafen_vb handy stella stella2014 prosystem fbneo mupen64plus_next flycast nodosumi pokemini '
              'fake08 tic80 melondsds dsperate dosbox_pure yabause yabasanshiro armgba azahar').split():
    NEEDS.setdefault(_core, [])


class Package:
    """The files of a folder, zip or APK as relative POSIX paths with their sizes."""

    def __init__(self, path):
        self.path = Path(path)
        self.duplicates = []
        self.symlinks = []
        self.hashes = {}
        if self.path.is_dir():
            self.files = {}
            for p in sorted(self.path.rglob('*')):
                rel = p.relative_to(self.path).as_posix()
                if p.is_symlink():
                    self.symlinks.append(rel)
                elif p.is_file():
                    self.files[rel] = p.stat().st_size
            self._read = lambda name: (self.path / name).read_bytes()
        elif self.path.name.endswith('.tar.gz'):
            self._from_update(self.path.read_bytes())
        else:
            z = zipfile.ZipFile(self.path)
            self.files = {}
            seen = set()
            for i in z.infolist():
                if i.is_dir():
                    continue
                if i.filename in seen:
                    self.duplicates.append(i.filename)
                seen.add(i.filename)
                if stat.S_ISLNK(i.external_attr >> 16):
                    self.symlinks.append(i.filename)
                else:
                    self.files[i.filename] = i.file_size
            self._read = z.read
            # A card-update zip: the Wi-Fi update inside (pocket-ui-<platform>-<version>.tar.gz) is the package.
            inner = [n for n in self.files if re.fullmatch(r'pocket-ui-[a-z]+-[^/]+\.tar\.gz', n)]
            if len(inner) == 1 and not any(n.endswith('_libretro.so') for n in self.files):
                self._from_update(z.read(inner[0]))

    def _from_update(self, data):
        """A Wi-Fi update (scripts/brick-update-pack.py or BaseOS OTA): the app tarball, with optional separate
        asset packages listed in asset-packages.json. Both count as the app/ folder they unpack into."""
        with tarfile.open(fileobj=io.BytesIO(data)) as t:
            self.files = {}
            self.duplicates = []
            self.symlinks = []
            self.hashes = {}
            texts = {}
            seen = set()
            for m in t.getmembers():
                rel = m.name.removeprefix('./')
                if not rel or m.isdir():
                    continue
                if rel in seen:
                    self.duplicates.append('app/' + rel)
                seen.add(rel)
                if m.issym() or m.islnk():
                    self.symlinks.append('app/' + rel)
                elif m.isfile():
                    self.files['app/' + rel] = m.size
                    if rel in ('asset-packages.json', 'es_systems.cfg', 'licences/cores/CORES.txt') or rel.startswith('bios-data/PPSSPP/'):
                        extracted = t.extractfile(m)
                        if extracted is not None:
                            texts['app/' + rel] = extracted.read()
        for asset in json.loads(texts.get('app/asset-packages.json', b'{}')).get('assets', []):
            full = 'app/' + asset['path']
            if full in self.files:
                self.duplicates.append(full)
            self.files[full] = asset['size']
            if isinstance(asset.get('sha256'), str):
                self.hashes[full] = asset['sha256']
        self._read = texts.__getitem__

    def read(self, name):
        return self._read(name)

    def cores(self, pattern):
        """{core id: (prefix before the match, file name)} for every file matching `pattern` (groups: prefix, id)."""
        found = {}
        for name in sorted(self.files):
            m = re.fullmatch(pattern, name)
            if m:
                found.setdefault(m.group(2), (m.group(1), name))
        return found


def need_files(cores, have, where, problems):
    """Appends a line to `problems` for each core not in NEEDS and each needed file `have(rel)` does not find."""
    for core in sorted(cores):
        if core not in NEEDS:
            problems.append(f'{core}: new core without an entry in NEEDS (scripts/package-complete.py): '
                            'decide which system files it needs, also when none')
            continue
        missing = [rel for rel in NEEDS[core] if not have(rel)]
        if missing:
            problems.append(f'{core}: {len(missing)} of {len(NEEDS[core])} system files missing in {where}: ' + ', '.join(missing))


def rocknix_xbox_files(pkg):
    return ['ROCKNIX hakuX bundle in package: ' + name for name in sorted(pkg.files)
            if 'hakux' in Path(name).parts or Path(name).name == 'hakux_libretro.so']


def bundled_source_tarballs(files, include_brick_network=False):
    bad = []
    for name in sorted(files):
        p = Path(name)
        if p.name == 'source.tar.gz' and 'cores' in p.parts:
            bad.append('bundled GPL source tarball in package (must be SOURCE-OFFER.txt only): ' + name)
        elif include_brick_network and 'sources' in p.parts and 'network' in p.parts and (
                p.name.endswith('.tar.gz') or p.name.endswith('.tar.xz') or p.name.endswith('.tar.bz2')):
            bad.append('bundled Brick network source archive in package (must be SOURCE-OFFER.txt only): ' + name)
    return bad


def load_psp_manifest(path):
    entries = {}
    for raw in Path(path).read_text(encoding='utf-8').splitlines():
        line = raw.strip()
        if not line or line.startswith('#'):
            continue
        rel, size_s, digest = line.split('\t')
        entries[rel] = (int(size_s), digest)
    return entries


def check_ppsspp_version_and_manifest(pkg, prefix, pin, psp_manifest, problems):
    """Version-aware vfpu check and optional full-manifest + symlink/duplicate/case-collision check under `prefix`PPSSPP/."""
    psp_root = prefix + 'PPSSPP/'
    present = {name[len(psp_root):]: size for name, size in pkg.files.items() if name.startswith(psp_root)}
    for dup in pkg.duplicates:
        if dup.startswith(psp_root):
            problems.append(f'ppsspp: duplicate archive entry {dup}')
    for sym in pkg.symlinks:
        if sym.startswith(psp_root):
            problems.append(f'ppsspp: symlink not allowed in system assets: {sym}')
    seen_lower = {}
    for rel in sorted(present):
        low = rel.casefold()
        if low in seen_lower and seen_lower[low] != rel:
            problems.append(f'ppsspp: case-colliding system files: {seen_lower[low]} and {rel}')
        seen_lower[low] = rel
    if pin and pin.startswith('fa50bb1'):
        if pkg.files.get(prefix + PSP_VFPU_1204, 0) <= 0:
            problems.append(f'ppsspp: 1.20.4 pin ({pin[:7]}) requires {PSP_VFPU_1204} in {prefix}')
    elif pin and pin.startswith('facf1f4'):
        vfpu = sorted(rel for rel in present if rel.lower().startswith('vfpu/'))
        if vfpu:
            problems.append(f'ppsspp: 2.0.2 pin ({pin[:7]}) must not ship legacy vfpu/ files: {", ".join(vfpu[:5])}')
    if psp_manifest is not None:
        manifest = load_psp_manifest(psp_manifest)
        missing = sorted(set(manifest) - set(present))
        extra = sorted(set(present) - set(manifest))
        if missing:
            problems.append(f'ppsspp: {len(missing)} manifest file(s) missing in {psp_root}: {", ".join(missing[:5])}')
        if extra:
            problems.append(f'ppsspp: {len(extra)} unexpected file(s) in {psp_root}: {", ".join(extra[:5])}')
        for rel, (want_size, want_sha) in sorted(manifest.items()):
            if rel not in present:
                continue
            if present[rel] != want_size:
                problems.append(f'ppsspp: {psp_root}{rel} size {present[rel]} differs from manifest {want_size}')
                continue
            try:
                got_sha = hashlib.sha256(pkg.read(psp_root + rel)).hexdigest()
            except KeyError:
                got_sha = pkg.hashes.get(psp_root + rel)
                if not got_sha:
                    problems.append(f'ppsspp: {psp_root}{rel} has no bytes or sha256 in archive to verify against manifest')
                    continue
            if got_sha != want_sha:
                problems.append(f'ppsspp: {psp_root}{rel} sha256 mismatch against manifest')


def forbidden_roms_bios(pkg):
    """Install/card archives must ship PPSSPP and ScummVM data under app/bios-data/, never pre-populated under Roms/bios/."""
    bad = []
    for name in sorted(pkg.files):
        low = name.lower()
        if low in FORBIDDEN_ROMS_BIOS_EXACT or low.startswith(FORBIDDEN_ROMS_BIOS_PREFIXES):
            bad.append('archive pre-populates Roms/bios (must live in app/bios-data/ only): ' + name)
    return bad


def brick_ppsspp_pin(pkg, app):
    cores_txt = app + 'licences/cores/CORES.txt'
    if cores_txt not in pkg.files:
        return None
    try:
        text = pkg.read(cores_txt).decode('utf-8', 'replace')
    except KeyError:
        return None
    for line in text.splitlines():
        parts = line.split()
        if len(parts) >= 2 and parts[0] == 'ppsspp':
            return parts[1]
    return None


def check_brick(pkg, psp_manifest=None):
    # Public release cards (BRICK_SOURCES_APART=1) ship network sources in the separate sources zip, never in app/sources/network/.
    sources_apart = any(n.endswith('sources/network/SOURCE-OFFER.txt') for n in pkg.files) or not any(
        'pocket-ui/sources/cores/' in n for n in pkg.files)
    problems = rocknix_xbox_files(pkg) + bundled_source_tarballs(pkg.files, include_brick_network=sources_apart) + forbidden_roms_bios(pkg)
    cores = pkg.cores(r'(.*?app/)cores/([^/]+)_libretro\.so')
    if not cores:
        return ['no app/cores/*_libretro.so: not a Brick card or update'], []
    prefixes = {p for p, _ in cores.values()}
    if len(prefixes) != 1:
        return ['cores in more than one app/ folder: ' + ', '.join(sorted(prefixes))], []
    app = prefixes.pop()
    data = app + 'bios-data/'
    need_files(cores, lambda rel: pkg.files.get(data + rel, 0) > 0, data, problems)
    if 'ppsspp' in cores:
        check_ppsspp_version_and_manifest(pkg, data, brick_ppsspp_pin(pkg, app), psp_manifest, problems)
    cfg = app + 'es_systems.cfg'
    if cfg in pkg.files:
        named = set(re.findall(r'<core[^>]*>\s*([A-Za-z0-9_]+)\s*</core>', pkg.read(cfg).decode('utf-8', 'replace')))
        for core in sorted(named - set(cores)):
            problems.append(f'{core}: es_systems.cfg offers it, but {app}cores/ has no {core}_libretro.so')
    return problems, sorted(cores)


def check_baseos(pkg, psp_manifest=None):
    problems = rocknix_xbox_files(pkg) + bundled_source_tarballs(pkg.files) + forbidden_roms_bios(pkg)
    cores = pkg.cores(r'(.*?app/)cores/([^/]+)_libretro\.so')
    if not cores:
        return ['no app/cores/*_libretro.so: not a BaseOS card or update'], []
    prefixes = {p for p, _ in cores.values()}
    if len(prefixes) != 1:
        return ['cores in more than one app/ folder: ' + ', '.join(sorted(prefixes))], []
    app = prefixes.pop()
    data = app + 'bios-data/'
    need_files(cores, lambda rel: pkg.files.get(data + rel, 0) > 0, data, problems)
    if 'ppsspp' in cores:
        check_ppsspp_version_and_manifest(pkg, data, brick_ppsspp_pin(pkg, app), psp_manifest, problems)
    return problems, sorted(cores)


def check_android(pkg, lock=None, psp_manifest=None):
    problems = []
    cores = pkg.cores(r'(lib/[^/]+/)lib([^/]+)_libretro\.so')
    if not cores:
        return ['no lib/*/lib*_libretro.so: not a pocket-ui APK'], []
    need_files(cores, lambda rel: pkg.files.get('assets/system/' + rel, 0) > 0, 'assets/system/', problems)
    psp_pin = None
    if 'assets/cores.json' in pkg.files:
        cores_doc = json.loads(pkg.read('assets/cores.json')).get('cores', [])
        listed = {c['id'] for c in cores_doc}
        for core in sorted(listed - set(cores)):
            problems.append(f'{core}: assets/cores.json lists it, but the APK has no lib{core}_libretro.so')
        for c in cores_doc:
            if c.get('id') == 'ppsspp':
                psp_pin = c.get('revision')
    if lock is not None:
        # Every core is bundled since 0.5.x (scripts/android/package-cores.py DOWNLOADS is empty): a pinned core must be
        # in lib/<the lock's abi>/, the only folder the app loads from.
        pinned = json.loads(Path(lock).read_text())
        abi = pinned.get('abi', 'arm64-v8a')
        bundled = {core for core in cores if pkg.files.get(f'lib/{abi}/lib{core}_libretro.so', 0) > 0}
        expected_bundled = {c['id'] for c in pinned['cores'] if c.get('delivery') != 'download'}
        for core in sorted(expected_bundled - bundled):
            problems.append(f'{core}: {lock} pins it (Runs on offers it), but the APK has no lib/{abi}/lib{core}_libretro.so '
                            f'(core cache without it?)')
        if psp_pin is None:
            for c in pinned['cores']:
                if c.get('id') == 'ppsspp':
                    psp_pin = c.get('revision')
    if 'ppsspp' in cores:
        check_ppsspp_version_and_manifest(pkg, 'assets/system/', psp_pin, psp_manifest, problems)
    return problems, sorted(cores)


# dArkOS's own cores that pocket-core starts (deploy/darkos/systems.py CORES): they read <dArkOS roms>/bios.
DARKOS_HOST = ('ppsspp', 'flycast', 'mupen64plus_next')


def check_darkos(pkg):
    problems = rocknix_xbox_files(pkg) + bundled_source_tarballs(pkg.files)
    cores = pkg.cores(r'(.*?bin/)cores/([^/]+)_libretro\.so')
    if not cores:
        return ['no bin/cores/*_libretro.so: not a dArkOS port'], []
    need_files(cores, lambda rel: False, 'the port (it has no bios folder)', problems)
    for core in DARKOS_HOST:
        if NEEDS[core]:
            print(f"device check (dArkOS's own {core}): roms/bios/" + ', roms/bios/'.join(NEEDS[core]))
    return problems, sorted(cores)


def check_tree(pkg, cores_rel, system_rel):
    problems = []
    pattern = re.escape(cores_rel.strip('/') + '/').replace('\\*', '[^/]+')
    cores = pkg.cores(r'(' + pattern + r')(?:lib)?([^/]+?)_libretro\.so')
    if not cores:
        return [f'no {cores_rel}/*_libretro.so in {pkg.path}'], []
    system = system_rel.strip('/') + '/'
    need_files(cores, lambda rel: pkg.files.get(system + rel, 0) > 0, system, problems)
    return problems, sorted(cores)


# What every ROCKNIX package carries beside the programs (pocket-ui, pocket-core): path, and what it is.
# Corresponding GPL source archives live on GitHub Releases; every device package carries SOURCE-OFFER.txt instead.
ROCKNIX_BUNDLE = [
    ('cores/gpsp_libretro.so', 'gpSP (H700 GBA)'), ('cores/gpsp/SOURCE-OFFER.txt', 'gpSP (H700 GBA)'),
    ('cores/dsperate_libretro.so', 'DSperate (DS)'), ('cores/dsperate/SOURCE-OFFER.txt', 'DSperate (DS)'),
    ('cores/bsnes_hd_beta_libretro.so', 'bsnes-hd (Mode 7 HD)'), ('cores/bsnes-hd/SOURCE-OFFER.txt', 'bsnes-hd (Mode 7 HD)'),
    ('cores/bsnes-hd/LICENSE', 'bsnes-hd (Mode 7 HD)'),
    ('cores/armgba_libretro.so', 'armGBA (GBA, Game Boy)'), ('cores/armgba/SOURCE-OFFER.txt', 'armGBA (GBA, Game Boy)'),
    ('cores/armgba/LICENSE', 'armGBA (GBA, Game Boy)'),
]
# hakuX (Xbox) sits in install zip (hakux/ next to files/), card seed (releases/<v>/hakux/), and as its own companion
# archive pocket-ui-hakux-*-aarch64.tar.gz on GitHub Releases and inside the offline update zip; never inside the base OTA tar.
HAKUX_BUNDLE = [
    ('hakux/hakux_libretro.so', 'hakuX (Xbox)'), ('hakux/hakux_libretro.info', 'hakuX (Xbox)'),
]
HAKUX_COMPANION_REQUIRED = [
    ('hakux/hakux_libretro.so', 'hakuX (Xbox)'), ('hakux/hakux_libretro.info', 'hakuX (Xbox)'),
    ('hakux/SOURCE.txt', 'hakuX (Xbox)'), ('hakux/licenses/COPYING', 'hakuX (Xbox)'),
    ('hakux/SHA256SUMS', 'hakuX (Xbox)'),
]


def rocknix_files(path):
    """{name: size} of a folder, zip or .tar.gz, with the tarballs inside a zip (card seed, offline update) opened too."""
    path = Path(path)
    if path.is_dir():
        return {p.relative_to(path).as_posix(): p.stat().st_size for p in path.rglob('*') if p.is_file()}

    def from_tar(data, prefix):
        with tarfile.open(fileobj=io.BytesIO(data)) as t:
            return {prefix + m.name.removeprefix('./'): m.size for m in t.getmembers() if m.isfile()}

    if path.name.endswith(('.tar.gz', '.tgz')):
        return from_tar(path.read_bytes(), '')
    files = {}
    with zipfile.ZipFile(path) as z:
        for i in z.infolist():
            if i.is_dir():
                continue
            # Only a tarball at the top (the card's seed, the offline update's app and companion hakux).
            if '/' not in i.filename and i.filename.endswith(('.tar.gz', '.tgz')):
                files.update(from_tar(z.read(i), i.filename + '!/'))
            else:
                files[i.filename] = i.file_size
    return files


def check_rocknix_hakux(path):
    files = rocknix_files(path)
    problems = [f'{what}: {rel}' for rel, what in HAKUX_COMPANION_REQUIRED if files.get(rel, 0) <= 0]
    return problems


def check_rocknix(path):
    p = Path(path)
    files = rocknix_files(p)
    homes = sorted({n[:-len('pocket-ui')] for n in files if n.endswith('pocket-ui') and n[:-len('pocket-ui')] + 'pocket-core' in files
                    and (n == 'pocket-ui' or n.endswith('/pocket-ui'))})
    if not homes:
        return ['no pocket-ui and pocket-core side by side: not a ROCKNIX package'], []
    problems = bundled_source_tarballs(files)
    is_base_ota = p.is_file() and p.name.endswith(('.tar.gz', '.tgz')) and not p.name.startswith('pocket-ui-seed')
    is_offline_update = p.is_file() and p.name.endswith('.zip') and any(
        h.endswith('-aarch64.tar.gz!/') and not h.startswith('pocket-ui-hakux-') for h in homes)
    hakux_tars = sorted({n.split('!/', 1)[0] + '!/' for n in files if n.startswith('pocket-ui-hakux-') and '!/' in n})
    for home in homes:
        parent = home[:home.rstrip('/').rfind('/') + 1] if '/' in home.rstrip('/') else ''
        for rel, what in ROCKNIX_BUNDLE:
            if files.get(home + rel, 0) <= 0:
                problems.append(f'{what}: {home + rel} (beside {home or "./"}pocket-ui)')
        if is_base_ota or (is_offline_update and home.endswith('-aarch64.tar.gz!/')):
            leaked = [n for n in sorted(files) if n.startswith(home + 'hakux/') or n == home + 'hakux_libretro.so']
            for n in leaked:
                problems.append(f'hakuX (Xbox): base ROCKNIX OTA must not carry {n} (ships as companion archive)')
        else:
            for rel, what in HAKUX_BUNDLE:
                where = [home + rel, parent + rel]
                if not any(files.get(w, 0) > 0 for w in where):
                    problems.append(f'{what}: {home + rel} (beside {home or "./"}pocket-ui)')
    if is_offline_update:
        if len(hakux_tars) != 1:
            problems.append(f'hakuX (Xbox): expected exactly one companion pocket-ui-hakux-*-aarch64.tar.gz in offline update, found {len(hakux_tars)}')
        else:
            ht = hakux_tars[0]
            for rel, what in HAKUX_BUNDLE:
                if files.get(ht + rel, 0) <= 0:
                    problems.append(f'{what}: companion {ht}{rel} missing from offline update')
    return problems, homes


def main(argv):
    args = argv[1:]
    if len(args) < 2 or args[0] not in ('brick', 'baseos', 'android', 'darkos', 'tree', 'rocknix', 'rocknix-hakux'):
        print(__doc__.strip(), file=sys.stderr)
        return 2
    kind, path = args[0], args[1]
    if not Path(path).exists():
        print(f'package-complete: {path} does not exist', file=sys.stderr)
        return 2
    if kind == 'rocknix-hakux':
        problems = check_rocknix_hakux(path)
        for line in problems:
            print('MISSING ' + line)
        print(f'rocknix-hakux {Path(path).name}: ' + ('complete hakuX companion archive' if not problems else f'{len(problems)} gaps'))
        return 1 if problems else 0
    if kind == 'rocknix':
        problems, homes = check_rocknix(path)
        for line in problems:
            print('MISSING ' + line)
        print(f'rocknix {Path(path).name}: ' + ('hakuX, gpSP, DSperate, bsnes-hd and armGBA beside the programs' if not problems
                                                 else f'{len(problems)} gaps') + f' ({len(homes)} program folder(s))')
        return 1 if problems else 0
    pkg = Package(path)
    if kind == 'tree':
        opts = dict(zip(args[2::2], args[3::2]))
        if '--cores' not in opts or '--system' not in opts:
            print('package-complete: tree needs --cores REL and --system REL', file=sys.stderr)
            return 2
        problems, cores = check_tree(pkg, opts['--cores'], opts['--system'])
    elif kind == 'android':
        opts = dict(zip(args[2::2], args[3::2]))
        if set(opts) - {'--lock', '--psp-manifest'} or len(args) % 2:
            print('package-complete: android takes only --lock PATH and --psp-manifest FILE', file=sys.stderr)
            return 2
        for opt_name in ('--lock', '--psp-manifest'):
            if opt_name in opts and not Path(opts[opt_name]).is_file():
                print(f"package-complete: {opts[opt_name]} does not exist", file=sys.stderr)
                return 2
        problems, cores = check_android(pkg, opts.get('--lock'), opts.get('--psp-manifest'))
    elif kind in ('brick', 'baseos'):
        opts = dict(zip(args[2::2], args[3::2]))
        if set(opts) - {'--psp-manifest'} or len(args) % 2:
            print(f'package-complete: {kind} takes only --psp-manifest FILE', file=sys.stderr)
            return 2
        if '--psp-manifest' in opts and not Path(opts['--psp-manifest']).is_file():
            print(f"package-complete: {opts['--psp-manifest']} does not exist", file=sys.stderr)
            return 2
        checker = check_brick if kind == 'brick' else check_baseos
        problems, cores = checker(pkg, opts.get('--psp-manifest'))
    else:
        problems, cores = check_darkos(pkg)
    for line in problems:
        print('MISSING ' + line)
    print(f'{kind} {Path(path).name}: {len(cores)} cores, ' + ('complete' if not problems else f'{len(problems)} gaps'))
    return 1 if problems else 0


if __name__ == '__main__':
    sys.exit(main(sys.argv))
