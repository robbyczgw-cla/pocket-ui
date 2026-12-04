#!/bin/sh
# Tests for the early picture (docs/BOOT-SPLASH.md, "The early picture"): deploy/image/early-splash/early_splash.c built for
# this computer with a file as the frame buffer, against the art in deploy/image/early-splash/art, and post-flash.sh's part
# of it under bash (/bin/sh on ROCKNIX cards), dash and BusyBox sh, with a stand-in program.
#   sh deploy/image/test-early-splash.sh
# Needs cc and python3; the freestanding aarch64 build (pinned, deploy/image/early-splash/build.sh) only where
# aarch64-linux-gnu-gcc 13.3 is (else it says so and checks the pin only).
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
E=$HERE/early-splash
W=$(mktemp -d "${TMPDIR:-/tmp}/early-splash-test.XXXXXX")
trap 'rm -rf "$W"' EXIT
fails=0
check() {
  if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; fails=$((fails + 1)); fi
}

echo "== the program (host build, a file as the frame buffer)"
cc -DSPLASH_HOST_TEST -Wall -Wextra -Werror -O2 -o "$W/es" "$E/early_splash.c" || { echo "FAIL cannot build"; exit 1; }
# fb OUT XRES YRES LINE BPP ROTATE XOFF YOFF [--note] DIR ROOT
fb() { "$W/es" "$@"; }
# The picture drawn back into a 0RGB array of the logical screen, compared with the art: python reads both.
cat >"$W/cmp.py" <<'PY'
import struct, sys
def art(path):
    b = open(path, 'rb').read()
    assert b[:8] == b'PUSPLSH1'
    rw, rh, x, y, w, h = struct.unpack('<6H', b[8:20])
    n, = struct.unpack('<I', b[20:24])
    px = []
    for i in range(24, 24 + n, 4):
        px += [b[i+1] << 16 | b[i+2] << 8 | b[i+3]] * b[i]
    return rw, rh, x, y, w, h, px
# raw XRES YRES LINE BPP ROTATE XOFF YOFF  art...  [--clear-outside]: every logical pixel = the art's (black elsewhere)
raw, xres, yres, line, bpp, rot, xoff, yoff = sys.argv[1], *map(int, sys.argv[2:9])
arts = sys.argv[9:]
data = open(raw, 'rb').read()
lw, lh = (yres, xres) if rot in (1, 3) else (xres, yres)
want = {}
for a in arts:
    rw, rh, x, y, w, h, px = art(a)
    if (lw, lh) != (rw, rh):
        x, y = (lw - w) // 2, (lh - h) // 2
    for j in range(h):
        for i in range(w):
            want[(x + i, y + j)] = px[j * w + i]
bytes_ = bpp // 8
bad = 0
for py in range(yres):
    for px_ in range(xres):
        if rot == 1: lx, ly = py, xres - 1 - px_
        elif rot == 2: lx, ly = xres - 1 - px_, yres - 1 - py
        elif rot == 3: lx, ly = yres - 1 - py, px_
        else: lx, ly = px_, py
        o = (yoff + py) * line + (xoff + px_) * bytes_
        v = int.from_bytes(data[o:o + bytes_], 'little')
        rgb = want.get((lx, ly), 0)
        if bpp == 16:
            exp = ((rgb >> 19) & 31) << 11 | ((rgb >> 10) & 63) << 5 | ((rgb >> 3) & 31)
        else:
            exp = rgb
        if v != exp:
            bad += 1
