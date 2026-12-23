#!/bin/sh
# The app package for an Allium or OnionOS card: Apps/pocket-ui mini.pak/ (launch.sh, config.json, config-example.sh,
# the program, VERSION, README.txt), the app as Allium lists it, and App/pocket-ui-mini/ (config.json, icon.png,
# full_resolution and a launch.sh that hands over to the one in Apps/), the same app in OnionOS's Apps. No boot hook, nothing else on the
# card: unzip it into the card's top folder and start "pocket-ui mini" from the Apps; delete both folders and it is gone.
#   mini/pak/make-dist.sh [--build] [BINARY]
# --build: the armv7 release first (mini/build.sh). BINARY: default the armv7 release in $CARGO_TARGET_DIR (or
# mini/target). Output: $DIST (default mini/dist): pocket-ui-mini-<version>-<commit>.zip, its .sha256, and the unpacked
# tree in $DIST/card/.
set -e
HERE="$(cd "$(dirname "$0")" && pwd)"
MINI="$(dirname "$HERE")"
TARGET="${CARGO_TARGET_DIR:-$MINI/target}"
DIST="${DIST:-$MINI/dist}"
COMMIT="$(git -C "$MINI" rev-parse --short HEAD)$(git -C "$MINI" diff --quiet HEAD -- . 2>/dev/null || echo +wip)"
if [ "$1" = --build ]; then
    shift
    (cd "$MINI" && POCKET_MINI_COMMIT="$COMMIT" CARGO_TARGET_DIR="$TARGET" ./build.sh)
fi
BIN="${1:-$TARGET/armv7-unknown-linux-gnueabihf/release/pocket-mini}"
file "$BIN" | grep -q 'ARM, EABI5' || { echo "$BIN is not an armv7 binary" >&2; exit 1; }
VER="$(grep -m1 '^version' "$MINI/Cargo.toml" | cut -d'"' -f2)"
NAME="pocket-ui-mini-$VER-$COMMIT"
STAGE="$DIST/card"
rm -rf "$STAGE"
P="$STAGE/Apps/pocket-ui mini.pak"
mkdir -p "$P/bin"
cp "$BIN" "$P/bin/pocket-mini"
# The device settings come as config-example.sh, never as config.sh: a zip unzipped over an older version keeps the
# player's own config.sh (launch.sh reads it when it is there), as an update does (update.rs).
cp "$HERE/app/config.json" "$HERE/app/launch.sh" "$HERE/config-example.sh" "$P/"
# The Allium themes Settings > Home screen turns on, one per Settings > Colours choice (mini/src/theme.rs): each
# with its stylesheet, README and pocket-ui's font (Allium looks for a theme's font in its own folder first).
for T in Cocoa Olive Famicom Light Rose Berry Lagoon Honey Firefly; do
    TH="$P/theme/pocket-ui $T"
    mkdir -p "$TH"
    cp "$HERE/theme/pocket-ui $T/stylesheet.json" "$HERE/theme/pocket-ui $T/README.txt" "$MINI/../assets/fonts/DepartureMono-Regular.otf" "$TH/"
    chmod 644 "$TH"/*
done
# EXTRA_PAK_DIR=…: more files for the app folder (a release's LICENSES.txt and SOURCE.txt).
if [ -n "${EXTRA_PAK_DIR:-}" ]; then
    cp -R "$EXTRA_PAK_DIR"/. "$P/"
fi
chmod 755 "$P/bin/pocket-mini" "$P/launch.sh"
chmod 644 "$P/config.json" "$P/config-example.sh"
# OnionOS's Apps: its own small folder (no space in the name: OnionOS's start line does not quote it), no second program.
O="$STAGE/App/pocket-ui-mini"
mkdir -p "$O"
cp "$HERE/onion/config.json" "$HERE/onion/launch.sh" "$HERE/onion/icon.png" "$O/"
# full_resolution: on a 752 x 560 panel (the Mini v4) OnionOS runs at 640 x 480 and switches to the panel's own size
# only for a program whose folder has this file (runtime.sh, get_full_resolution_path); without it the shelf would be
# drawn at 640 x 480 and stretched. Empty; other screens ignore it.
: >"$O/full_resolution"
chmod 755 "$O/launch.sh"
chmod 644 "$O/config.json" "$O/icon.png" "$O/full_resolution"
{
    echo "$VER $COMMIT $(date -u '+%Y-%m-%dT%H:%MZ')"
    echo "md5 $(md5sum "$BIN" | cut -d' ' -f1) bytes $(wc -c <"$BIN")"
} >"$P/VERSION"
cat >"$P/README.txt" <<TXT
pocket-ui mini $VER ($COMMIT) for Allium (Miyoo Mini Flip, Mini Plus, Mini v4) and OnionOS (Mini Plus, Mini v4).

TXT
cat "$HERE/app/README.txt" >>"$P/README.txt"
chmod 644 "$P/VERSION" "$P/README.txt"
rm -f "$DIST/$NAME.zip"
(cd "$STAGE" && python3 - "$DIST/$NAME.zip" <<'PY'
import os, sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w", zipfile.ZIP_DEFLATED) as z:
    for root, dirs, files in os.walk("."):
        dirs.sort()
        for f in sorted(files):
            p = os.path.join(root, f)
            i = zipfile.ZipInfo.from_file(p, p[2:])
            # Unix permissions in the zip (rwx for the script and the program); FAT ignores them.
            with open(p, "rb") as fh:
                z.writestr(i, fh.read(), zipfile.ZIP_DEFLATED)
PY
)
(cd "$DIST" && sha256sum "$NAME.zip" >"$NAME.zip.sha256" && cp -f "$NAME.zip" pocket-ui-mini-latest.zip)
echo "$DIST/$NAME.zip"
python3 -m zipfile -l "$DIST/$NAME.zip"
