#!/bin/sh
# Stage the pinned ARM64 armGBA (GBA, Game Boy and Game Boy Color, src/armgba.rs) beside a release's programs, as gpSP,
# DSperate and bsnes-hd are: every ROCKNIX package, image and app update carry it, so pocket-ui can offer it on any card.
#   scripts/armgba-files.sh BUILD_DIR DEST     BUILD_DIR: scripts/build-armgba.sh's OUT; DEST: the release's cores/
#   scripts/armgba-files.sh --check CORES_DIR  exit 1 unless the verified core, its licences and its source are there
#   scripts/armgba-files.sh --verify BUILD_DIR exit 1 unless BUILD_DIR holds the pinned build (a core kit for the Brick's card)
#   scripts/armgba-files.sh --expected VERSION CORES_DIR   the image check's expected STORAGE lines for a staged armGBA
# DEST gets armgba_libretro.so and armgba/ (LICENSE: GPL-2.0-or-later; LICENSE-MPL-2.0: its mGBA-derived parts; LICENSE-SameBoy
# and LICENSE-SameDuck: MIT/Expat parts; LICENSE-zlib: the zlib linked in; SOURCE-OFFER.txt: written GPL source offer naming
# the corresponding source archive published on the release page; SOURCE.txt; the build recipe; SHA256SUMS over all of it).
# Never touches DEST/SHA256SUMS (gpSP's).
set -eu
SHA=b2e0d452032666ae178a6bfb3cf220a80e33d5a8edb2749c291a24fbe21890a3
COMMIT=a70182ade0ff4e8eef3f0c987627739e0aa12401
ZLIB=51b7f2abdade71cd9bb0e7a373ef2610ec6f9daf
SRC_ARCHIVE=armgba-${COMMIT%${COMMIT#???????}}.tar.gz
# The corresponding source (armGBA and zlib), the same bytes from both builds: pinned apart from any manifest.
SRC_SHA=cd454aa89fbd4b4ae68a2044f23b4376f21324c62ebcbafd7c68290be680b6cb
# Every file a staged armgba/ must have; SHA256SUMS alone only covers what was supplied.
NEED='LICENSE LICENSE-MPL-2.0 LICENSE-SameBoy LICENSE-zlib SOURCE.txt SOURCE-OFFER.txt build-armgba.sh brick-build-cores.sh brick-clear-cache.h brick-core-source.py'
die() { echo "armgba-files: $*" >&2; exit 1; }
check() {
  [ "$(sha256sum "$1/armgba_libretro.so" 2>/dev/null | cut -d ' ' -f1)" = "$SHA" ] || return 1
  [ ! -e "$1/armgba/source.tar.gz" ] || return 1
  for f in $NEED; do [ -s "$1/armgba/$f" ] || return 1; done
  grep -q '^Written offer$' "$1/armgba/SOURCE-OFFER.txt" \
    && grep -q 'at least three years' "$1/armgba/SOURCE-OFFER.txt" \
    && grep -q "$SRC_SHA" "$1/armgba/SOURCE-OFFER.txt" \
    && (cd "$1/armgba" && sha256sum -c SHA256SUMS >/dev/null 2>&1)
}
build_ok() {
  [ "$(sha256sum "$1/cores/armgba_libretro.so" 2>/dev/null | cut -d ' ' -f1)" = "$SHA" ] \
    && [ -s "$1/licences/armgba/LICENSE" ] && [ -s "$1/licences/armgba/LICENSES/MPL-2.0.txt" ] \
    && [ -s "$1/licences/armgba/LICENSES/SameBoy.txt" ] && [ -s "$1/licences/armgba/zlib/LICENSE" ] \
    && [ "$(sha256sum "$1/sources/armgba-${COMMIT%${COMMIT#???????}}.tar.gz" 2>/dev/null | cut -d ' ' -f1)" = "$SRC_SHA" ]
}
case ${1:-} in
--check)
  [ $# -eq 2 ] || { echo 'usage: armgba-files.sh --check CORES_DIR' >&2; exit 2; }
  check "$2" || die "$2 lacks the verified armGBA, its licences or its source (scripts/build-armgba.sh, then --armgba BUILD_DIR)"
  exit 0 ;;
--expected)
  # The image checks' expected STORAGE lines for a staged armGBA (scripts/image/check.sh, check-h700.sh): cores/, the core, its folder, SHA256SUMS
  # and exactly the files SHA256SUMS names in that folder ("./NAME"; "../armgba_libretro.so" is the core). An extra file that
  # SHA256SUMS does not name is then a difference in the list; --check proves the named ones.
  [ $# -eq 3 ] || { echo 'usage: armgba-files.sh --expected VERSION CORES_DIR' >&2; exit 2; }
  [ -f "$3/armgba/SHA256SUMS" ] || die "$3/armgba/SHA256SUMS missing"
  P=./pocket-ui/releases/$2/cores
  # cores/ itself too: on a card where armGBA is the only bundled core no other list names it (the checks sort -u the list).
  printf '755 0:0 d %s\n755 0:0 f %s/armgba_libretro.so\n755 0:0 d %s/armgba\n644 0:0 f %s/armgba/SHA256SUMS\n' "$P" "$P" "$P" "$P"
  awk -v p="$P" '{ n = $2; sub(/^\*/, "", n); sub(/^\.\//, "", n) } n !~ /\// { print "644 0:0 f " p "/armgba/" n }' "$3/armgba/SHA256SUMS"
  exit 0 ;;
--verify)
  [ $# -eq 2 ] || { echo 'usage: armgba-files.sh --verify BUILD_DIR' >&2; exit 2; }
  build_ok "$2" || die "$2 has no verified armGBA build with its licences and source (scripts/build-armgba.sh)"
  exit 0 ;;
esac
[ $# -eq 2 ] || { echo 'usage: armgba-files.sh BUILD_DIR DEST | --check CORES_DIR | --verify BUILD_DIR | --expected VERSION CORES_DIR' >&2; exit 2; }
SRC=$1 DEST=$2
SO=$SRC/cores/armgba_libretro.so
file -b "$SO" | grep -q 'ELF 64-bit LSB.*ARM aarch64' || die 'requires the ARM64 build of scripts/build-armgba.sh'
# The pin: zig 0.17.0, glibc 2.17, armGBA v2.1.1 with zlib 1.3.1; the same bytes from two fresh work folders (01.12.2026).
build_ok "$SRC" || die 'unverified core build, or its licences or source are missing'
ROOT=$(cd "$(dirname "$0")/.." && pwd)
L=$SRC/licences/armgba
mkdir -p "$DEST/armgba"
rm -f "$DEST/armgba/source.tar.gz"
install -m 755 "$SO" "$DEST/armgba_libretro.so"
install -m 644 "$L/LICENSE" "$DEST/armgba/LICENSE"
install -m 644 "$L/LICENSES/MPL-2.0.txt" "$DEST/armgba/LICENSE-MPL-2.0"
install -m 644 "$L/LICENSES/SameBoy.txt" "$DEST/armgba/LICENSE-SameBoy"
install -m 644 "$L/zlib/LICENSE" "$DEST/armgba/LICENSE-zlib"
[ ! -s "$L/libretro_megaduck/LICENSE" ] || install -m 644 "$L/libretro_megaduck/LICENSE" "$DEST/armgba/LICENSE-SameDuck"
printf '%s\n' 'armGBA by MagnominusGit: https://github.com/MagnominusGit/armGBA' "Commit: $COMMIT (v2.1.1)" \
  'GPL-2.0-or-later (LICENSE). Parts from mGBA by Jeffrey Pfau and contributors, MPL-2.0 (LICENSE-MPL-2.0); parts from SameBoy by' \
  'Lior Halphon, MIT (LICENSE-SameBoy); the Mega Duck laptop parts from Super Junior SameDuck by bbbbbr, Expat (LICENSE-SameDuck).' \
  "Linked in: zlib 1.3.1 by Jean-loup Gailly and Mark Adler, https://github.com/madler/zlib commit $ZLIB (LICENSE-zlib)." \
  "Corresponding source of both (zlib in its zlib/ folder): $SRC_ARCHIVE (sha256 $SRC_SHA)." \
  'Published beside this release in pocket-ui-<version>-core-sources.tar (see SOURCE-OFFER.txt).' \
  'Build: zig 0.17.0, aarch64-linux-gnu.2.17, CMake Release, -DARMGBA_JIT=ON -DARMGBA_SDL=OFF, target armgba_libretro, the instruction' \
  'cache synchronized by brick-clear-cache.h (build-armgba.sh, brick-build-cores.sh).' >"$DEST/armgba/SOURCE.txt"
cat >"$DEST/armgba/SOURCE-OFFER.txt" <<EOF
Corresponding source code for armGBA (ARM64 libretro core)
==========================================================

armGBA is licensed under GPL-2.0-or-later (LICENSE), with MPL-2.0 (LICENSE-MPL-2.0),
MIT/Expat (LICENSE-SameBoy, LICENSE-SameDuck) and zlib (LICENSE-zlib) components.
Upstream: https://github.com/MagnominusGit/armGBA
Commit:   $COMMIT (v2.1.1), with zlib $ZLIB
Archive:  sources/$SRC_ARCHIVE in pocket-ui-<version>-core-sources.tar
SHA-256:  $SRC_SHA

The archive holds the complete corresponding source of armGBA and zlib; the build
recipe and cache-sync header are next to this file. The archive is published at no
further charge alongside each release at:
https://github.com/robbyczgw-cla/pocket-ui/releases


Written offer
-------------

For at least three years from the release of this package, and for as long as spare
parts or customer support are offered for the product model, anyone can get the
complete corresponding source code of armGBA and its linked zlib as built here, for
no charge beyond the cost of physically performing source distribution. To ask, open
an issue titled "Source request" at https://github.com/robbyczgw-cla/pocket-ui/issues
and name armGBA ($SRC_ARCHIVE, sha256 $SRC_SHA).
This offer is valid for anyone who has this information.
EOF
install -m 644 "$ROOT/scripts/build-armgba.sh" "$ROOT/scripts/brick-build-cores.sh" "$ROOT/scripts/brick-clear-cache.h" \
  "$ROOT/scripts/brick-core-source.py" "$DEST/armgba/"
(cd "$DEST/armgba" && { find . -type f ! -name SHA256SUMS | LC_ALL=C sort | xargs sha256sum; sha256sum ../armgba_libretro.so; } >SHA256SUMS)
check "$DEST" || die "staged files don't check out in $DEST"