print(bad)
PY
pic() { # name xres yres line bpp rotate xoff yoff dir root art... : draws and compares
  name=$1; shift
  out=$W/fb-$name.raw
  head -c $(( $3 * ($2 + $7) + 64 )) /dev/zero | tr '\000' '\377' >"$out" # a lit screen: the program must clear it
  fb "$out" "$1" "$2" "$3" "$4" "$5" "$6" "$7" "$8" "$9" >/dev/null 2>&1 || { echo "draw failed"; return 1; }
  xr=$1 yr=$2 ln=$3 bp=$4 ro=$5 xo=$6 yo=$7
  shift 9
  [ "$(python3 -I "$W/cmp.py" "$out" "$xr" "$yr" "$ln" "$bp" "$ro" "$xo" "$yo" "$@")" = 0 ]
}
A=$E/art
mkdir -p "$W/plus" "$W/root/sys/firmware/devicetree/base"
cp "$A/rg35xx-plus.rle" "$W/plus/card.rle"
cp "$A/note-640x480.rle" "$W/plus"
check "RG35XX Plus, 640x480 XRGB: black with the card's art at its place" "pic plus 640 480 2560 32 0 0 0 '$W/plus' '$W/root' '$A/rg35xx-plus.rle'"
check "rows longer than the picture (stride 2816)" "pic stride 640 480 2816 32 0 0 0 '$W/plus' '$W/root' '$A/rg35xx-plus.rle'"
check "16 bit RGB565" "pic rgb565 640 480 1280 16 0 0 0 '$W/plus' '$W/root' '$A/rg35xx-plus.rle'"
check "a page further down (yoffset 480: double buffering)" "pic page 640 480 2560 32 0 0 480 '$W/plus' '$W/root' '$A/rg35xx-plus.rle'"
for r in 1 2 3; do
  if [ $r = 2 ]; then g="640 480 2560"; else g="480 640 1920"; fi
  check "turned by fbcon rotate $r" "pic rot$r $g 32 $r 0 0 '$W/plus' '$W/root' '$A/rg35xx-plus.rle'"
done
check "another screen size: the art in the middle (1024x768)" "pic middle 1024 768 4096 32 0 0 0 '$W/plus' '$W/root' '$A/rg35xx-plus.rle'"
# The first start's line over the picture: only its own rectangle is written.
draw_note() { # name xres yres line rotate
  out=$W/fb-$1.raw
  rm -f "$out"
  fb "$out" "$2" "$3" "$4" 32 "$5" 0 0 "$W/plus" "$W/root" >/dev/null 2>&1 && fb "$out" "$2" "$3" "$4" 32 "$5" 0 0 --note "$W/plus" "$W/root" >/dev/null 2>&1 &&
    [ "$(python3 -I "$W/cmp.py" "$out" "$2" "$3" "$4" 32 "$5" 0 0 "$A/rg35xx-plus.rle" "$A/note-640x480.rle")" = 0 ]
}
check "first start: the note over the picture, the picture kept" "draw_note note 640 480 2560 0"
check "first start, turned (rotate 1)" "draw_note noterot 480 640 1920 1"
rm -f "$W/fb-x.raw"
check "no note for this size: nothing drawn, exit 1" "! fb '$W/fb-x.raw' 800 480 3200 32 0 0 0 --note '$W/plus' '$W/root' 2>/dev/null"

echo "== a card for several handhelds (the RK3566 card): picked by the device tree"
mkdir -p "$W/rk"
cp "$A"/rg353*.rle "$A"/rgb30.rle "$A"/rg503.rle "$A"/miniloong.rle "$W/rk/"
cp "$A/plain.rle" "$W/rk/card.rle"
cp "$A/index-rk3566" "$W/rk/index"
dt() { printf '%s\0' "$1" >"$W/root/sys/firmware/devicetree/base/model"; shift; : >"$W/root/sys/firmware/devicetree/base/compatible"; for c in "$@"; do printf '%s\0' "$c" >>"$W/root/sys/firmware/devicetree/base/compatible"; done; }
dt "Anbernic RG353V" anbernic,rg353v rockchip,rk3566
check "RG353V by its model" "pic rk1 640 480 2560 32 0 0 0 '$W/rk' '$W/root' '$A/rg353v.rle'"
dt "Anbernic RG353M" anbernic,rg353p rockchip,rk3566
check "RG353M: the model wins over the RG353P's tree" "pic rk2 640 480 2560 32 0 0 0 '$W/rk' '$W/root' '$A/rg353m.rle'"
dt "Something" powkiddy,rgb30 rockchip,rk3566
check "RGB30 by compatible (720x720)" "pic rk3 720 720 2880 32 0 0 0 '$W/rk' '$W/root' '$A/rgb30.rle'"
dt "MINILOONG Pocket1" powkiddy,x55 rockchip,rk3566
check "MiniLoong by its tree's model, turned 960x720 (fbcon 3)" "pic rk4 720 960 2880 32 3 0 0 '$W/rk' '$W/root' '$A/miniloong.rle'"
dt "Unknown Handheld" vendor,unknown rockchip,rk3566
check "an unknown handheld: the picture without a line" "pic rk5 640 480 2560 32 0 0 0 '$W/rk' '$W/root' '$A/plain.rle'"
rm -f "$W/root/sys/firmware/devicetree/base/model" "$W/root/sys/firmware/devicetree/base/compatible"
check "no device tree: the picture without a line" "pic rk6 640 480 2560 32 0 0 0 '$W/rk' '$W/root' '$A/plain.rle'"

