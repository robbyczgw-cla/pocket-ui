#!/bin/sh
# Stage the pinned ARM64 bsnes-hd (Options > Picture > Mode 7 HD on ROCKNIX, src/mode7_hd.rs) beside a release's programs,
# as gpSP and DSperate are: every ROCKNIX package and the app update carry it, so a card whose image has no bsnes-hd still
# plays Mode 7 HD (docs/user/options.md says "bundled").
#   scripts/bsnes-hd-files.sh BUILD_DIR DEST     BUILD_DIR: scripts/build-bsnes-hd.sh's OUT; DEST: the release's cores/
#   scripts/bsnes-hd-files.sh --check CORES_DIR  exit 1 unless the verified core, its licences and written source offer are there
#   scripts/bsnes-hd-files.sh --verify BUILD_DIR exit 1 unless BUILD_DIR holds the pinned build, licences and source archive
# DEST gets bsnes_hd_beta_libretro.so and bsnes-hd/ (LICENSE: GPL-3.0; LICENSE-SameBoy: MIT, its Game Boy part;
# SOURCE-OFFER.txt: written GPL source offer naming the release source archive; SOURCE.txt; the build recipe; SHA256SUMS over all of it).
# Never touches DEST/SHA256SUMS (gpSP's).
set -eu
SHA=9fe9806e71dcd3c1d25f1e0d1d14095b487d2e9b3bce2b532f4fd1e21c631ec9
COMMIT=fc26b25ea236f0f877f0265d2a2c37dfd93dfde9
SRC_ARCHIVE=bsnes_hd_beta-${COMMIT%${COMMIT#???????}}.tar.gz
SRC_SHA=0e9c21c431fde724b88658ad5a6d93be65ac8599d3c27ef2be08dab806bc2af8
die() { echo "bsnes-hd-files: $*" >&2; exit 1; }
build_ok() {
  [ -s "$1/cores/bsnes_hd_beta_libretro.so" ] \
    && file -b "$1/cores/bsnes_hd_beta_libretro.so" | grep -q 'ELF 64-bit LSB.*ARM aarch64' \
    && [ "$(sha256sum "$1/cores/bsnes_hd_beta_libretro.so" 2>/dev/null | cut -d ' ' -f1)" = "$SHA" ] \
    && [ -s "$1/licences/bsnes_hd_beta/LICENSE" ] && [ -s "$1/licences/bsnes_hd_beta/bsnes_gb/LICENSE" ] \
    && [ "$(sha256sum "$1/sources/$SRC_ARCHIVE" 2>/dev/null | cut -d ' ' -f1)" = "$SRC_SHA" ]
}
check() {
  [ "$(sha256sum "$1/bsnes_hd_beta_libretro.so" 2>/dev/null | cut -d ' ' -f1)" = "$SHA" ] \
    && [ ! -e "$1/bsnes-hd/source.tar.gz" ] \
    && [ -s "$1/bsnes-hd/LICENSE" ] && [ -s "$1/bsnes-hd/SOURCE-OFFER.txt" ] \
    && grep -q '^Written offer$' "$1/bsnes-hd/SOURCE-OFFER.txt" \
    && grep -q 'at least three years' "$1/bsnes-hd/SOURCE-OFFER.txt" \
    && grep -q "$SRC_SHA" "$1/bsnes-hd/SOURCE-OFFER.txt" \
    && (cd "$1/bsnes-hd" && sha256sum -c SHA256SUMS >/dev/null 2>&1)
}
case ${1:-} in
--check)
  [ $# -eq 2 ] || { echo 'usage: bsnes-hd-files.sh --check CORES_DIR' >&2; exit 2; }
  check "$2" || die "$2 lacks the verified bsnes-hd, its licences or its written source offer (scripts/build-bsnes-hd.sh, then --bsnes-hd BUILD_DIR)"
  exit 0 ;;
--verify)
  [ $# -eq 2 ] || { echo 'usage: bsnes-hd-files.sh --verify BUILD_DIR' >&2; exit 2; }
  build_ok "$2" || die "$2 has no verified bsnes-hd build with its licences and source (scripts/build-bsnes-hd.sh)"
  exit 0 ;;
esac
[ $# -eq 2 ] || { echo 'usage: bsnes-hd-files.sh BUILD_DIR DEST | --check CORES_DIR | --verify BUILD_DIR' >&2; exit 2; }
SRC=$1 DEST=$2
SO=$SRC/cores/bsnes_hd_beta_libretro.so
file -b "$SO" | grep -q 'ELF 64-bit LSB.*ARM aarch64' || die 'requires the ARM64 build of scripts/build-bsnes-hd.sh'
# The pin: zig 0.17.0, glibc 2.33, the commit ROCKNIX 20261001 builds; the same bytes from a fresh work folder (25.11.2026).
build_ok "$SRC" || die 'unverified core build, or its licences or source archive are missing'
ROOT=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$DEST/bsnes-hd"
rm -f "$DEST/bsnes-hd/source.tar.gz"
install -m 755 "$SO" "$DEST/bsnes_hd_beta_libretro.so"
install -m 644 "$SRC/licences/bsnes_hd_beta/LICENSE" "$DEST/bsnes-hd/LICENSE"
install -m 644 "$SRC/licences/bsnes_hd_beta/bsnes_gb/LICENSE" "$DEST/bsnes-hd/LICENSE-SameBoy"
printf '%s\n' 'bsnes-hd: https://github.com/DerKoun/bsnes-hd' "Commit: $COMMIT" \
  "GPL-3.0 (LICENSE); its Game Boy part from SameBoy, MIT (LICENSE-SameBoy). Corresponding source archive: $SRC_ARCHIVE (sha256 $SRC_SHA)." \
  'Published beside this release in pocket-ui-<version>-core-sources.tar (see SOURCE-OFFER.txt).' \
  'Build: zig 0.17.0, aarch64-linux-gnu.2.33, target=libretro build=performance openmp=false (build-bsnes-hd.sh, brick-build-cores.sh).' >"$DEST/bsnes-hd/SOURCE.txt"
cat >"$DEST/bsnes-hd/SOURCE-OFFER.txt" <<EOF
Corresponding source code for bsnes-hd (ARM64 libretro core)
============================================================

bsnes-hd is licensed under GPL-3.0 (LICENSE); its Game Boy part is from SameBoy,
MIT (LICENSE-SameBoy).
Upstream: https://github.com/DerKoun/bsnes-hd
Commit:   $COMMIT
Archive:  sources/$SRC_ARCHIVE in pocket-ui-<version>-core-sources.tar
SHA-256:  $SRC_SHA

The archive holds the complete corresponding source at the commit above; the build
recipe (build-bsnes-hd.sh, brick-build-cores.sh) is next to this file. The archive is
published at no further charge alongside each release at:
https://github.com/robbyczgw-cla/pocket-ui/releases


Written offer
-------------

For at least three years from the release of this package, and for as long as spare
parts or customer support are offered for the product model, anyone can get the
complete corresponding source code of bsnes-hd as built here, for no charge beyond
the cost of physically performing source distribution. To ask, open an issue titled
"Source request" at https://github.com/robbyczgw-cla/pocket-ui/issues and name
bsnes-hd ($SRC_ARCHIVE, sha256 $SRC_SHA).
This offer is valid for anyone who has this information.
EOF
install -m 644 "$ROOT/scripts/build-bsnes-hd.sh" "$ROOT/scripts/brick-build-cores.sh" "$DEST/bsnes-hd/"
(cd "$DEST/bsnes-hd" && { find . -type f ! -name SHA256SUMS | LC_ALL=C sort | xargs sha256sum; sha256sum ../bsnes_hd_beta_libretro.so; } >SHA256SUMS)
check "$DEST" || die "staged files don't check out in $DEST"
