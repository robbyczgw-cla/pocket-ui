#!/bin/sh
# Builds the signed update channel for pocketui.xyz from a folder of release artefacts (docs/UPDATE-CHANNEL.md):
#   scripts/release-channel.sh --check OUT/updates/<channel>/update.json [--site-copy]   (after the GitHub upload, see below)
#   scripts/release-channel.sh --repo OWNER/NAME [--version V] [--in DIR] [--out DIR] [--channel NAME]
#                              [--key FILE] [--notes TEXT | --notes-file FILE] [--previous FILE | --initial]
#                              [--os-tar FILE --os-version V] [--base-url URL] [--direct-app] [--allow-foreign-key]
#     --repo        the public GitHub repository whose release v<version> will hold the files
#     --version     plain X.Y.Z; brick also accepts X.Y.Z.W; beta/test channels also accept X.Y.Z-beta.N, X.Y.Z-rc.N, X.Y.Z.W (default: from --in)
#     --ds-core     pinned portable DSperate build folder (binary, licences, full source and recipe)
#     --hakux       pinned hakuX build folder (Xbox core, licences and source information)
#     --gba-core    pinned ARM64 gpSP build folder (licence and corresponding source included)
#     --bsnes-hd    pinned ARM64 bsnes-hd build folder (scripts/build-bsnes-hd.sh; licences and corresponding source included)
#     --armgba      pinned ARM64 armGBA build folder (scripts/build-armgba.sh; licences and corresponding source included)
#     --in          the artefacts (default release-out/): bin/pocket-ui and bin/pocket-core (or a ready
#                   pocket-ui-<v>-aarch64.tar.gz), optional pocket-ui-<v>-rocknix-install.zip,
#                   pocket-ui-<v>-rp-mini-v2.img.xz, NOTES.txt and store/ (a signed catalog folder)
#     --out         the folder to deploy (default site-updates/, gitignored); emptied first
#     --channel     channel folder under /updates/ (default stable)
#     --system      BaseOS only, last option. Pass --clear or NOTES --target FILE URL [MIRROR ...] [--target ...].
#                   Without it, keep the previous list of models. Use a ready pocket-ui-baseos-V.tar.gz in --in.
#     --key         the private signing key (default $POCKETUI_SIGNING_KEY, else ~/.config/pocket-ui/store-signing.key)
#     --previous    the update.json that is live now: entries this release doesn't replace (the system update) are
#                   carried over. Its signature is checked first. Required for existing BaseOS channels.
#     --initial     create the first list for a new BaseOS channel. Use only when no live list exists.
#     --os-tar      a system update tar of our own image build, with --os-version (its version, YYYYMMDD)
#     --base-url    where the files will be (default https://github.com/OWNER/NAME/releases/download/v<version>)
#     --github-primary  the default: every file only at --base-url (GitHub), only the signed list on the website
#     --direct-app  emergency only, while GitHub Releases can't be reached: identical app and hakuX bytes on
#                   pocketui.xyz too (80 MB guard per file; nothing deployed). Stable: website in `url`, GitHub
#                   preferred by new clients and kept as mirror. Brick: GitHub in `url`, website as mirror.
#                   hakuX: GitHub in `url`, website as mirror.
#     --allow-foreign-key  sign with a key pocket-ui does not have built in (tests); devices would refuse the result
#
# --check downloads every file the list names, the way a device does (https only, redirects followed), and compares
# size and sha256: run it after the upload to GitHub and before the list goes to Vercel. A file that is not there is
# MISSING. --site-copy (only for a --direct-app list): a pocketui.xyz file that is not live yet is compared in the folder
# next to the list, which goes live with it; a file on GitHub never is.
#
# Publishes nothing: it writes OUT and prints the upload and deploy commands. Needs store-tool (STORE_TOOL=<path>, or
# it is built with cargo), tar, gzip, od.
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
REPO=
VERSION=
IN=$ROOT/release-out
OUT=$ROOT/site-updates
CHANNEL=stable
SYSTEM=0
BASEOS=0
KEY=${POCKETUI_SIGNING_KEY:-$HOME/.config/pocket-ui/store-signing.key}
NOTES=
DS_CORE_DIR=
GBA_CORE_DIR=
BSNES_HD_DIR=
ARMGBA_DIR=
HAKUX_DIR=
NOTES_FILE=
PREVIOUS=
INITIAL=0
OS_TAR=
OS_VERSION=
BASE_URL=
DIRECT_APP=
FOREIGN=0
CHECK=
SITE_COPY=0
# The website (tests put a file:// folder here).
SITE=${POCKETUI_SITE_URL:-https://pocketui.xyz}
while [ $# -gt 0 ]; do
  case $1 in
    --direct-app) DIRECT_APP=1 ;;
    --github-primary) DIRECT_APP=0 ;;
    --check) CHECK=$2; shift ;;
    --site-copy) SITE_COPY=1 ;;
    --repo) REPO=$2; shift ;;
    --version) VERSION=$2; shift ;;
    --ds-core) DS_CORE_DIR=$2; shift ;;
    --hakux) HAKUX_DIR=$2; shift ;;
    --gba-core) GBA_CORE_DIR=$2; shift ;;
    --bsnes-hd) BSNES_HD_DIR=$2; shift ;;
    --armgba) ARMGBA_DIR=$2; shift ;;
    --in) IN=$2; shift ;;
    --out) OUT=$2; shift ;;
    --channel) CHANNEL=$2; shift ;;
    --key) KEY=$2; shift ;;
    --notes) NOTES=$2; shift ;;
    --notes-file) NOTES_FILE=$2; shift ;;
    --previous) PREVIOUS=$2; shift ;;
    --initial) INITIAL=1 ;;
    --system) SYSTEM=1; shift; break ;;
    --os-tar) OS_TAR=$2; shift ;;
    --os-version) OS_VERSION=$2; shift ;;
    --base-url) BASE_URL=$2; shift ;;
    --allow-foreign-key) FOREIGN=1 ;;
    -h | --help) sed -n '2,/^set -eu$/s/^#//p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done