echo "== the RG Rotate's swivel: turned like sway (lid-rotate's default transform_closed 90 = fbcon 1), as U-Boot's picture"
rot() { [ "$("$W/es" --rotate "$1" "$2" "$3")" = "$4" ]; }
mkdir -p "$W/rot/sys/firmware/devicetree/base" "$W/flip/sys/firmware/devicetree/base"
printf 'Anbernic RG Rotate\0' >"$W/rot/sys/firmware/devicetree/base/model"
printf 'Anbernic RG DS\0' >"$W/flip/sys/firmware/devicetree/base/model"
check "Rotate, swivel turned: fbcon 1" "rot '$W/rot' 0 1 1"
check "Rotate, swivel open: as the panel" "rot '$W/rot' 0 0 0"
check "Rotate, no lid switch found: as before" "rot '$W/rot' 0 -1 0"
check "Rotate with a set fbcon/rotate: fbcon's" "rot '$W/rot' 3 1 3"
check "another handheld's lid (a clamshell): never turned" "rot '$W/flip' 0 1 0"
check "no device tree: never turned" "rot '$W/none' 0 1 0"
check "turned Rotate draws the art turned (fbcon 1, 720x720)" "pic rotsw 720 720 2880 32 \$(\"$W/es\" --rotate '$W/rot' 0 1) 0 0 '$W/rk' '$W/root' '$A/plain.rle'"

check "the note's turn from the picture's run: one digit 0-3" "[ \"\$(\"$W/es\" --turn-arg 1)\" = 1 ] && [ \"\$(\"$W/es\" --turn-arg 0)\" = 0 ]"
check "anything else: the note finds the turn itself" "[ \"\$(\"$W/es\" --turn-arg 4)\" = -1 ] && [ \"\$(\"$W/es\" --turn-arg 12)\" = -1 ] && [ \"\$(\"$W/es\" --turn-arg x)\" = -1 ]"

echo "== damaged art: nothing drawn, exit 1"
mkdir -p "$W/bad"
head -c 100 "$A/rg35xx-plus.rle" >"$W/bad/card.rle"
check "cut short" "! fb '$W/fb-bad.raw' 640 480 2560 32 0 0 0 '$W/bad' '$W/root' 2>/dev/null"
printf 'NOTMAGIC0000000000000000' >"$W/bad/card.rle"
check "not art" "! fb '$W/fb-bad.raw' 640 480 2560 32 0 0 0 '$W/bad' '$W/root' 2>/dev/null"
rm -f "$W/bad/card.rle"
check "missing" "! fb '$W/fb-bad.raw' 640 480 2560 32 0 0 0 '$W/bad' '$W/root' 2>/dev/null"
python3 -I - "$A/rg35xx-plus.rle" "$W/bad/card.rle" <<'PY'
import struct, sys
b = bytearray(open(sys.argv[1], 'rb').read())
x, y, w, h = struct.unpack('<4H', b[12:20])
b[12:14] = struct.pack('<H', 640 - w + 1)  # one pixel past its screen's right edge
open(sys.argv[2], 'wb').write(b)
PY
check "art placed off its own screen (a damaged header): refused, not drawn" "! fb '$W/fb-bad.raw' 640 480 2560 32 0 0 0 '$W/bad' '$W/root' 2>/dev/null"
# 24 bit with padded rows and a page beside the visible one: every byte outside the visible pixels keeps its value.
sentinel() {
  out=$W/fb-sent.raw
  head -c $((2048 * 480 + 64)) /dev/zero | tr '\000' '\252' >"$out"
  fb "$out" 640 480 2048 24 0 0 0 "$W/plus" "$W/root" >/dev/null 2>&1 &&
    python3 -I -c '
import sys
d = open(sys.argv[1], "rb").read()
bad = sum(1 for r in range(480) for i in range(r * 2048 + 1920, r * 2048 + 2048) if d[i] != 0xAA) + sum(1 for i in range(2048 * 480, len(d)) if d[i] != 0xAA)
sys.exit(1 if bad else 0)' "$out" && [ "$(python3 -I "$W/cmp.py" "$out" 640 480 2048 24 0 0 0 "$A/rg35xx-plus.rle")" = 0 ]
}
check "24 bit, rows of 2048 bytes: the picture drawn, nothing written past the visible pixels" sentinel
check "a frame buffer it cannot write (8 bit)" "! fb '$W/fb-bad.raw' 640 480 640 8 0 0 0 '$W/plus' '$W/root' 2>/dev/null"

