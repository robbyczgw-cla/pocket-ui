#!/bin/sh
# Bundle the verified corresponding source archives of pocket-ui's bundled Linux libretro cores
# into one release asset (`pocket-ui-<version>-core-sources.tar`) for GitHub Releases, plus a
# top-level SOURCE-OFFER.txt and SHA256SUMS.
#
#   scripts/core-sources-archive.sh --version V --out FILE --gba-core DIR --ds-core DIR --bsnes-hd DIR --armgba DIR
#   scripts/core-sources-archive.sh --check FILE
#
# The core staging scripts (gba-core-files.sh, armgba-files.sh, bsnes-hd-files.sh, dsperate-files.py)
# verify each source tarball at staging time and place a written GPL source offer (SOURCE-OFFER.txt)
# inside the package instead of duplicating ~16 MiB of source.tar.gz into every OTA and SD card.
# This script packs all four verified archives into one deterministic uncompressed tar (the inner
# .tar.gz files are already compressed) so they publish once alongside the release.
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
die() { echo "core-sources-archive: $*" >&2; exit 1; }

EXPECTED_ARCHIVES="
armgba-06ce1ec.tar.gz:9794db45ee21c7137c318363eb2ce6bd7db28fa1ed2c080fce751b6d5967f7f1
bsnes_hd_beta-fc26b25.tar.gz:0e9c21c431fde724b88658ad5a6d93be65ac8599d3c27ef2be08dab806bc2af8
dsperate-27b9d76.tar.gz:a33018d7e05b107de9fc31ce72f03fef6d4e4a57d1e418b759c66797e1647315
gpsp-5819380.tar.gz:97c7f7c90a9bbddb690c38bce7b261da888b2e61b4dcf93ef29e18ef38feabc1
"

if [ "${1:-}" = --check ]; then
  [ $# -eq 2 ] || { echo 'usage: core-sources-archive.sh --check FILE' >&2; exit 2; }
  ARCHIVE=$2
  [ -s "$ARCHIVE" ] || die "missing archive: $ARCHIVE"
  T=$(mktemp -d)
  trap 'rm -rf "$T"' EXIT
  tar -xf "$ARCHIVE" -C "$T" || die "cannot unpack $ARCHIVE"
  [ -f "$T/SOURCE-OFFER.txt" ] && [ ! -L "$T/SOURCE-OFFER.txt" ] && [ -s "$T/SOURCE-OFFER.txt" ] || die "$ARCHIVE lacks regular SOURCE-OFFER.txt"
  [ -f "$T/SHA256SUMS" ] && [ ! -L "$T/SHA256SUMS" ] && [ -s "$T/SHA256SUMS" ] || die "$ARCHIVE lacks regular SHA256SUMS"
  grep -q '^Written offer$' "$T/SOURCE-OFFER.txt" || die "$ARCHIVE SOURCE-OFFER.txt lacks Written offer"
  grep -q 'at least three years' "$T/SOURCE-OFFER.txt" || die "$ARCHIVE SOURCE-OFFER.txt lacks three-year term"
  grep -q 'spare parts or customer support' "$T/SOURCE-OFFER.txt" || die "$ARCHIVE SOURCE-OFFER.txt lacks GPLv3 §6(b) support term"
  (cd "$T" && sha256sum -c SHA256SUMS >/dev/null) || die "$ARCHIVE SHA256SUMS mismatch"
  # Reject symlinks anywhere in the archive and ensure every regular file (except SHA256SUMS) is verified.
  [ -z "$(find "$T" -type l)" ] || die "$ARCHIVE contains symlinks"
  listed=$(awk '{ p = $2; sub(/^\*/, "", p); sub(/^\.\//, "", p); print p }' "$T/SHA256SUMS" | LC_ALL=C sort)
  actual=$(cd "$T" && find . -type f ! -name SHA256SUMS | sed 's#^\./##' | LC_ALL=C sort)
  [ "$listed" = "$actual" ] || die "$ARCHIVE contains files not covered by SHA256SUMS"
  # Every expected bundled core source archive must be a non-empty regular file matching its pinned SHA-256.
  for entry in $EXPECTED_ARCHIVES; do
    exp=${entry%%:*}
    want_sha=${entry#*:}
    [ -f "$T/sources/$exp" ] && [ ! -L "$T/sources/$exp" ] && [ -s "$T/sources/$exp" ] || die "$ARCHIVE is missing regular core source sources/$exp"
    got_sha=$(sha256sum "$T/sources/$exp" | cut -d ' ' -f1)
    [ "$got_sha" = "$want_sha" ] || die "$ARCHIVE sources/$exp sha256 $got_sha differs from pinned $want_sha"
  done
  COUNT=$(find "$T/sources" -maxdepth 1 -type f -name '*.tar.gz' 2>/dev/null | wc -l | tr -d ' ')
  echo "core-sources-archive: ok ($COUNT source archive(s) verified in $(basename "$ARCHIVE"))"
  exit 0
fi

VERSION=
OUT=
GBA_CORE_DIR=
DS_CORE_DIR=
BSNES_HD_DIR=
ARMGBA_DIR=
while [ $# -gt 0 ]; do
  case $1 in
    --version) VERSION=$2; shift ;;
    --out) OUT=$2; shift ;;
    --gba-core) GBA_CORE_DIR=$2; shift ;;
    --ds-core) DS_CORE_DIR=$2; shift ;;
    --bsnes-hd) BSNES_HD_DIR=$2; shift ;;
    --armgba) ARMGBA_DIR=$2; shift ;;
    -h | --help) sed -n '2,12p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done

