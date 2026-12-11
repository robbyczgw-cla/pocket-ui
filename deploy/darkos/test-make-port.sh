#!/bin/sh
# deploy/darkos/make-port.sh from stand-in programs: the port folder and its zip carry what a dArkOS player needs that is
# not a program, starting with the Chinese and Japanese font files in app/fonts (scripts/shipped-fonts.sh), byte for byte
# (27.11.2026: make-port.sh left them out and zh/ja fell back to English; the 0.8 kit added them after it).
#   sh deploy/darkos/test-make-port.sh
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
# A release build's own DS core folder or channel must not stand in for the stand-ins.
unset DS_CORE_DIR ARMGBA_DIR UPDATE_CHANNEL
T=$(mktemp -d "${TMPDIR:-/tmp}/darkos-port-test.XXXXXX"); T=$(cd "$T" && pwd)
trap 'rm -rf "$T"' EXIT
B=$T/bins
mkdir -p "$B/cores"
for f in pocket-ui pocket-core pocket-fb; do printf '#!/bin/sh\nexit 0\n' >"$B/$f"; chmod +x "$B/$f"; done
printf "stand-in core\n" >"$B/cores/dsperate_libretro.so"
bad=0
if ! POCKETUI_VERSION=9.9.9 sh "$ROOT/deploy/darkos/make-port.sh" "$T/out" "$B" 9.9.9 >"$T/make-port.log" 2>&1; then
  echo "FAIL make-port.sh with stand-in programs:"; tail -20 "$T/make-port.log"; exit 1
fi
A=$T/out/ports/pocket-ui/app
if sh "$ROOT/scripts/shipped-fonts.sh" --check "$A"; then echo "ok   the port folder has the shipped font files in app/fonts"
else echo "FAIL the port folder lacks the shipped font files in app/fonts"; bad=1; fi
Z=$T/out/pocket-ui-darkos-9.9.9.zip
FONTS=$(sed -n 's/^FONTS="\(.*\)"$/\1/p' "$ROOT/scripts/shipped-fonts.sh")
[ -n "$FONTS" ] || { echo "FAIL no FONTS=\"…\" line in scripts/shipped-fonts.sh to check the zip against"; exit 1; }
for f in $FONTS; do
  if python3 -I - "$Z" "pocket-ui/app/fonts/$f" "$ROOT/assets/fonts/$f" <<'PY'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as z:
    names = set(z.namelist())
    sys.exit(0 if sys.argv[2] in names and z.read(sys.argv[2]) == open(sys.argv[3], 'rb').read() else 1)
PY
  then echo "ok   the zip carries app/fonts/$f"
  else echo "FAIL the zip lacks app/fonts/$f or it differs from assets/fonts"; bad=1; fi
done
# A pocket-ui that offers armGBA (src/armgba.rs BUNDLED names cores/armgba_libretro.so) is not packed without the verified
# core, its licences and source: a stand-in core is refused, as no core at all is.
B2=$T/bins-armgba; cp -R "$B" "$B2"
printf '#!/bin/sh\n# cores/armgba_libretro.so\nexit 0\n' >"$B2/pocket-ui"
if POCKETUI_VERSION=9.9.9 sh "$ROOT/deploy/darkos/make-port.sh" "$T/out2" "$B2" 9.9.9 >"$T/make-port2.log" 2>&1; then
  echo "FAIL make-port.sh packed a pocket-ui that offers armGBA without ARMGBA_DIR"; bad=1
elif grep -q "armGBA core, source and licences required" "$T/make-port2.log"; then echo "ok   a pocket-ui that offers armGBA needs ARMGBA_DIR"
else echo "FAIL make-port.sh failed without saying armGBA is missing:"; tail -5 "$T/make-port2.log"; bad=1; fi
printf "stand-in core\n" >"$B2/cores/armgba_libretro.so"
if POCKETUI_VERSION=9.9.9 sh "$ROOT/deploy/darkos/make-port.sh" "$T/out3" "$B2" 9.9.9 >"$T/make-port3.log" 2>&1; then
  echo "FAIL make-port.sh packed an unverified armGBA"; bad=1