echo "== the freestanding aarch64 build"
check "pinned binary is the one build.sh makes from this source" "sh '$E/build.sh' --check"
if [ "$(uname -m)" = aarch64 ]; then
  # It runs at all (an ELF without a C library): no console here, so the picture ends at once with 1; bad arguments 2.
  "$E/pocket-splash-early" "$W/plus" >/dev/null 2>&1; r1=$?
  "$E/pocket-splash-early" >/dev/null 2>&1; r2=$?
  "$E/pocket-splash-early" --note >/dev/null 2>&1; r3=$?
  check "runs on aarch64: no console/frame buffer -> 1, no or bad arguments -> 2 ($r1 $r2 $r3)" "[ $r1 = 1 ] && [ $r2 = 2 ] && [ $r3 = 2 ]"
else
  echo "skip running the aarch64 program (this is $(uname -m))"
fi

echo "== the image kit's files per card (scripts/image/early-splash.sh)"
kit_card() { # FAMILY MODEL: installs, then checks the card's art and the program
  rm -rf "$W/kit"
  (REPO=$ROOT; . "$ROOT/scripts/image/early-splash.sh"; early_splash_install "$1" "$2" "$W/kit") >/dev/null 2>&1 || return 1
  key=$(REPO=$ROOT; . "$ROOT/scripts/image/early-splash.sh"; early_splash_key "$1" "$2")
  [ -x "$W/kit/pocket-splash-early" ] && cmp -s "$W/kit/pocket-splash-early" "$E/pocket-splash-early" || return 1
  [ -f "$W/kit/note-640x480.rle" ] || return 1
  if [ "$key" = generic ]; then
    cmp -s "$W/kit/card.rle" "$A/plain.rle" && [ -f "$W/kit/index" ] && [ -f "$W/kit/rg353v.rle" ]
  else
    cmp -s "$W/kit/card.rle" "$A/$key.rle" && [ ! -e "$W/kit/index" ]
  fi
}
n=0; bad=
while read -r fam model key; do
  case $fam in '' | '#'*) continue ;; esac
  n=$((n + 1))
  kit_card "$fam" "$model" || bad="$bad $fam/$model"
done <"$E/cards.txt"
check "every card of cards.txt ($n): the program and its art" "[ -z '$bad' ] && [ $n -gt 25 ]"
[ -z "$bad" ] || echo "     failed:$bad"
check "a model without a line is refused" "! kit_card H700 no-such-model"
cp "$E/pocket-splash-early" "$W/pin-copy"
check "the program's pin is checked" "(REPO=$W/fakerepo; mkdir -p $W/fakerepo/deploy/image/early-splash/art; cp -r $E/cards.txt $E/build.sh $E/art $W/fakerepo/deploy/image/early-splash/ 2>/dev/null; printf x >$W/fakerepo/deploy/image/early-splash/pocket-splash-early; . $ROOT/scripts/image/early-splash.sh; ! early_splash_install H700 rg35xx-plus $W/kit2 2>/dev/null)"