[ -n "$VERSION" ] || die "--version is required"
[ -n "$OUT" ] || die "--out is required"
[ -n "$GBA_CORE_DIR" ] || die "--gba-core is required (all 4 bundled Linux cores must be included)"
[ -n "$ARMGBA_DIR" ] || die "--armgba is required (all 4 bundled Linux cores must be included)"
[ -n "$BSNES_HD_DIR" ] || die "--bsnes-hd is required (all 4 bundled Linux cores must be included)"
[ -n "$DS_CORE_DIR" ] || die "--ds-core is required (all 4 bundled Linux cores must be included)"

S=$(mktemp -d)
trap 'rm -rf "$S"' EXIT
mkdir -p "$S/sources"
LIST=$S/cores.list
: >"$LIST"

add_src() { # name label licence upstream commit src_file
  name=$1 label=$2 lic=$3 upstream=$4 commit=$5 src=$6
  [ -s "$src" ] || die "$name source archive missing: $src"
  base=$(basename "$src")
  install -m 644 "$src" "$S/sources/$base"
  sha=$(sha256sum "$S/sources/$base" | cut -d ' ' -f1)
  cat >>"$LIST" <<EOF
$label
    licence:  $lic
    upstream: $upstream
    commit:   $commit
    source:   sources/$base
              sha256 $sha

EOF
}

sh "$ROOT/scripts/gba-core-files.sh" --verify "$GBA_CORE_DIR" || die "gpSP build check failed: $GBA_CORE_DIR"
add_src gpsp "gpSP (GBA)" "GPL-2.0-or-later" \
  "https://github.com/libretro/gpsp" "5819380c2ffb0900219d700a382ee68c464ebb99" \
  "$GBA_CORE_DIR/sources/gpsp-5819380.tar.gz"

sh "$ROOT/scripts/armgba-files.sh" --verify "$ARMGBA_DIR" || die "arqGBA build check failed: $ARMGBA_DIR"
add_src armgba "arqGBA (GBA, GB, GBC)" "GPL-2.0-or-later AND MPL-2.0 AND MIT AND BSD-3-Clause AND ISC AND OFL-1.1 AND Zlib" \
  "https://github.com/Arqulation/arqGBA" "06ce1ec11cfb9dccd05b7ca287f622b181f3310a (v2.6.1, with Arqulators ff0bf48 and zlib 51b7f2a)" \
  "$ARMGBA_DIR/sources/armgba-06ce1ec.tar.gz"