else echo "ok   an unverified armGBA in BINS/cores is refused"; fi
# The port's start.sh, as each board meets it (DARKOS_CHECK_ONLY: it stops after the board and screen check): the board
# it picks from `.DEVICE` or the device tree's `model` and the screen, or the reason on the failure screen. A tester's
# R36 Ultra (720x720) was refused here, as every 720x720 board was.
P=$T/out/ports/pocket-ui/app
# A sudo that refuses: a start.sh without the check-only hook must not go on as root (sudo would also drop the hooks).
mkdir -p "$T/nosudo" && printf '#!/bin/sh\nexit 1\n' >"$T/nosudo/sudo" && chmod +x "$T/nosudo/sudo"
board() { # label, .DEVICE, model, screen; prints the board start.sh picked, or "refused: <reason>"
  rm -rf "$T/run" && mkdir -p "$T/run" && : >"$T/run/fb"
  PATH="$T/nosudo:$PATH" DARKOS_CHECK_ONLY=1 DARKOS_FB="$T/run/fb" DARKOS_FB_SIZE=$4 DARKOS_DEVICE=$2 DARKOS_MODEL=$3 DARKOS_COMPATIBLE= \
    DARKOS_TTY="$T/run/tty" DARKOS_HOLD=0 DARKOS_RUN="$T/run/state" DARKOS_CORES="$T/run" sh "$P/start.sh" >/dev/null 2>&1 && rc=0 || rc=$?
  if [ $rc = 0 ]; then sed -n 's/.* board \(darkos-[a-z0-9-]*\) .*/\1/p' "$P/../logs/start.log"
  else printf 'refused: %s\n' "$(sed -n 's/.*STOP: //p' "$P/../logs/start.log")"; fi
}
expect() { # label, want, .DEVICE, model, screen
  got=$(board "$1" "$3" "$4" "$5")
  case "$got" in
    "$2"*) echo "ok   $1: $got" ;;
    *) echo "FAIL $1: wanted $2, got $got"; bad=1 ;;
  esac
}
expect "RG353M at 640x480" darkos-rg353m RG353M "Anbernic RG353M" 640x480
expect "RGB30 at 720x720" darkos-rgb30 RGB30 "" 720x720
expect "RGB30 by its model at 720x720" darkos-rgb30 "" "Powkiddy RGB30" 720x720
expect "R36 Ultra at 720x720" darkos-r36ultra "" "GR36S-MB V1.4-2025-07-30 R36 Ultra" 720x720
expect "R36 Max at 720x720" darkos-r36max "" "R36S-V12 2023-08-18 R36 MAX" 720x720
expect "R36S Plus at 720x720" darkos-r36splus RG351MP "R36S Plus-V20 2025-03-18 2551" 720x720
expect "R36 Ultra by .DEVICE alone at 720x720" darkos-r36ultra R36ULTRA "" 720x720
expect "R36S at 640x480" darkos-r36s "" "R36S-V21 2024-12-18 2551" 640x480
expect "a square R36 whose model names no model" darkos-generic-720 "" "R36S-V30 2025-11-18 2552" 720x720
expect "an unknown board at 720x720" darkos-generic-720 SOMECLONE "" 720x720
expect "an unknown board at 640x480" darkos-generic SOMECLONE "" 640x480
expect "RGB30 with a 640x480 screen" "refused: This screen is 640x480 pixels" RGB30 "" 640x480
expect "R36 Ultra with a 720x960 screen" "refused: This screen is 720x960 pixels" "" "GR36S-MB V1.4-2025-07-30 R36 Ultra" 720x960
expect "RG503 at 960x544" "refused: The RG503's 960x544 screen" RG503 "" 960x544
expect "RGB20 Pro at 1024x768" "refused: The RGB20 Pro's 1024x768 screen" RGB20PRO "" 1024x768
expect "RGB10 at 320x480" "refused: The RGB10's 320x480 screen" RGB10 "" 320x480
expect "an unknown board at 960x544" "refused: This screen is 960x544 pixels. The test version needs a 640x480 or 720x720 screen" SOMECLONE "" 960x544
exit $bad
