#!/bin/sh
# Copies the hakuX Xbox core (the output of scripts/build-hakux-core.sh) with everything that must travel with it (GPL-3.0,
# docs/XBOX.md "Shipping the core") into DEST, as the packages carry it (hakux/ in the install zip, pocket-ui/hakux/ in the
# card seed): hakux_libretro.so, the .info of deploy/hakux/ (the one a test pins to "no save states"), SOURCE.txt, BUILD-INFO,
# our patches to the GPL source if any (patches/), the core's own licence texts (licenses/) and SHA256SUMS over all of them.
# Both scripts use this, so the SSH package and the two files for the card cannot drift.
#
#   scripts/hakux-files.sh DIR DEST
#     DIR   a hakux dir from scripts/build-hakux-core.sh (lib/libretro/hakux_libretro.so, share/licenses/hakux, BUILD-INFO;
#           a plain hakux_libretro.so and licenses/ directly in DIR work too)
#     DEST  the folder to fill (created); on the device it becomes /storage/pocket-ui/hakux
#   scripts/hakux-files.sh --check DEST
#     Verify an already-staged hakux folder (ELF core, pinned .info & SOURCE.txt, COPYING, SHA256SUMS).
#   scripts/hakux-files.sh --expected VERSION DEST
#     Print scripts/image/check*.sh storage.expected lines for DEST under ./pocket-ui/releases/VERSION/hakux.
set -eu
bad() { echo "hakux-files: $*" >&2; exit 1; }
ROOT=$(cd "$(dirname "$0")/.." && pwd)
if [ -n "${HAKUX_TEST_PIN_SHA:-}" ]; then
  PIN_SO_SHA=$HAKUX_TEST_PIN_SHA
else
  # Avoid {64} regex intervals: older mawk (e.g. image tools container's mawk 1.3.4-20200120) does not support them.
  PIN_SO_SHA=$(awk '/^Core:[ \t]+hakux_libretro\.so, sha256 [0-9a-f][0-9a-f]*/ { for (i=1; i<=NF; i++) if ($i == "sha256" && $(i+1) ~ /^[0-9a-f][0-9a-f]*$/ && length($(i+1)) == 64) { print $(i+1); exit } }' "$ROOT/deploy/hakux/SOURCE.txt")