sh "$ROOT/scripts/bsnes-hd-files.sh" --verify "$BSNES_HD_DIR" || die "bsnes-hd build check failed: $BSNES_HD_DIR"
add_src bsnes-hd "bsnes-hd (SNES Mode 7 HD)" "GPL-3.0 AND MIT" \
  "https://github.com/DerKoun/bsnes-hd" "fc26b25ea236f0f877f0265d2a2c37dfd93dfde9" \
  "$BSNES_HD_DIR/sources/bsnes_hd_beta-fc26b25.tar.gz"

python3 -I "$ROOT/scripts/dsperate-files.py" --verify "$DS_CORE_DIR" || die "DSperate build check failed: $DS_CORE_DIR"
add_src dsperate "DSperate (Nintendo DS)" "GPL-3.0-or-later AND MIT AND BSD-2-Clause AND OFL-1.1" \
  "https://github.com/beebono/DSperate and https://github.com/thwonp/dsperate-lr" \
  "wrapper 27b9d76fb4c900d29f9629806f316527b5da90c2, engine 286f72107917b5842ee2e8d4da7ed80c0a4fec2b" \
  "$DS_CORE_DIR/sources/dsperate-27b9d76.tar.gz"

cat >"$S/SOURCE-OFFER.txt" <<EOF
Corresponding source code for pocket-ui $VERSION bundled Linux cores
====================================================================

This archive holds the complete corresponding source code of the libretro cores
bundled alongside pocket-ui $VERSION on Linux (ROCKNIX and dArkOS), at the exact
commits and with the exact patches built into the release. It is published at no
further charge alongside the release binaries at:
https://github.com/robbyczgw-cla/pocket-ui/releases/tag/v$VERSION


Included source archives
------------------------

$(cat "$LIST")
Written offer
-------------

For at least three years from the release of pocket-ui $VERSION, and for as long
as spare parts or customer support are offered for the product model, anyone can
get the complete corresponding source code of the GPL-, LGPL- and MPL-licensed
cores bundled with pocket-ui, for no charge beyond the cost of physically
performing source distribution. To ask, open an issue titled "Source request" at
https://github.com/robbyczgw-cla/pocket-ui/issues and name this release:
pocket-ui $VERSION ($(basename "$OUT")).
This offer is valid for anyone who has this information.
EOF

rm -f "$LIST"
(cd "$S" && find . -type f ! -name SHA256SUMS | LC_ALL=C sort | xargs sha256sum >SHA256SUMS)
mkdir -p "$(dirname "$OUT")"
EPOCH=${SOURCE_DATE_EPOCH:-$(git -C "$ROOT" log -1 --format=%ct 2>/dev/null || echo 315532800)}
if tar --version 2>/dev/null | grep -q GNU; then
  tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$EPOCH" -cf "$OUT.part" -C "$S" SOURCE-OFFER.txt SHA256SUMS sources
else
  python3 -I - "$S" "$OUT.part" "$EPOCH" <<'PY'
import os, sys, tarfile
src, out, epoch = sys.argv[1], sys.argv[2], int(sys.argv[3])
def norm(ti):
    ti.uid = 0; ti.gid = 0; ti.uname = ""; ti.gname = ""; ti.mtime = epoch
    return ti
with tarfile.open(out, "w", format=tarfile.GNU_FORMAT) as tf:
    for top in ("SOURCE-OFFER.txt", "SHA256SUMS", "sources"):
        full = os.path.join(src, top)
        if os.path.isdir(full):
            tf.add(full, arcname=top, recursive=False, filter=norm)
            for name in sorted(os.listdir(full)):
                tf.add(os.path.join(full, name), arcname=f"{top}/{name}", recursive=False, filter=norm)
        else:
            tf.add(full, arcname=top, recursive=False, filter=norm)
PY
fi
mv "$OUT.part" "$OUT"
sh "$0" --check "$OUT" >/dev/null
echo "core-sources-archive: wrote $OUT ($(wc -c <"$OUT" | tr -d ' ') bytes)"
