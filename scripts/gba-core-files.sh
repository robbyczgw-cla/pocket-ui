#!/bin/sh
# Stage the pinned ARM64 gpSP build, licence, build recipe and written GPL source offer beside a release's programs.
# Input: the core-build output (cores/, licences/gpsp/COPYING, sources/gpsp-5819380.tar.gz).
# Never take ROCKNIX's ELF32 gpSP for the ELF64 pocket-core.
#   scripts/gba-core-files.sh BUILD_DIR DEST
#   scripts/gba-core-files.sh --verify BUILD_DIR
#   scripts/gba-core-files.sh --check CORES_DIR
set -eu
SO_SHA=7e60aa52c9e81375cd5c342abc00e54717774a1af28691c78480c1d76057d202
COMMIT=5819380c2ffb0900219d700a382ee68c464ebb99
SRC_ARCHIVE=gpsp-5819380.tar.gz
SRC_SHA=97c7f7c90a9bbddb690c38bce7b261da888b2e61b4dcf93ef29e18ef38feabc1
die() { echo "gba-core-files: $*" >&2; exit 1; }
build_ok() {
  [ -s "$1/cores/gpsp_libretro.so" ] \
    && file -b "$1/cores/gpsp_libretro.so" | grep -q 'ELF 64-bit LSB.*ARM aarch64' \
    && [ "$(sha256sum "$1/cores/gpsp_libretro.so" 2>/dev/null | cut -d ' ' -f1)" = "$SO_SHA" ] \
    && [ -s "$1/licences/gpsp/COPYING" ] \
    && [ "$(sha256sum "$1/sources/$SRC_ARCHIVE" 2>/dev/null | cut -d ' ' -f1)" = "$SRC_SHA" ]
}
check() {
  [ "$(sha256sum "$1/gpsp_libretro.so" 2>/dev/null | cut -d ' ' -f1)" = "$SO_SHA" ] || return 1
  [ ! -e "$1/gpsp/source.tar.gz" ] || return 1
  for f in SHA256SUMS gpsp/COPYING gpsp/SOURCE.txt gpsp/SOURCE-OFFER.txt gpsp/build-gpsp.sh gpsp/clear-cache.h; do
    [ -s "$1/$f" ] || return 1
  done
  grep -q '^Written offer$' "$1/gpsp/SOURCE-OFFER.txt" \
    && grep -q 'at least three years' "$1/gpsp/SOURCE-OFFER.txt" \
    && grep -q "$SRC_SHA" "$1/gpsp/SOURCE-OFFER.txt" \
    && (cd "$1" && sha256sum -c SHA256SUMS >/dev/null 2>&1)
}
case ${1:-} in
--verify)
  [ $# -eq 2 ] || { echo 'usage: gba-core-files.sh --verify BUILD_DIR' >&2; exit 2; }
  build_ok "$2" || die "$2 has no verified ARM64 gpSP build with its licence and source"
  exit 0 ;;
--check)
  [ $# -eq 2 ] || { echo 'usage: gba-core-files.sh --check CORES_DIR' >&2; exit 2; }
  check "$2" || die "$2 lacks the verified ARM64 gpSP, its licence or its written source offer"
  exit 0 ;;
esac
[ $# -eq 2 ] || { echo 'usage: gba-core-files.sh BUILD_DIR DEST | --verify BUILD_DIR | --check CORES_DIR' >&2; exit 2; }
SRC=$1 DEST=$2
SO=$SRC/cores/gpsp_libretro.so
file -b "$SO" | grep -q 'ELF 64-bit LSB.*ARM aarch64' || die 'requires ARM64 gpSP'
# This pin includes the ARM64 dynarec and the instruction-cache sync used by the release build.
build_ok "$SRC" || die 'unverified core build, or its licence or corresponding source is missing'
mkdir -p "$DEST/gpsp"
rm -f "$DEST/gpsp/source.tar.gz"
install -m 755 "$SO" "$DEST/gpsp_libretro.so"
install -m 644 "$SRC/licences/gpsp/COPYING" "$DEST/gpsp/COPYING"
printf '%s\n' \
  'gpSP: https://github.com/libretro/gpsp' \
  "Commit: $COMMIT" \
  "GPL-2.0-or-later; corresponding source archive: $SRC_ARCHIVE (sha256 $SRC_SHA)." \
  'Published beside this release in pocket-ui-<version>-core-sources.tar (see SOURCE-OFFER.txt).' \
  'Build: aarch64-linux-gnu.2.33, CPU_ARCH=arm64 HAVE_DYNAREC=1.' \
  'Instruction-cache sync patch and build recipe accompany this notice.' >"$DEST/gpsp/SOURCE.txt"
cat >"$DEST/gpsp/SOURCE-OFFER.txt" <<EOF
Corresponding source code for gpSP (ARM64 libretro core)
========================================================

gpSP is licensed under the GNU General Public License, version 2 or later (COPYING).
Upstream: https://github.com/libretro/gpsp
Commit:   $COMMIT
Archive:  sources/$SRC_ARCHIVE in pocket-ui-<version>-core-sources.tar
SHA-256:  $SRC_SHA

The archive holds the complete corresponding source at the commit above; the build
recipe (build-gpsp.sh) and instruction-cache sync header (clear-cache.h) are next to
this file. The archive is published at no further charge alongside each release at:
https://github.com/robbyczgw-cla/pocket-ui/releases


Written offer
-------------

For at least three years from the release of this package, and for as long as spare
parts or customer support are offered for the product model, anyone can get the
complete corresponding source code of gpSP as built here, for no charge beyond the
cost of physically performing source distribution. To ask, open an issue titled
"Source request" at https://github.com/robbyczgw-cla/pocket-ui/issues and name gpSP
($SRC_ARCHIVE, sha256 $SRC_SHA).
This offer is valid for anyone who has this information.
EOF
ROOT=$(cd "$(dirname "$0")/.." && pwd)
install -m 644 "$ROOT/deploy/gpsp/clear-cache.h" "$ROOT/scripts/build-gpsp.sh" "$DEST/gpsp/"
(cd "$DEST" && find . -type f ! -name SHA256SUMS | LC_ALL=C sort | xargs sha256sum >SHA256SUMS)
check "$DEST" || die "staged files don't check out in $DEST"