fi
[ ${#PIN_SO_SHA} -eq 64 ] && case $PIN_SO_SHA in *[!0-9a-f]*) false ;; esac || bad "cannot read pinned hakux_libretro.so sha256 from deploy/hakux/SOURCE.txt"

if [ "${1:-}" = --check ]; then
  [ $# -eq 2 ] || { echo "usage: scripts/hakux-files.sh --check DEST" >&2; exit 2; }
  DIR=$2
  [ -d "$DIR" ] || bad "missing hakux folder $DIR"
  for f in hakux_libretro.so hakux_libretro.info SOURCE.txt licenses/COPYING SHA256SUMS; do
    [ -s "$DIR/$f" ] || bad "$DIR/$f missing or empty"
  done
  head=$(od -An -tx1 -N4 "$DIR/hakux_libretro.so" | tr -d ' \n')
  [ "$head" = 7f454c46 ] || bad "$DIR/hakux_libretro.so is not an ELF binary"
  got_sha=$(sha256sum "$DIR/hakux_libretro.so" | cut -d ' ' -f1)
  [ "$got_sha" = "$PIN_SO_SHA" ] || bad "$DIR/hakux_libretro.so sha256 $got_sha differs from pinned $PIN_SO_SHA in deploy/hakux/SOURCE.txt"
  cmp -s "$ROOT/deploy/hakux/hakux_libretro.info" "$DIR/hakux_libretro.info" || bad "$DIR/hakux_libretro.info differs from deploy/hakux/hakux_libretro.info"
  cmp -s "$ROOT/deploy/hakux/SOURCE.txt" "$DIR/SOURCE.txt" || bad "$DIR/SOURCE.txt differs from deploy/hakux/SOURCE.txt"
  (cd "$DIR" && sha256sum -c SHA256SUMS >/dev/null) || bad "$DIR/SHA256SUMS check failed"
  # No stray files outside SHA256SUMS.
  listed=$(awk '{ p = $2; sub(/^\*/, "", p); sub(/^\.\//, "", p); print p }' "$DIR/SHA256SUMS" | LC_ALL=C sort)
  actual=$(cd "$DIR" && find . -type f ! -name SHA256SUMS | sed 's#^\./##' | LC_ALL=C sort)
  [ "$listed" = "$actual" ] || bad "$DIR has files not covered by SHA256SUMS"
  exit 0
fi

if [ "${1:-}" = --expected ]; then
  [ $# -eq 3 ] || { echo "usage: scripts/hakux-files.sh --expected VERSION DEST" >&2; exit 2; }
  V=$2 DIR=$3
  [ -d "$DIR" ] || bad "missing hakux folder $DIR"
  printf '755 0:0 d ./pocket-ui/releases/%s/hakux\n' "$V"
  (cd "$DIR" && find . -mindepth 1 -type d | sed 's#^\./##' | LC_ALL=C sort) | while IFS= read -r d; do
    printf '755 0:0 d ./pocket-ui/releases/%s/hakux/%s\n' "$V" "$d"
  done
  (cd "$DIR" && find . -type f | sed 's#^\./##' | LC_ALL=C sort) | while IFS= read -r f; do
    mode=644
    [ "$f" = hakux_libretro.so ] && mode=755
    printf '%s 0:0 f ./pocket-ui/releases/%s/hakux/%s\n' "$mode" "$V" "$f"
  done
  exit 0
fi

[ $# -eq 2 ] || { echo "usage: scripts/hakux-files.sh DIR DEST" >&2; exit 2; }
HAKUX_DIR=$1
DIR=$2
mkdir -p "$DIR/licenses"
SO=$HAKUX_DIR/lib/libretro/hakux_libretro.so
[ -s "$SO" ] || SO=$HAKUX_DIR/lib/libretro/hakux-lr_libretro.so   # hakuX-lr release archives (renamed below)
[ -s "$SO" ] || SO=$HAKUX_DIR/hakux_libretro.so
[ -s "$SO" ] || bad "no hakux_libretro.so in $HAKUX_DIR"
got_sha=$(sha256sum "$SO" | cut -d ' ' -f1)
[ "$got_sha" = "$PIN_SO_SHA" ] || bad "$SO sha256 $got_sha differs from pinned $PIN_SO_SHA in deploy/hakux/SOURCE.txt"
LICS=$HAKUX_DIR/share/licenses/hakux
[ -d "$LICS" ] || LICS=$HAKUX_DIR/share/licenses/hakux-lr
[ -d "$LICS" ] || LICS=$HAKUX_DIR/licenses
[ -s "$LICS/COPYING" ] || bad "the core's licence texts are missing ($LICS/COPYING)"
install -m 755 "$SO" "$DIR/hakux_libretro.so"
install -m 644 "$ROOT/deploy/hakux/hakux_libretro.info" "$ROOT/deploy/hakux/SOURCE.txt" "$DIR/"
for P in "$ROOT"/deploy/hakux/patches/*.patch; do   # none while the core is a PR commit as it is
  [ -e "$P" ] || break
  mkdir -p "$DIR/patches" && install -m 644 "$P" "$DIR/patches/"
done
[ ! -s "$HAKUX_DIR/BUILD-INFO" ] || install -m 644 "$HAKUX_DIR/BUILD-INFO" "$DIR/"
cp -R "$LICS/." "$DIR/licenses/"   # hakuX-lr has a folder in it (dsp-jit/: the Rust crates' licences)
find "$DIR/licenses" -type d -exec chmod 755 {} + && find "$DIR/licenses" -type f -exec chmod 644 {} +
(cd "$DIR" && find . -type f ! -name SHA256SUMS | LC_ALL=C sort | xargs sha256sum >SHA256SUMS)
chmod 644 "$DIR/SHA256SUMS"
