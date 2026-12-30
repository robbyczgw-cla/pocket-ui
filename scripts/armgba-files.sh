#!/bin/sh
# Stage the pinned ARM64 arqGBA (GBA, Game Boy and Game Boy Color, src/armgba.rs) beside a release's programs, as gpSP,
# DSperate and bsnes-hd are: every ROCKNIX package, image and app update carry it, so pocket-ui can offer it on any card.
#   scripts/armgba-files.sh BUILD_DIR DEST     BUILD_DIR: scripts/build-armgba.sh's OUT; DEST: the release's cores/
#   scripts/armgba-files.sh --check CORES_DIR  exit 1 unless the verified core, its licences and its source are there
#   scripts/armgba-files.sh --verify BUILD_DIR exit 1 unless BUILD_DIR holds the pinned build (a core kit for the Brick's card)
#   scripts/armgba-files.sh --expected VERSION CORES_DIR   the image check's expected STORAGE lines for a staged arqGBA
# DEST gets armgba_libretro.so and armgba/ (LICENSE: GPL-2.0-or-later; LICENSE-MPL-2.0: its mGBA-derived parts; LICENSE-SameBoy
# and LICENSE-SameDuck: MIT/Expat parts; LICENSE-Arqulators and LICENSE-Arqulators-*: the Arqulators library built into it and its
# parts; NOTICES-libretro-common.txt: the notices of the libretro-common files in it; LICENSE-zlib: the zlib linked in;
# SOURCE-OFFER.txt: written GPL source offer naming the corresponding source archive published on the release page; SOURCE.txt;
# the build recipe; SHA256SUMS over all of it). The core's id and file names stay armgba: arqGBA was called armGBA before.
# Never touches DEST/SHA256SUMS (gpSP's).
set -eu
SHA=1a1b3cf8c411dd91511ce1205c93985a2aee0b19b8973a0923a1af1a483f09b0
COMMIT=06ce1ec11cfb9dccd05b7ca287f622b181f3310a
ARQULATORS=ff0bf482daabb1fe4439c324e0b5d67ee6b1a89b
ZLIB=51b7f2abdade71cd9bb0e7a373ef2610ec6f9daf
SRC_ARCHIVE=armgba-${COMMIT%${COMMIT#???????}}.tar.gz
# The corresponding source (arqGBA, Arqulators and zlib), the same bytes from both builds: pinned apart from any manifest.
SRC_SHA=9794db45ee21c7137c318363eb2ce6bd7db28fa1ed2c080fce751b6d5967f7f1
# Every file a staged armgba/ must have; SHA256SUMS alone only covers what was supplied.
NEED='LICENSE LICENSE-MPL-2.0 LICENSE-SameBoy LICENSE-SameDuck LICENSE-Arqulators LICENSE-Arqulators-BSD-3-Clause-MAME
LICENSE-Arqulators-BSD-3-Clause-SGSR LICENSE-Arqulators-BSD-3-Clause-ymfm LICENSE-Arqulators-ISC-ares LICENSE-Arqulators-MIT-emu2413
LICENSE-Arqulators-OFL-1.1 LICENSE-Arqulators-SameBoy NOTICES-libretro-common.txt LICENSE-zlib SOURCE.txt SOURCE-OFFER.txt
build-armgba.sh brick-build-cores.sh brick-clear-cache.h brick-core-source.py brick-inline-notices.py'
# Arqulators' LICENSES/, by name: a text missing from a build is an error, not a shorter list.
ARQ_LICENCES='BSD-3-Clause-MAME BSD-3-Clause-SGSR BSD-3-Clause-ymfm ISC-ares MIT-emu2413 OFL-1.1 SameBoy'
# The libretro-common files in the pinned Arqulators carry this many different notices.
NOTICES=41
notices_ok() { [ "$(grep -c '^arqulators/deps/libretro-common/' "$1" 2>/dev/null)" = "$NOTICES" ]; }
die() { echo "armgba-files: $*" >&2; exit 1; }
check() {
  [ "$(sha256sum "$1/armgba_libretro.so" 2>/dev/null | cut -d ' ' -f1)" = "$SHA" ] || return 1
  [ ! -e "$1/armgba/source.tar.gz" ] || return 1
  for f in $NEED; do [ -s "$1/armgba/$f" ] || return 1; done
  notices_ok "$1/armgba/NOTICES-libretro-common.txt" || return 1
  grep -q '^Written offer$' "$1/armgba/SOURCE-OFFER.txt" \
    && grep -q 'at least three years' "$1/armgba/SOURCE-OFFER.txt" \
    && grep -q "$SRC_SHA" "$1/armgba/SOURCE-OFFER.txt" \
    && (cd "$1/armgba" && sha256sum -c SHA256SUMS >/dev/null 2>&1)
}
build_ok() {
  for l in $ARQ_LICENCES; do [ -s "$1/licences/armgba/arqulators/LICENSES/$l.txt" ] || return 1; done
  [ "$(sha256sum "$1/cores/armgba_libretro.so" 2>/dev/null | cut -d ' ' -f1)" = "$SHA" ] \
    && [ -s "$1/licences/armgba/LICENSE" ] && [ -s "$1/licences/armgba/LICENSES/MPL-2.0.txt" ] \
    && [ -s "$1/licences/armgba/LICENSES/SameBoy.txt" ] && [ -s "$1/licences/armgba/zlib/LICENSE" ] \
    && [ -s "$1/licences/armgba/libretro_megaduck/LICENSE" ] && [ -s "$1/licences/armgba/arqulators/LICENSE" ] \
    && notices_ok "$1/licences/armgba/arqulators/INLINE-NOTICES.txt" \
    && [ "$(sha256sum "$1/sources/armgba-${COMMIT%${COMMIT#???????}}.tar.gz" 2>/dev/null | cut -d ' ' -f1)" = "$SRC_SHA" ]
}
case ${1:-} in
--check)
  [ $# -eq 2 ] || { echo 'usage: armgba-files.sh --check CORES_DIR' >&2; exit 2; }
  check "$2" || die "$2 lacks the verified arqGBA, its licences or its source (scripts/build-armgba.sh, then --armgba BUILD_DIR)"
  exit 0 ;;
--expected)
  # The image checks' expected STORAGE lines for a staged arqGBA (scripts/image/check.sh, check-h700.sh): cores/, the core, its folder, SHA256SUMS
  # and exactly the files SHA256SUMS names in that folder ("./NAME"; "../armgba_libretro.so" is the core). An extra file that
  # SHA256SUMS does not name is then a difference in the list; --check proves the named ones.
  [ $# -eq 3 ] || { echo 'usage: armgba-files.sh --expected VERSION CORES_DIR' >&2; exit 2; }
  [ -f "$3/armgba/SHA256SUMS" ] || die "$3/armgba/SHA256SUMS missing"
  P=./pocket-ui/releases/$2/cores
  # cores/ itself too: on a card where arqGBA is the only bundled core no other list names it (the checks sort -u the list).
  printf '755 0:0 d %s\n755 0:0 f %s/armgba_libretro.so\n755 0:0 d %s/armgba\n644 0:0 f %s/armgba/SHA256SUMS\n' "$P" "$P" "$P" "$P"
  awk -v p="$P" '{ n = $2; sub(/^\*/, "", n); sub(/^\.\//, "", n) } n !~ /\// { print "644 0:0 f " p "/armgba/" n }' "$3/armgba/SHA256SUMS"
  exit 0 ;;
--verify)
  [ $# -eq 2 ] || { echo 'usage: armgba-files.sh --verify BUILD_DIR' >&2; exit 2; }
  build_ok "$2" || die "$2 has no verified arqGBA build with its licences and source (scripts/build-armgba.sh)"
  exit 0 ;;
esac
[ $# -eq 2 ] || { echo 'usage: armgba-files.sh BUILD_DIR DEST | --check CORES_DIR | --verify BUILD_DIR | --expected VERSION CORES_DIR' >&2; exit 2; }
SRC=$1 DEST=$2
SO=$SRC/cores/armgba_libretro.so
file -b "$SO" | grep -q 'ELF 64-bit LSB.*ARM aarch64' || die 'requires the ARM64 build of scripts/build-armgba.sh'
# The pin: zig 0.17.0, glibc 2.17, arqGBA v2.6.1 with Arqulators and zlib 1.3.1; the same bytes from two fresh work folders.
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
install -m 644 "$L/libretro_megaduck/LICENSE" "$DEST/armgba/LICENSE-SameDuck"
install -m 644 "$L/arqulators/LICENSE" "$DEST/armgba/LICENSE-Arqulators"
for l in $ARQ_LICENCES; do install -m 644 "$L/arqulators/LICENSES/$l.txt" "$DEST/armgba/LICENSE-Arqulators-$l"; done
install -m 644 "$L/arqulators/INLINE-NOTICES.txt" "$DEST/armgba/NOTICES-libretro-common.txt"
printf '%s\n' 'arqGBA (formerly armGBA) by Magnominus: https://github.com/Arqulation/arqGBA' "Commit: $COMMIT (v2.6.1)" \
  'GPL-2.0-or-later (LICENSE). Parts from mGBA by Jeffrey Pfau and contributors, MPL-2.0 (LICENSE-MPL-2.0); parts from SameBoy by' \
  'Lior Halphon, MIT (LICENSE-SameBoy); the Mega Duck laptop parts from Super Junior SameDuck by bbbbbr, Expat (LICENSE-SameDuck).' \
  "Built in: Arqulators, https://github.com/Arqulation/Arqulators commit $ARQULATORS, GPL-2.0-or-later (LICENSE-Arqulators);" \
  'the licences of its parts are the LICENSE-Arqulators-* files, those of its libretro-common files NOTICES-libretro-common.txt.' \
  "Linked in: zlib 1.3.1 by Jean-loup Gailly and Mark Adler, https://github.com/madler/zlib commit $ZLIB (LICENSE-zlib)." \
  "Corresponding source of all three (in the arqulators/ and zlib/ folders): $SRC_ARCHIVE (sha256 $SRC_SHA)." \
  'Published beside this release in pocket-ui-<version>-core-sources.tar (see SOURCE-OFFER.txt).' \
  'Build: zig 0.17.0, aarch64-linux-gnu.2.17, CMake Release, -DARQ_GBA_JIT=ON -DARQ_GBA_SDL=OFF, target arq_gba_libretro, the instruction' \
  'cache synchronized by brick-clear-cache.h (build-armgba.sh, brick-build-cores.sh).' >"$DEST/armgba/SOURCE.txt"
cat >"$DEST/armgba/SOURCE-OFFER.txt" <<EOF
Corresponding source code for arqGBA (ARM64 libretro core)
==========================================================

arqGBA is licensed under GPL-2.0-or-later (LICENSE), with MPL-2.0 (LICENSE-MPL-2.0),
MIT/Expat (LICENSE-SameBoy, LICENSE-SameDuck) and zlib (LICENSE-zlib) components.
It contains Arqulators, GPL-2.0-or-later (LICENSE-Arqulators) with BSD-3-Clause, ISC,
MIT and OFL-1.1 components (LICENSE-Arqulators-*, NOTICES-libretro-common.txt).
Upstream: https://github.com/Arqulation/arqGBA
Commit:   $COMMIT (v2.6.1)
          Arqulators $ARQULATORS
          zlib $ZLIB
Archive:  sources/$SRC_ARCHIVE in pocket-ui-<version>-core-sources.tar
SHA-256:  $SRC_SHA

The archive holds the complete corresponding source of arqGBA, Arqulators and zlib; the build
recipe and cache-sync header are next to this file. The archive is published at no
further charge alongside each release at:
https://github.com/robbyczgw-cla/pocket-ui/releases


Written offer
-------------

For at least three years from the release of this package, and for as long as spare
parts or customer support are offered for the product model, anyone can get the
complete corresponding source code of arqGBA, Arqulators and zlib as built here, for
no charge beyond the cost of physically performing source distribution. To ask, open
an issue titled "Source request" at https://github.com/robbyczgw-cla/pocket-ui/issues
and name arqGBA ($SRC_ARCHIVE, sha256 $SRC_SHA).
This offer is valid for anyone who has this information.
EOF
install -m 644 "$ROOT/scripts/build-armgba.sh" "$ROOT/scripts/brick-build-cores.sh" "$ROOT/scripts/brick-clear-cache.h" \
  "$ROOT/scripts/brick-core-source.py" "$ROOT/scripts/brick-inline-notices.py" "$DEST/armgba/"
(cd "$DEST/armgba" && { find . -type f ! -name SHA256SUMS | LC_ALL=C sort | xargs sha256sum; sha256sum ../armgba_libretro.so; } >SHA256SUMS)
check "$DEST" || die "staged files don't check out in $DEST"