die() { echo "release-channel: $*" >&2; exit 1; }

tool() {
  if [ -n "${STORE_TOOL:-}" ]; then
    TOOL=$STORE_TOOL
  else
    (cd "$ROOT" && cargo build --release -q --bin store-tool)
    TOOL=$ROOT/target/release/store-tool
  fi
  [ -x "$TOOL" ] || die "no store-tool at $TOOL"
}

verify_list() {
  if [ "$FOREIGN" = 1 ]; then "$TOOL" verify "$1" "$KEY"; else "$TOOL" verify "$1"; fi
}

case $CHANNEL in baseos|baseos-beta|beta-baseos) BASEOS=1 ;; esac
if [ "$INITIAL" = 1 ]; then
  [ "$BASEOS" = 1 ] && [ -z "$CHECK" ] || die "--initial is only for a new BaseOS channel"
  [ -z "$PREVIOUS" ] || die "choose either --previous or --initial"
elif [ "$BASEOS" = 1 ] && [ -z "$CHECK" ] && [ -z "$PREVIOUS" ]; then
  die "BaseOS needs --previous update.json to keep the live system offer. Use --initial only for the first list."
fi
if [ "$SYSTEM" = 1 ]; then
  [ "$BASEOS" = 1 ] && [ -z "$CHECK" ] && [ "$#" -gt 0 ] || die "--system needs a BaseOS build and target arguments"
fi
[ "$SITE_COPY" = 0 ] || [ -n "$CHECK" ] || die "--site-copy only goes with --check"
if [ -n "$CHECK" ]; then
  [ -f "$CHECK" ] || die "no list at $CHECK"
  tool
  T=$(mktemp -d)
  trap 'rm -rf "$T"' EXIT
  kind=$(python3 -I "$ROOT/scripts/check-channel-sources.py" --detect "$CHECK" "$CHANNEL") || die "invalid channel"
  if [ "$kind" = baseos ]; then verify_list "$CHECK" || die "invalid BaseOS signature"; fi
  # One line per file: kind, version, size, sha256, url (store-tool list).
  "$TOOL" list "$CHECK" >"$T/list" || die "$CHECK can't be read"
  CHECK_JOBS=${CHANNEL_CHECK_JOBS:-10}
  case $CHECK_JOBS in
    ''|*[!0-9]*) die "bad CHANNEL_CHECK_JOBS: '$CHECK_JOBS' (use 1..32)" ;;
  esac
  [ "$CHECK_JOBS" -ge 1 ] && [ "$CHECK_JOBS" -le 32 ] || die "bad CHANNEL_CHECK_JOBS: '$CHECK_JOBS' (use 1..32)"
  python3 -I - "$TOOL" "$CHECK" "$SITE" "$ROOT" "$T" "$CHECK_JOBS" "$SITE_COPY" <<'PY' || die "the list names files that are not there as signed: do not deploy it"
import concurrent.futures
import os
import shutil
import subprocess
import sys

tool, check_path, site, root, tmpdir, jobs_s, site_copy_s = sys.argv[1:8]
jobs = int(jobs_s)
site_copy = site_copy_s == "1"
check_dir = os.path.dirname(os.path.abspath(check_path))
channel_name = os.path.basename(check_dir)
prefix = f"{site}/updates/{channel_name}/"


def parse_rows(text):
    rows = []
    for raw in text.splitlines():
        if not raw.strip():
            continue
        parts = raw.split("\t")
        if len(parts) < 5:
            sys.stderr.write(f"release-channel: malformed list line: {raw}\n")
            sys.exit(1)
        rows.append((parts[0], parts[1], parts[2], parts[3], parts[4]))
    return rows