echo "== post-flash.sh under bash, dash and BusyBox sh"
# The hook as init runs it, with a stand-in pocket-splash-early that logs its calls (FAIL_DRAW=1: the draw fails, no frame
# buffer yet as on the SM8250) and a stand-in BusyBox for poweroff. EARLY_SPLASH_ROOT=<a card's unpacked initramfs> (root only)
# runs the BusyBox lane inside it with chroot: the initramfs's own BusyBox and applets, exactly as on the card (its ash has no
# `command` builtin, for one). Else this computer's busybox.
hook() { # shell scenario: prints the log
  sh_=$1; scen=$2
  if [ "$sh_" = busybox ] && [ -n "${EARLY_SPLASH_ROOT:-}" ]; then
    Hh=$EARLY_SPLASH_ROOT/tmp/es-hook; Hs=/tmp/es-hook; run="chroot $EARLY_SPLASH_ROOT /usr/bin/busybox sh"
  else
    Hh=$W/h; Hs=$W/h; run=$sh_; [ "$sh_" = busybox ] && run="busybox sh"
  fi
  rm -rf "$Hh"; mkdir -p "$Hh/flash/pocket-ui-splash" "$Hh/run" "$Hh/storage"
  # TURN: the turn the picture is drawn with, printed as the real program does (the note gets it passed on).
  printf '#!/bin/sh\necho "early $*" >>%s/log\n[ "$1" = --text ] && { [ -n "%s" ] && exec sleep 20; exit 0; }\n[ -n "%s" ] && exec sleep 20\n[ -n "%s" ] && exit 1\n[ "$1" != --note ] && [ -n "%s" ] && echo %s\nexit 0\n' "$Hs" "${STALL_TEXT:-}" "${STALL:-}" "${FAIL_DRAW:-}" "${TURN:-}" "${TURN:-}" >"$Hh/flash/pocket-ui-splash/pocket-splash-early"
  printf '#!/bin/sh\necho "busybox-$1" >>%s/log\n' "$Hs" >"$Hh/busybox"
  chmod 755 "$Hh/flash/pocket-ui-splash/pocket-splash-early" "$Hh/busybox"
  cp "$HERE/post-flash.sh" "$Hh/flash/"
  case $scen in
    configured | error | poweroff) : >"$Hh/storage/.configured" ;;
    update) : >"$Hh/storage/.configured"; mkdir -p "$Hh/storage/.update"; : >"$Hh/storage/.update/ROCKNIX.tar"; : >"$Hh/storage/.update/.pocket-ui-approved" ;;
    approved-only) : >"$Hh/storage/.configured"; mkdir -p "$Hh/storage/.update"; : >"$Hh/storage/.update/.pocket-ui-approved"; : >"$Hh/storage/.update/ROCKNIX.tar.refused"; : >"$Hh/storage/.update/KERNEL" ;;
    pair) : >"$Hh/storage/.configured"; mkdir -p "$Hh/storage/.update"; : >"$Hh/storage/.update/KERNEL"; : >"$Hh/storage/.update/SYSTEM" ;;
    leftover) : >"$Hh/storage/.configured"; mkdir -p "$Hh/storage/.update/.tmp" ;;
    nomarker) : >"$Hh/storage/.configured"; rm -rf "$Hh/run"; : >"$Hh/run" ;; # /run is a file: the marker cannot be written
    moved | stall) : >"$Hh/storage/.configured" ;;
    nofolder) rm -rf "$Hh/flash/pocket-ui-splash" ;;
  esac
  $run -c "
    PU_FLASH=$Hs/flash PU_RUN=$Hs/run PU_STORAGE=$Hs/storage PU_BUSYBOX=$Hs/busybox PU_SYSROOT=$Hs/sysroot
    showcursor() { :; }; setsid() { echo shell >>$Hs/log; }
    BOOT_STEP=mount_flash
    . $Hs/flash/post-flash.sh
    load_splash >/dev/null 2>&1
    case $scen in
      error) debug_shell >/dev/null 2>&1 ;;
      moved) mkdir -p $Hs/sysroot$Hs; mv $Hs/flash $Hs/sysroot$Hs/flash; debug_shell >/dev/null 2>&1 ;;
      poweroff) sleep() { if [ \"\$1\" = 3 ]; then echo \"sleep 3\" >>$Hs/log; else /bin/sleep \"\$1\"; fi; }; poweroff ;;
    esac
    [ -f $Hs/run/pocket-splash-early ] && echo marker >>$Hs/log
    echo end >>$Hs/log
    exit 0
  " >/dev/null 2>&1
  cat "$Hh/log" 2>/dev/null | tr '\n' '|' | sed "s#$Hs/flash/pocket-ui-splash#DIR#g"
}
expect_hook() { # name scenario want [fail_draw]
  got=$(FAIL_DRAW=${4:-} hook "$s" "$2")
  if [ "$got" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1"; echo "     got:  $got"; echo "     want: $3"; fails=$((fails + 1)); fi
}
for s in bash dash busybox; do
  if [ $s = busybox ] && [ -n "${EARLY_SPLASH_ROOT:-}" ]; then
    echo "-- busybox: the card's initramfs ($(chroot "$EARLY_SPLASH_ROOT" /usr/bin/busybox 2>&1 | head -n 1))"
    # Its ash runs applets through /proc/self/exe (FEATURE_SH_STANDALONE), and a container may not mount /proc in the copy:
    # links to busybox in its /usr/bin do the same here (this changes the copy given, never a card).
    for a in $(chroot "$EARLY_SPLASH_ROOT" /usr/bin/busybox --list); do
      [ -e "$EARLY_SPLASH_ROOT/usr/bin/$a" ] || ln -s busybox "$EARLY_SPLASH_ROOT/usr/bin/$a"
    done
    check "the card's ash has no \`command\` builtin (why post-flash.sh names busybox in full)" "! chroot '$EARLY_SPLASH_ROOT' /usr/bin/busybox sh -c 'command true' 2>/dev/null"
  elif [ $s = busybox ]; then
    command -v busybox >/dev/null 2>&1 || { echo "skip busybox (not installed)"; continue; }
    echo "-- busybox: this computer's ($(busybox 2>&1 | head -n 1))"
  elif ! command -v $s >/dev/null 2>&1; then echo "skip $s (not installed)"; continue; fi
  expect_hook "$s: drawn, marker for pocket-splash, no note on a set-up card" configured "early DIR|marker|end|"
  expect_hook "$s: first start: the note over it" first "early DIR|early --note DIR|marker|end|"
  expect_hook "$s: an update ROCKNIX installs now (a .tar): text again, no marker" update "early DIR|early --text|end|"
  expect_hook "$s: an update as KERNEL and SYSTEM: text again" pair "early DIR|early --text|end|"
  expect_hook "$s: a lone .update/.tmp (ROCKNIX ignores it without an update): picture stays" leftover "early DIR|marker|end|"
  expect_hook "$s: only files ROCKNIX ignores in .update (approval, .refused, KERNEL alone): picture stays" approved-only "early DIR|marker|end|"
  expect_hook "$s: no frame buffer (draw fails): no marker, no note" first "early DIR|end|" 1
  expect_hook "$s: no folder on the card: nothing runs" nofolder "end|"
  expect_hook "$s: the marker cannot be written: the start goes on, the picture stays" nomarker "early DIR|end|"
  t0=$(date +%s)
  got=$(STALL=1 hook "$s" stall); t1=$(date +%s)
  check "$s: a program that hangs holds the start at most about 2 s, no marker, console back to text ($((t1 - t0)) s)" "[ '$got' = 'early DIR|early --text|end|' ] && [ $((t1 - t0)) -le 5 ]"
  t0=$(date +%s)
  got=$(STALL=1 STALL_TEXT=1 hook "$s" stall); t1=$(date +%s)
  check "$s: the console's way back hangs too: still bounded ($((t1 - t0)) s)" "[ '$got' = 'early DIR|early --text|end|' ] && [ $((t1 - t0)) -le 8 ]"
  got=$(TURN=1 hook "$s" first)
  check "$s: first start on a turned Rotate: the note gets the picture's turn" "[ '$got' = 'early DIR|early --note DIR 1|marker|end|' ]"
  expect_hook "$s: init's debug shell: text first" error "early DIR|early --text|shell|end|"
  expect_hook "$s: debug shell after init moved /flash into the system: text still comes back" moved "early DIR|early --text|shell|end|"
  expect_hook "$s: init's power off: text, a moment to read it, then BusyBox's poweroff" poweroff "early DIR|early --text|sleep 3|busybox-poweroff|end|"
done

echo
if [ $fails -eq 0 ]; then echo "all passed"; else echo "$fails failed"; exit 1; fi