def check_one(idx, row, keep_app):
    kind, version, size, sha, url = row
    dest = os.path.join(tmpdir, f"f-{idx}")
    where = ""
    keep = False
    try:
        dl = subprocess.run(
            [
                "curl", "-fsSL",
                "--proto", "=https,file",
                "--proto-redir", "=https",
                "--connect-timeout", "20",
                "--speed-limit", "1",
                "--speed-time", "30",
                "--max-time", "300",
                "-o", dest,
                url,
            ],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            text=True,
        )
        if dl.returncode != 0:
            # With --site-copy the website's own copy is deployed together with the list: before that, the one in the
            # list's folder counts (also below it: the Brick's packages are in updates/brick/assets/).
            in_channel = url[len(prefix):] if site_copy and url.startswith(prefix) else ""
            local_copy = os.path.join(check_dir, in_channel)
            if not in_channel or ".." in in_channel or not os.path.isfile(local_copy):
                return (idx, False, f"  MISSING  {kind} {version}  {url}", None)
            shutil.copyfile(local_copy, dest)
            where = " (not live yet: the copy next to the list, deployed with it)"
        h = subprocess.run([tool, "hash", dest], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        got = h.stdout.strip()
        if h.returncode == 0 and got == f"{sha}  {size} bytes":
            line = f"  ok       {kind} {version}  {url}{where}"
            if keep_app and kind == "app":
                keep = True
                return (idx, True, line, dest)
            return (idx, True, line, None)
        return (idx, False, f"  CHANGED  {kind} {version}  {url} ({got})", None)
    finally:
        if not keep:
            try:
                os.unlink(dest)
            except OSError:
                pass


def run_batch(rows, offset, keep_app):
    if not rows:
        return []
    workers = min(jobs, len(rows))
    if workers <= 1:
        return [check_one(offset + i, row, keep_app) for i, row in enumerate(rows)]
    results = [None] * len(rows)
    with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
        futs = {pool.submit(check_one, offset + i, row, keep_app): i for i, row in enumerate(rows)}
        for fut in concurrent.futures.as_completed(futs):
            i = futs[fut]
            results[i] = fut.result()
    return results


with open(os.path.join(tmpdir, "list"), encoding="utf-8") as fh:
    phase1 = parse_rows(fh.read())

bad = False
app_file = None
phase1_res = run_batch(phase1, 0, keep_app=True)
try:
    for _, ok, line, kept in phase1_res:
        print(line, flush=True)
        if not ok:
            bad = True
        elif kept is not None:
            if app_file is None:
                app_file = kept
            else:
                try:
                    os.unlink(kept)
                except OSError:
                    pass
    phase2 = []
    if app_file is not None:
        listed = subprocess.run(
            ["python3", os.path.join(root, "scripts/list-update-assets.py"), app_file],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        if listed.returncode != 0:
            if listed.stderr:
                sys.stderr.write(listed.stderr)
            sys.stderr.write("release-channel: the app's asset list cannot be checked\n")
            sys.exit(2)
        phase2 = parse_rows(listed.stdout)
finally:
    if app_file is not None:
        try:
            os.unlink(app_file)
        except OSError:
            pass

for _, ok, line, _ in run_batch(phase2, len(phase1), keep_app=False):
    print(line, flush=True)
    if not ok:
        bad = True

sys.exit(1 if bad else 0)
PY
  echo "release-channel: every file of $CHECK is there and matches"
  exit 0
fi

case $REPO in */*) ;; *) echo "--repo OWNER/NAME is needed (the public GitHub repository)" >&2; exit 2 ;; esac
case $REPO in *[!A-Za-z0-9._/-]* | */*/*) echo "bad repository: '$REPO'" >&2; exit 2 ;; esac
case $CHANNEL in '' | *[!a-z0-9-]*) echo "bad channel: '$CHANNEL'" >&2; exit 2 ;; esac
[ -d "$IN" ] || die "no artefact folder $IN"
IN=$(cd "$IN" && pwd)
if [ "$BASEOS" = 1 ]; then
  [ -z "$OS_TAR$OS_VERSION$HAKUX_DIR$DS_CORE_DIR$GBA_CORE_DIR$BSNES_HD_DIR$ARMGBA_DIR" ] || die "BaseOS takes a ready app archive and never an os tar"
  [ "$DIRECT_APP" != 1 ] || die "BaseOS uses a separate app download"
  DIRECT_APP=0
  if [ -z "$VERSION" ]; then
    for f in "$IN"/pocket-ui-baseos-*.tar.gz; do
      [ -f "$f" ] || continue
      VERSION=${f##*/pocket-ui-baseos-}
      VERSION=${VERSION%.tar.gz}
      break
    done
  fi
fi
if [ -z "$VERSION" ]; then
  # The install package and the image are named after the version; the first one found decides.
  for f in "$IN"/pocket-ui-*-rocknix-install.zip "$IN"/pocket-ui-*-rp-mini-v2.img.xz "$IN"/pocket-ui-*-aarch64.tar.gz; do
    [ -f "$f" ] || continue
    VERSION=$(basename "$f" | sed -e 's/^pocket-ui-//' -e 's/-rocknix-install\.zip$//' -e 's/-rp-mini-v2\.img\.xz$//' -e 's/-aarch64\.tar\.gz$//')
    break
  done
fi
# Stable and Brick channels stay strict for legacy clients (0.1.x through 0.11.0 compare numeric groups only,
# where 0.3.0-rc1 would count as newer than 0.3.0 and 0.3 as older than 0.3.0): stable requires plain X.Y.Z,
# brick also accepts 4-part X.Y.Z.W hotfixes. Beta and test channels (beta, *-beta, beta-*, *-test, test-*)
# also accept SemVer pre-releases X.Y.Z-beta.N / X.Y.Z-rc.N and 4-part numeric test versions X.Y.Z.W.
IS_PRERELEASE_CHANNEL=0
case $CHANNEL in
  beta|*-beta|beta-*|*-test|test-*) IS_PRERELEASE_CHANNEL=1 ;;
esac
VERSION_BAD=
case $VERSION in
  ''|*[!0-9.a-z-]*|.*|*.|*..*|-*|*-) VERSION_BAD=1 ;;
  *-beta.*|*-rc.*)
    if [ "$IS_PRERELEASE_CHANNEL" != 1 ]; then
      VERSION_BAD=1
    else
      V_CORE=${VERSION%%-*}
      V_PRE=${VERSION#*-}
      V_NUM=${V_PRE#*.}
      case $V_CORE in
        ''|*[!0-9.]*|.*|*.|*..*|*.*.*.*) VERSION_BAD=1 ;;
        *.*.*) ;;
        *) VERSION_BAD=1 ;;
      esac
      case $V_PRE in
        beta.*|rc.*) ;;
        *) VERSION_BAD=1 ;;
      esac
      case $V_NUM in
        ''|0*|*[!0-9]*) VERSION_BAD=1 ;;
      esac
    fi
    ;;
  *-*) VERSION_BAD=1 ;;
  *.*.*.*.*) VERSION_BAD=1 ;;
  *.*.*.*)
    case $VERSION in *[!0-9.]*) VERSION_BAD=1 ;; esac
    if [ "$CHANNEL" != brick ] && [ "$IS_PRERELEASE_CHANNEL" != 1 ]; then
      VERSION_BAD=1
    fi
    ;;
  *.*.*)
    case $VERSION in *[!0-9.]*) VERSION_BAD=1 ;; esac
    ;;
  *) VERSION_BAD=1 ;;
esac
[ -z "$VERSION_BAD" ] || { echo "bad or no version: '$VERSION' (give --version, plain X.Y.Z; brick also accepts X.Y.Z.W; beta/test channels also accept X.Y.Z-beta.N, X.Y.Z-rc.N, X.Y.Z.W)" >&2; exit 2; }
[ -z "$OS_TAR" ] || case $OS_VERSION in '' | *[!0-9]*) echo "--os-tar needs --os-version YYYYMMDD" >&2; exit 2 ;; esac
[ -f "$KEY" ] || die "no signing key at $KEY (docs/UPDATE-CHANNEL.md, 'The signing key')"
# Every file on GitHub only; the website carries the signed list. --direct-app is the way out while GitHub can't be reached.
[ -n "$DIRECT_APP" ] || DIRECT_APP=0
[ -n "$BASE_URL" ] || BASE_URL=https://github.com/$REPO/releases/download/v$VERSION
BASE_URL=${BASE_URL%/}
case $BASE_URL in https://* | file://*) ;; *) die "the files must be on https (pocket-ui refuses anything else): $BASE_URL" ;; esac
case $OUT in / | "$ROOT" | "$IN" | /dev | /dev/*) die "refusing to empty $OUT" ;; esac

tool

# GitHub refuses release files of 2 GiB or more.
GH_LIMIT=2147483648
size_of() { wc -c <"$1" | tr -d ' '; }
check_size() {
  [ "$(size_of "$1")" -lt "$GH_LIMIT" ] || die "$(basename "$1") is $(size_of "$1") bytes; GitHub Releases takes files under 2 GiB"
}

# pocket-ui and pocket-core must be 64-bit little-endian ELF for aarch64 (e_machine 183) and carry the version.
check_binary() {
  head=$(od -An -tx1 -N20 "$1" | tr -d ' \n')
  case $head in 7f454c460201*) ;; *) die "$1 is not a 64-bit little-endian ELF program" ;; esac
  [ "$(printf %s "$head" | cut -c37-40)" = b700 ] || die "$1 is not an aarch64 program"
  # The device checks `--version` itself before switching; this catches a build of another version here already.
  grep -aq "$VERSION" "$1" || die "$1 does not carry version $VERSION"
}

# The key first, before hashing gigabytes: a signature made with it must verify against src/store.rs's PUBLIC_KEY.
# The scratch folders ($P, $S, $X, $H below) go on every way out, also when a check ends the script with `die`.
P=$(mktemp -d)
trap 'rm -rf "${P:-}" "${S:-}" "${X:-}" "${H:-}"' EXIT
printf 'pocket-ui release key check\n' >"$P/probe"
"$TOOL" sign "$KEY" "$P/probe" >/dev/null || { rm -rf "$P"; die "can't sign with $KEY"; }
if [ $FOREIGN = 0 ] && ! "$TOOL" verify "$P/probe" >/dev/null 2>&1; then
  rm -rf "$P"
  die "$KEY is not the key whose public half is in src/store.rs (PUBLIC_KEY): devices would refuse the list. Nothing written."
fi
rm -rf "$P"

rm -rf "$OUT"
mkdir -p "$OUT/updates/$CHANNEL" "$OUT/github"
OUT=$(cd "$OUT" && pwd)
CH=$OUT/updates/$CHANNEL
GH=$OUT/github
: >"$GH/assets.txt"
asset() { printf '%s\n' "$1" >>"$GH/assets.txt"; }

# 1. The app update: the tarball the Updates page installs.
APP=pocket-ui-$VERSION-aarch64.tar.gz
if [ "$BASEOS" = 1 ]; then
  APP=pocket-ui-baseos-$VERSION.tar.gz
  [ -f "$IN/$APP" ] || die "missing $APP"
  cp "$IN/$APP" "$GH/$APP"
  X=$(mktemp -d)
  tar -xzf "$GH/$APP" -C "$X" || die "cannot read $APP"
  [ "$(cat "$X/BASEOS-PORT")" = 1 ] && [ "$(cat "$X/RELEASE")" = "$VERSION" ] || die "wrong BaseOS app or version"
  for b in pocket-ui pocket-core; do check_binary "$X/bin/$b"; done
else
if [ -f "$IN/$APP" ]; then
  cp "$IN/$APP" "$GH/$APP"
else
  for b in pocket-ui pocket-core; do [ -f "$IN/bin/$b" ] || die "neither $APP nor bin/$b in $IN"; done
  S=$(mktemp -d)
  install -m 755 "$IN/bin/pocket-ui" "$IN/bin/pocket-core" "$ROOT/deploy/portmaster-setup.sh" "$S/"
  # The Chinese font files (scripts/shipped-fonts.sh): fonts/ next to the programs.
  sh "$ROOT/scripts/shipped-fonts.sh" "$S"
  # The boot screen (docs/BOOT-SPLASH.md) when it was built; a release without it shows no boot screen, nothing else.
  FILES="pocket-ui pocket-core portmaster-setup.sh fonts"
  if [ -f "$IN/bin/pocket-splash" ]; then
    install -m 755 "$IN/bin/pocket-splash" "$S/"
    FILES="pocket-ui pocket-core pocket-splash portmaster-setup.sh fonts"
  fi
  if [ -f "$IN/bin/pocket-kwin" ]; then
    install -m 755 "$IN/bin/pocket-kwin" "$S/"
    FILES="$FILES pocket-kwin"
  fi
  if [ -n "$GBA_CORE_DIR" ]; then
    sh "$ROOT/scripts/gba-core-files.sh" "$GBA_CORE_DIR" "$S/cores"
    FILES="$FILES cores"
  fi
  if [ -n "$DS_CORE_DIR" ]; then
    python3 -I "$ROOT/scripts/dsperate-files.py" "$DS_CORE_DIR" "$S/cores"
    case " $FILES " in *" cores "*) ;; *) FILES="$FILES cores";; esac
  fi
  if [ -n "$BSNES_HD_DIR" ]; then
    sh "$ROOT/scripts/bsnes-hd-files.sh" "$BSNES_HD_DIR" "$S/cores"
    case " $FILES " in *" cores "*) ;; *) FILES="$FILES cores";; esac
  fi
  if [ -n "$ARMGBA_DIR" ]; then
    sh "$ROOT/scripts/armgba-files.sh" "$ARMGBA_DIR" "$S/cores"
    case " $FILES " in *" cores "*) ;; *) FILES="$FILES cores";; esac
  fi
  EPOCH=${SOURCE_DATE_EPOCH:-$(git -C "$ROOT" log -1 --format=%ct 2>/dev/null || echo 315532800)}
  # The same bytes for the same files: fixed order, owner and time (GNU tar; another tar packs without them).
  if tar --version 2>/dev/null | grep -q GNU; then
    tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$EPOCH" -cf - -C "$S" $FILES | gzip -n9 >"$GH/$APP"
  else
    COPYFILE_DISABLE=1 tar -cf - -C "$S" $FILES | gzip -n9 >"$GH/$APP"
  fi
fi
# Whichever way it came, look at what is inside: the device links these names (pocket-splash runs through current/).
X=$(mktemp -d)
tar -xzf "$GH/$APP" -C "$X" || die "$APP can't be unpacked"
for b in pocket-ui pocket-core; do [ -f "$X/$b" ] || die "$APP has no $b"; check_binary "$X/$b"; done
[ ! -e "$X/hakux" ] || die "$APP must not carry hakux/ (hakuX ships as its own companion archive)"
# A player that paints Chinese from files needs them in the archive (else Chinese is not offered, and Japanese names lose their letters).
if grep -aqF NotoSansSC-Regular-CJK.otf "$X/pocket-ui"; then
  sh "$ROOT/scripts/shipped-fonts.sh" --check "$X" || die "$APP lacks the font files (scripts/shipped-fonts.sh)"
fi
if [ -n "$GBA_CORE_DIR" ]; then
  sh "$ROOT/scripts/gba-core-files.sh" "$GBA_CORE_DIR" "$X/.expected-cores"
  (cd "$X/.expected-cores" && find . -type f) | while IFS= read -r f; do
    cmp -s "$X/.expected-cores/$f" "$X/cores/$f" || die "the app archive lacks the verified ARM64 gpSP, licence or source offer: $f"
  done
fi
if [ -n "$DS_CORE_DIR" ]; then
  python3 -I "$ROOT/scripts/dsperate-files.py" "$DS_CORE_DIR" "$X/.expected-ds"
  (cd "$X/.expected-ds" && find . -type f) | while IFS= read -r f; do
    cmp -s "$X/.expected-ds/$f" "$X/cores/$f" || die "the app archive lacks the verified DSperate, licence or source offer: $f"
  done
fi
if [ -n "$BSNES_HD_DIR" ]; then
  sh "$ROOT/scripts/bsnes-hd-files.sh" "$BSNES_HD_DIR" "$X/.expected-bsnes"
  (cd "$X/.expected-bsnes" && find . -type f) | while IFS= read -r f; do
    cmp -s "$X/.expected-bsnes/$f" "$X/cores/$f" || die "the app archive lacks the verified bsnes-hd, licence or source offer: $f"
  done
fi
if [ -n "$ARMGBA_DIR" ]; then
  sh "$ROOT/scripts/armgba-files.sh" "$ARMGBA_DIR" "$X/.expected-armgba"
  (cd "$X/.expected-armgba" && find . -type f) | while IFS= read -r f; do
    cmp -s "$X/.expected-armgba/$f" "$X/cores/$f" || die "the app archive lacks the verified armGBA, licence or source offer: $f"
  done
fi
# Old binaries can still be packaged for rollback. A player with the DSperate
# route must carry its verified core, even when a ready archive was supplied.
if grep -aq dsperate "$X/pocket-ui"; then
  python3 -I "$ROOT/scripts/dsperate-files.py" --check "$X/cores" || die "DSperate bundle missing or stale; build scripts/build-dsperate.sh and pass --ds-core"
fi
# The same for Mode 7 HD's bsnes-hd (src/mode7_hd.rs BUNDLED): the app update brings it to cards whose image has none.
if LC_ALL=C grep -a -q 'cores/bsnes_hd_beta_libretro.so' "$X/pocket-ui"; then
  sh "$ROOT/scripts/bsnes-hd-files.sh" --check "$X/cores" || die "bsnes-hd bundle missing or stale; build scripts/build-bsnes-hd.sh and pass --bsnes-hd"
fi
# And for armGBA (src/armgba.rs BUNDLED): the app update brings it to every card.
if LC_ALL=C grep -a -q 'cores/armgba_libretro.so' "$X/pocket-ui"; then
  sh "$ROOT/scripts/armgba-files.sh" --check "$X/cores" || die "armGBA bundle missing or stale; build scripts/build-armgba.sh and pass --armgba"
fi
# A ROCKNIX player with Xbox support must also publish the companion hakuX archive (only Xbox-capable devices download it).
if [ "$CHANNEL" != brick ] && LC_ALL=C grep -a -q 'hakux_libretro.so' "$X/pocket-ui"; then
  [ -n "$HAKUX_DIR" ] || die "hakuX bundle required for ROCKNIX channel: pass --hakux DIR"
fi
fi
rm -rf "$X"
asset "$GH/$APP"

# Companion hakuX archive (Xbox-capable handhelds download it alongside the app update; weak handhelds skip it).
HAKUX_TAR=
HAKUX_VER=
if [ -n "$HAKUX_DIR" ]; then
  HAKUX_VER=$(sed -n 's/^display_version *= *"\([^ "]*\).*"/\1/p' "$ROOT/deploy/hakux/hakux_libretro.info" | head -1)
  case $HAKUX_VER in '' | *[!A-Za-z0-9.+-]*) die "unusable display_version in deploy/hakux/hakux_libretro.info: '$HAKUX_VER'" ;; esac
  HAKUX_TAR=pocket-ui-hakux-$HAKUX_VER-aarch64.tar.gz
  H=$(mktemp -d)
  sh "$ROOT/scripts/hakux-files.sh" "$HAKUX_DIR" "$H/hakux"
  EPOCH=${SOURCE_DATE_EPOCH:-$(git -C "$ROOT" log -1 --format=%ct 2>/dev/null || echo 315532800)}
  if tar --version 2>/dev/null | grep -q GNU; then
    tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$EPOCH" -cf - -C "$H" hakux | gzip -n9 >"$GH/$HAKUX_TAR"
  else
    COPYFILE_DISABLE=1 tar -cf - -C "$H" hakux | gzip -n9 >"$GH/$HAKUX_TAR"
  fi
  mkdir -p "$H/check"
  tar -xzf "$GH/$HAKUX_TAR" -C "$H/check" || die "$HAKUX_TAR can't be unpacked"
  diff -qr "$H/hakux" "$H/check/hakux" || die "the hakuX archive lacks the verified hakuX bundle"
  rm -rf "$H"
  asset "$GH/$HAKUX_TAR"
fi

# Corresponding GPL source archive for all bundled cores in this release (published as a GitHub release asset;
# each device package carries SOURCE-OFFER.txt instead of repeating these archives).
if [ -n "$GBA_CORE_DIR$DS_CORE_DIR$BSNES_HD_DIR$ARMGBA_DIR" ]; then
  CORE_SRC_TAR=pocket-ui-$VERSION-core-sources.tar
  set -- --version "$VERSION" --out "$GH/$CORE_SRC_TAR"
  [ -z "$GBA_CORE_DIR" ] || set -- "$@" --gba-core "$GBA_CORE_DIR"
  [ -z "$DS_CORE_DIR" ] || set -- "$@" --ds-core "$DS_CORE_DIR"
  [ -z "$BSNES_HD_DIR" ] || set -- "$@" --bsnes-hd "$BSNES_HD_DIR"
  [ -z "$ARMGBA_DIR" ] || set -- "$@" --armgba "$ARMGBA_DIR"
  sh "$ROOT/scripts/core-sources-archive.sh" "$@"
  sh "$ROOT/scripts/core-sources-archive.sh" --check "$GH/$CORE_SRC_TAR"
  asset "$GH/$CORE_SRC_TAR"
fi

# 2. The channel list: carried over from the live one, then each file of this release, signed after each step.
INDEX=$CH/update.json
if [ -n "$PREVIOUS" ]; then
  [ -f "$PREVIOUS" ] && [ -f "$PREVIOUS.sig" ] || die "--previous needs the file and its .sig: $PREVIOUS"
  verify_list "$PREVIOUS" >/dev/null ||
    die "the previous list $PREVIOUS is not signed by the expected key"
  kind=$(python3 -I "$ROOT/scripts/check-channel-sources.py" --detect "$PREVIOUS" "$CHANNEL") || die "invalid previous list"
  [ "$kind" != baseos ] || [ "$BASEOS" = 1 ] || die "BaseOS list on a different channel"
  cp "$PREVIOUS" "$INDEX"
elif [ "$BASEOS" = 1 ]; then
  printf '%s\n' '{"format":1,"target":"baseos-h700"}' >"$INDEX"
fi
[ -z "$NOTES_FILE" ] || NOTES=$(cat "$NOTES_FILE")
[ -n "$NOTES" ] || [ ! -f "$IN/NOTES.txt" ] || NOTES=$(cat "$IN/NOTES.txt")
add() { # kind version file
  check_size "$3"
  "$TOOL" update "$KEY" "$INDEX" "$1" "$2" "$3" "$BASE_URL/$(basename "$3")" "$NOTES" >/dev/null
  printf '  %-12s %-10s %s\n' "$1" "$2" "$BASE_URL/$(basename "$3")"
}
echo "release-channel: pocket-ui $VERSION, channel $CHANNEL"
add app "$VERSION" "$GH/$APP"
if [ "$BASEOS" = 1 ]; then
  if [ "$SYSTEM" = 1 ]; then "$TOOL" system "$KEY" "$INDEX" "$@"; fi
  python3 -I "$ROOT/scripts/check-channel-sources.py" baseos "$INDEX" "$REPO" || die "invalid BaseOS list"
else
if [ "$DIRECT_APP" = 1 ]; then
  [ "$(size_of "$GH/$APP")" -le 80000000 ] || die "app exceeds the 80 MB direct-hosting budget"
  cp "$GH/$APP" "$CH/$APP"
  if [ "$CHANNEL" = brick ]; then
    "$TOOL" mirror "$KEY" "$INDEX" app "$SITE/updates/$CHANNEL/$APP" >/dev/null
    printf '  %-12s %-10s %s (website fallback)\n' app "$VERSION" "$SITE/updates/$CHANNEL/$APP"
  else
    "$TOOL" update "$KEY" "$INDEX" app "$VERSION" "$GH/$APP" "$SITE/updates/$CHANNEL/$APP" "$NOTES" >/dev/null
    "$TOOL" mirror "$KEY" "$INDEX" app "$BASE_URL/$APP" >/dev/null
    "$TOOL" prefer "$KEY" "$INDEX" app "$BASE_URL/$APP" >/dev/null
    printf '  %-12s %-10s %s (legacy primary; new clients prefer GitHub)\n' app "$VERSION" "$SITE/updates/$CHANNEL/$APP"
  fi
fi
if [ -n "$HAKUX_TAR" ]; then
  add hakux "$HAKUX_VER" "$GH/$HAKUX_TAR"
  if [ "$DIRECT_APP" = 1 ]; then
    # An update that needs hakuX fails as a whole without it, so the emergency copy covers it as well.
    [ "$(size_of "$GH/$HAKUX_TAR")" -le 80000000 ] || die "hakuX exceeds the 80 MB direct-hosting budget"
    cp "$GH/$HAKUX_TAR" "$CH/$HAKUX_TAR"
    "$TOOL" mirror "$KEY" "$INDEX" hakux "$SITE/updates/$CHANNEL/$HAKUX_TAR" >/dev/null
    printf '  %-12s %-10s %s (website fallback)\n' hakux "$HAKUX_VER" "$SITE/updates/$CHANNEL/$HAKUX_TAR"
  fi
fi
if [ -n "$OS_TAR" ]; then
  [ -f "$OS_TAR" ] || die "no system tar $OS_TAR"
  # The device takes only a *.tar name (update::stage_os).
  case $(basename "$OS_TAR") in *[!A-Za-z0-9._+-]* | *..*) die "odd system tar name: $(basename "$OS_TAR")" ;; *.tar) ;; *) die "a system update is a .tar: $OS_TAR" ;; esac
  add os "$OS_VERSION" "$OS_TAR"
  asset "$(cd "$(dirname "$OS_TAR")" && pwd)/$(basename "$OS_TAR")"
fi
for kind in install_zip sd_image; do
  case $kind in install_zip) f=$IN/pocket-ui-$VERSION-rocknix-install.zip ;; *) f=$IN/pocket-ui-$VERSION-rp-mini-v2.img.xz ;; esac
  [ -f "$f" ] || { echo "  $kind: none in $IN (left out)"; continue; }
  add "$kind" "$VERSION" "$f"
  asset "$f"
  # The image's notes go along, under the same name as make-image.sh writes them.
  if [ $kind = sd_image ] && [ -f "${f%.img.xz}.txt" ]; then asset "${f%.img.xz}.txt"; fi
done
# The loose Ports scripts and the other zips of the release page. GitHub turns a space in an asset's name into a dot
# ("Install pocket-ui.sh" becomes Install.pocket-ui.sh), so the file is uploaded and listed in SHA256SUMS under the dotted
# name: `sha256sum -c` then finds what was downloaded. They work under either name (port-installer.sh looks at "Uninstall*").
for f in "Install pocket-ui.sh" "Uninstall pocket-ui.sh"; do
  [ -f "$IN/$f" ] || continue
  g=$(printf '%s' "$f" | tr ' ' '.')
  cp "$IN/$f" "$GH/$g"
  asset "$GH/$g"
done
for f in "$IN/pocket-ui-$VERSION-ports-installer.zip" "$IN/pocket-ui-$VERSION-rocknix-card.zip"; do
  [ -f "$f" ] && asset "$f"
done

fi

# 3. The signature must be one pocket-ui accepts: the public key in src/store.rs.
if [ $FOREIGN = 1 ]; then
  "$TOOL" verify "$INDEX" "$KEY" >/dev/null || die "the list does not verify"
  echo "release-channel: WARNING: signed with a key pocket-ui does not have built in (--allow-foreign-key); devices refuse this list"
elif ! "$TOOL" verify "$INDEX" >/dev/null 2>&1; then
  rm -rf "$OUT"
  die "$KEY is not the key whose public half is in src/store.rs (PUBLIC_KEY): devices would refuse the list. Nothing written."
fi

# 4. The store catalog, when there is one: a signed folder from scripts/make-test-catalog.sh or by hand (docs/STORE.md).
if [ -f "$IN/store/catalog.json" ]; then
  if [ $FOREIGN = 1 ]; then "$TOOL" verify "$IN/store/catalog.json" "$KEY" >/dev/null; else "$TOOL" verify "$IN/store/catalog.json" >/dev/null; fi ||
    die "$IN/store/catalog.json is not signed by the expected key"
  mkdir -p "$OUT/updates/store"
  cp -R "$IN/store/." "$OUT/updates/store/"
  echo "  store        catalog.json ($(du -sk "$OUT/updates/store" | cut -f1) KB with its packages)"
fi

# 5. Checksums for the release page, the headers for Vercel, and what to do next.
(cd "$GH" && while read -r f; do
  printf '%s  %s\n' "$("$TOOL" hash "$f" | cut -d' ' -f1)" "$(basename "$f")"
done <assets.txt) >"$GH/SHA256SUMS"
asset "$GH/SHA256SUMS"
printf '%s\n' "$NOTES" >"$GH/notes.md"
cat >"$OUT/vercel-headers.json" <<'EOF'
{
  "headers": [
    {
      "source": "/updates/(.*)",
      "headers": [
        { "key": "Cache-Control", "value": "no-cache, no-store, must-revalidate" },
        { "key": "Pragma", "value": "no-cache" }
      ]
    }
  ]
}
EOF
SITE_KB=$(du -sk "$OUT/updates" | cut -f1)
CHECK_FLAGS=
if [ "$DIRECT_APP" = 1 ]; then
  CHECK_FLAGS=" --site-copy"
  echo "release-channel: WARNING: --direct-app puts $SITE_KB KB on the website; go back to a GitHub-only list as soon as GitHub Releases can be reached"
elif [ "$SITE_KB" -ge 20480 ]; then
  echo "release-channel: WARNING: updates/ is $SITE_KB KB; the website is for signed lists. Put big store packages on GitHub Releases"
fi
cat >"$OUT/NEXT-STEPS.txt" <<EOF
pocket-ui $VERSION, channel $CHANNEL. Nothing has been published.

1. GitHub release (the files the list points to must be there first):
   gh release create v$VERSION --repo $REPO --title "pocket-ui $VERSION" --notes-file $GH/notes.md \\
     \$(cat $GH/assets.txt)
2. Check the uploads against the signed list (downloads every file once, as a device does):
   scripts/release-channel.sh --check $INDEX$CHECK_FLAGS
3. Copy $OUT/updates/ into the website's folder (updates/ next to index.html), keep the /updates/ rule of
   vercel-headers.json in its vercel.json and deploy the website. Then run --check without --site-copy: every file is live.
4. Never delete or replace a file of the GitHub release: it is the only source for every device that is offered this list.
EOF
echo "release-channel: wrote $OUT ($(wc -l <"$GH/assets.txt" | tr -d ' ') files for the GitHub release); next: $OUT/NEXT-STEPS.txt"
