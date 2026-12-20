#!/bin/sh
# pocket-ui on a TrimUI handheld (Brick or Smart Pro), from its own card: the card's start script (docs/TRIMUI-BRICK-STANDALONE.md).
# Two thin entries call pocket-ui/start.sh (deploy/brick/boot.sh: it picks the program folder and takes a failed update back), which runs this file as
# pocket-ui/app/start.sh:
#   .tmp_update/updater        for a handheld whose /usr/trimui/bin/runtrimui.sh runs that file when it exists
#   trimui/app/MainUI          for a Brick on TrimUI's own firmware (runtrimui-original.sh runs it when /mnt/SDCARD/trimui exists;
#                              premainui.sh and preload.sh next to it are its two companions)
# The program is pocket-ui/app (P below, replaced as a whole by an update); what is the player's stays in pocket-ui (D): storage/
# (settings, Tailscale's login, the Remote access password), logs/, authorized_keys (docs/TRIMUI-BRICK-REMOTE.md).
# Argument 1 is which entry it was (written to the log). The two firmwares do different things before handing over; see step 3.
#
# What it does, in order:
#   1. puts a picture on the screen at once (never a black screen), and writes pocket-ui/logs/boot.log
#   2. checks that the card has everything; if not, it says so on the screen and stops there (shown for 10 minutes, then off)
#   3. does what the firmware's own start script does for the hardware (5 V rail, rumble off, the pad's input daemon)
#   4. makes /storage (where pocket-ui looks for games, saves, cores) out of this card's folders
#   5. sets up the stand-ins for the helpers pocket-ui expects (volume, brightness, battery, power, Wi-Fi switch)
#   6. runs pocket-fb (the small compositor) and pocket-ui; starts them again when they end, but when they end three times
#      within a minute it shows "pocket-ui does not start" instead of trying forever. pocket-ui's exit 75 (an update was installed)
#      ends this script with 75 for boot.sh; while the version is still unconfirmed (update-pending), any failure ends it at once
#      (exit 76), so boot.sh can put the previous version back instead of showing a failure for ten minutes. A version that
#      confirmed itself (its first picture) but has never run STABLE_SECS on this card and then crashes three times before that
#      goes back the same way (it writes update-pending again for boot.sh, which works the same on every card, also on one
#      whose boot.sh is older than this file). A version that did run that long is the card's known good one (KNOWN_GOOD) and
#      keeps its place. Repeated later crashes enter Safe mode; only a run of CRASH_RESET_SECS clears the crash
#      count before another crash. If Safe mode itself fails, the failure picture takes over.
# Plain sh (BusyBox ash). Everything outside the card is /tmp, /storage (one empty folder, below) and the firmware's own files.
# Tests: scripts/test-brick-card.sh (BRICK_* variables below move every path, so it runs on a computer).

CARD=${BRICK_CARD:-$(cd "$(dirname "$0")/../.." && pwd)}
ENTRY=${1:-direct}
D=$CARD/pocket-ui
P=$D/app
FB=${BRICK_FB:-/dev/fb0}
FBSYS=${BRICK_FBSYS:-/sys/class/graphics/fb0}
RUN=${BRICK_RUN:-/tmp/pocket-ui}
FW=${BRICK_FIRMWARE:-/usr/trimui}
STORAGE=${BRICK_STORAGE:-/storage}
BATTERY=${BRICK_BATTERY:-/sys/class/power_supply/axp2202-battery}
SHOW_FOR=${BRICK_SHOW_FOR:-600}      # seconds a failure picture stays before the Brick switches itself off
FAST_END=${BRICK_FAST_END:-20}       # a pocket-ui that ends within this many seconds counts as "did not start"
MAX_FAST=${BRICK_MAX_FAST:-3}
STABLE_SECS=${BRICK_STABLE_SECS:-120} # a run this long, with a picture, makes its version the card's known good one (ROCKNIX's launcher: known-good)
# The black screen guard (as ROCKNIX's run-pocket-ui.sh): a pocket-ui with no picture this long after its start is ended and
# counts as a crash. Very generous, so that it only catches a real hang: a Brick without a cache scans the library and the
# save evidence before its first picture (the cache is written only after it), on a slow card with a big library minutes.
FIRST_FRAME_SECS=${BRICK_FIRST_FRAME_SECS:-300}
STOP_SECS=${BRICK_STOP_SECS:-3}      # TERM, then this long before KILL (the bridge, a pocket-ui with a black screen)
CRASH_RESET_SECS=${POCKETUI_CRASH_RESET_SECS:-600} # separate from the known-good timer
LOG=$D/logs/boot.log
STATE=$D/storage/.config/pocket-ui
PENDING=$D/storage/pocket-ui/update-pending
KNOWN_GOOD=$D/storage/pocket-ui/known-good

say() { echo "$(date '+%H:%M:%S' 2>/dev/null) $*" >>"$LOG" 2>/dev/null; }

# A picture of pocket-fb (it knows the screen's page and format); without pocket-fb a failure picture is the raw frame, else a grey
# screen. The "starting" picture is only ever pocket-fb's: there is nothing to say about a start that has no bridge.
# pocket-fb shows a picture top left without scaling, so every message has a size per screen: <name>.png is 1024x768 (Brick),
# <name>-wide.png is 1280x720 (Smart Pro); the wide one is only used where it is on the card.
# The Brick Pro has its own start picture (its name under the logo), <name>-brickpro.png, where it is on the card.
msgfile() { # name extension
  if [ "$BOARD" = smartpro ] && [ -r "$P/msg/$1-wide.$2" ]; then echo "$P/msg/$1-wide.$2"
  elif [ "$BOARD" = brickpro ] && [ -r "$P/msg/$1-brickpro.$2" ]; then echo "$P/msg/$1-brickpro.$2"
  else echo "$P/msg/$1.$2"; fi
}
show() { # name seconds
  name=$1; secs=${2:-0}
  if [ -x "$P/bin/pocket-fb" ] && [ -r "$(msgfile "$name" png)" ]; then
    LD_LIBRARY_PATH="$P/lib:$FW/lib" "$P/bin/pocket-fb" --picture "$(msgfile "$name" png)" --hold "$secs" --fb "$FB" ${BRICK_FB_MODE:+--mode "$BRICK_FB_MODE"} $STILL_GL >>"$LOG" 2>&1 && return 0
  fi
  [ "$name" = starting ] && return 0
  [ -w "$FBSYS/pan" ] && echo 0,0 >"$FBSYS/pan" 2>/dev/null
  if [ -r "$(msgfile "$name" raw)" ]; then
    cat "$(msgfile "$name" raw)" >"$FB" 2>/dev/null
  else
    head -c "${BRICK_FB_BYTES:-$([ "$BOARD" = smartpro ] && echo 3686400 || echo 3145728)}" /dev/zero | tr '\000' '\200' >"$FB" 2>/dev/null
  fi
  [ "$secs" -gt 0 ] 2>/dev/null && sleep "$secs"
}

# A version that an update just installed and that has not shown its first picture yet (update-pending names it): boot.sh puts
# the previous one back. Nothing on screen waits for ten minutes for that.
pending() { [ -f "$PENDING" ] && [ "$(cat "$PENDING" 2>/dev/null)" = "$(cat "$P/RELEASE" 2>/dev/null)" ]; }

# The version in app/ has never run STABLE_SECS on this card, and there is one to go back to.
unproven() { [ -f "$D/app.previous/start.sh" ] && [ "$(cat "$KNOWN_GOOD" 2>/dev/null)" != "$(cat "$P/RELEASE" 2>/dev/null)" ]; }

# Stops after a failure picture: it stays up, then the Brick switches off so the battery is not emptied in a bag.
give_up() { # picture
  if pending; then
    say "giving up on $(cat "$P/RELEASE" 2>/dev/null), just installed: back to the previous version ($1)"
    undo_mounts
    exit 76
  fi
  say "giving up: $1"
  show "$1" "$SHOW_FOR"
  say "showed $1 for $SHOW_FOR s, powering off"
  sync
  [ -n "${BRICK_NO_POWEROFF:-}" ] || poweroff
  exit 1
}

# Every ROM system whose .media folder is bind-mounted into covers (shared by mount, mkdir, and undo_mounts).
COVER_SYSTEMS="ports gb gbc gba nes snes psx megadrive mastersystem gamegear ngp ngpc wonderswan wonderswancolor pcengine atarilynx atari2600 atari7800 fbn neogeo cps1 cps2 cps3 n64 psp dreamcast fds sg-1000 segacd sega32x pcenginecd supergrafx pokemini virtualboy pico-8 tic-80 nds pc scummvm saturn"

# The binds of step 4, undone in reverse (an update restarts this script from the new program folder, whose cores are another folder).
undo_mounts() {
  [ -n "${BRICK_NO_MOUNT:-}" ] && return 0
  for s in $COVER_SYSTEMS; do umount -l "$STORAGE/.config/pocket-ui/covers/$s" 2>/dev/null; done
  for m in "$STORAGE/cores" "$STORAGE/roms/savestates" "$STORAGE/roms" "$STORAGE"; do umount -l "$m" 2>/dev/null; done
}

mkdir -p "$D/logs" 2>/dev/null
[ -f "$LOG" ] && [ "$(wc -c <"$LOG" 2>/dev/null || echo 0)" -gt 200000 ] && mv -f "$LOG" "$LOG.old"
say "=== boot via $ENTRY, $(cat "$P/VERSION" 2>/dev/null) battery $(cat "$BATTERY/capacity" 2>/dev/null)% $(cat "$BATTERY/status" 2>/dev/null)"

# --- which TrimUI handheld (docs/TRIMUI-SMART-PRO.md) --------------------------------------------------------------
# The same card runs on the Brick, Brick Pro and Smart Pro (A133P, TrimUI firmware). Pro identity must precede fb0. The
# Smart Pro S (A523, another chip and system) is not supported: the card says so and writes nothing to its hardware.
board() {
  # Both Bricks are 1024 wide. Check small identity files first before scanning MainUI, or the unique stick bus.
  if [ -e "${BRICK_I2C3:-/dev/i2c-3}" ] ||
    { for f in "${BRICK_MODEL_FILE:-/etc/model}" "${BRICK_DT:-/proc/device-tree}/model" "${BRICK_DT:-/proc/device-tree}/compatible"; do cat "$f"; echo; done; } 2>/dev/null |
      tr '\000' ' ' | LC_ALL=C grep -Eiq 'trimui brick pro|trimui,brick-?pro|(^|[^a-z0-9])tg4040([^a-z0-9]|$)' ||
    { [ -r "$FW/bin/MainUI" ] && tr '\000' ' ' <"$FW/bin/MainUI" | LC_ALL=C grep -Eiq 'trimui brick pro|trimui,brick-?pro|(^|[^a-z0-9])tg4040([^a-z0-9]|$)'; } 2>/dev/null; then
    echo brickpro; return
  fi
  case "$(cut -d, -f1 "$FBSYS/virtual_size" 2>/dev/null)" in
    1280) echo smartpro; return ;;
    1024) echo brick; return ;;
  esac
  if LC_ALL=C grep -qi "Trimui Smart Pro" "$FW/bin/MainUI" 2>/dev/null; then echo smartpro; else echo brick; fi
}
# The S's firmware names itself TG5050 (/etc/model, /proc/cpuinfo's Hardware line); its chip is a sun55i.
chip() { { cat "${BRICK_MODEL_FILE:-/etc/model}"; tr '\000' ' ' <"${BRICK_DT:-/proc/device-tree}/compatible"; grep -i -m 2 'hardware\|model name' "${BRICK_CPUINFO:-/proc/cpuinfo}"; } 2>/dev/null | tr '\n' ' '; }
BOARD=${BRICK_BOARD:-$(board)}
CHIP=$(chip)
case "$CHIP" in *TG5050*|*tg5050*|*sun55i*|*[Aa]523*) UNSUPPORTED="an A523 (the Smart Pro S)" ;; *) UNSUPPORTED= ;; esac
say "board: $BOARD (fb0 $(cat "$FBSYS/virtual_size" 2>/dev/null), chip: ${CHIP:-unknown})"
# The Smart Pro's display shows the GPU's layer, not fb0 (other projects' finding; no picture of ours has been seen there yet): its
# pictures go through the GPU too, and the bridge trusts the GPU without the Brick's read-back from fb0. The Brick: as before.
STILL_GL=; GL_TRUST=
if [ "$BOARD" = smartpro ] && [ "${POCKET_BRICK_GL:-1}" != 0 ] && [ ! -e "$D/gl-off" ]; then STILL_GL="--gl --gl-window ${POCKET_GL_WINDOW:-null}"; GL_TRUST=--gl-trust; fi
# pocket-fb itself in the background, not `show` in a subshell: `$!` must be the picture's own PID, or the kills below end only
# the subshell and the picture's pocket-fb holds the screen beside the real bridge for SHOW_FOR seconds (seen 08.11.).
#
# The start picture is pocket-ui's boot picture with the handheld's name (msg/starting*.png, docs/BOOT-SPLASH.md "On the TrimUI
# card"). On TrimUI's own firmware it comes up earlier still: that firmware runs the card's System/starts/*.sh before its own services,
# and our pocket-ui-splash.sh there runs this file with "picture", which only puts the picture up and ends (its pocket-fb's PID in
# $RUN/starting.pid). The real start then takes that picture over instead of starting a second one: no blink between the two.
STARTING=; STARTING_ADOPTED=
EARLY_PID=$RUN/starting.pid
if [ "$ENTRY" = picture ]; then
  mkdir -p "$RUN" 2>/dev/null
  if [ -x "$P/bin/pocket-fb" ] && [ -r "$(msgfile starting png)" ]; then
    LD_LIBRARY_PATH="$P/lib:$FW/lib" "$P/bin/pocket-fb" --picture "$(msgfile starting png)" --hold "${BRICK_EARLY_HOLD:-$SHOW_FOR}" --fb "$FB" ${BRICK_FB_MODE:+--mode "$BRICK_FB_MODE"} $STILL_GL >>"$LOG" 2>&1 &
    echo $! >"$EARLY_PID"
    say "early start picture up (pocket-fb $!), for the start to take over"
  fi
  exit 0
fi
early=$(cat "$EARLY_PID" 2>/dev/null)
rm -f "$EARLY_PID"
# Only that very picture (its program is pocket-fb, still running): a PID can be another program's by now.
if [ -n "$early" ] && kill -0 "$early" 2>/dev/null && [ "$(cat "/proc/$early/comm" 2>/dev/null)" = pocket-fb ]; then
  STARTING=$early; STARTING_ADOPTED=1
  say "took over the early start picture (pocket-fb $early)"
elif [ -x "$P/bin/pocket-fb" ] && [ -r "$(msgfile starting png)" ]; then
  LD_LIBRARY_PATH="$P/lib:$FW/lib" "$P/bin/pocket-fb" --picture "$(msgfile starting png)" --hold "$SHOW_FOR" --fb "$FB" ${BRICK_FB_MODE:+--mode "$BRICK_FB_MODE"} $STILL_GL >>"$LOG" 2>&1 &
  STARTING=$!
fi
# Ends the start picture and waits until it is gone (it puts the screen back as it was). The early one is not this shell's child:
# it is signalled only while its PID is still a pocket-fb (it holds as long as this script's own picture, SHOW_FOR, so it does
# not end by itself during the start), and polled until gone; after five seconds it is killed outright, so the bridge never
# starts beside it (the bridge takes the screen and its page anyway).
is_picture() { [ "$(cat "/proc/$1/comm" 2>/dev/null)" = pocket-fb ]; }
stop_starting() {
  [ -n "$STARTING" ] || return 0
  if [ -n "$STARTING_ADOPTED" ]; then
    is_picture "$STARTING" && kill "$STARTING" 2>/dev/null
    n=0; while is_picture "$STARTING" && [ $n -lt 100 ]; do sleep 0.05; n=$((n + 1)); done
    if is_picture "$STARTING"; then
      say "the early start picture did not end: killed"
      kill -KILL "$STARTING" 2>/dev/null
      n=0; while is_picture "$STARTING" && [ $n -lt 20 ]; do sleep 0.05; n=$((n + 1)); done
    fi
  else
    kill "$STARTING" 2>/dev/null
    wait "$STARTING" 2>/dev/null
  fi
  STARTING=; STARTING_ADOPTED=
}
# A card copied over one of the older layout (before app/, up to brick-7f95a8fd) keeps that layout's program files beside app/: never
# used, and pocket-ui/VERSION would name the old version. Only those go; storage/, logs/, authorized_keys and Roms stay.
if [ -f "$D/bin/pocket-ui" ] && [ -f "$P/bin/pocket-ui" ]; then
  for f in bin lib cores msg hwroot licences sources VERSION BUILD-INFO.txt asoundrc es_systems.cfg; do rm -rf "${D:?}/$f"; done
  say "removed the older card layout's program files beside app/"
fi

# --- 2. is everything there ---------------------------------------------------------------------------------------
missing=
for f in bin/pocket-ui bin/pocket-core bin/pocket-fb bin/brick-hw lib/libwayland-client.so.0 lib/libffi.so.8 msg/starting.png es_systems.cfg asoundrc; do
  [ -e "$P/$f" ] || missing="$missing $f"
done
for c in gambatte mgba nestopia snes9x pcsx_rearmed gpsp fceumm picodrive beetle_ngp beetle_wswan beetle_pce_fast handy stella prosystem fbneo mupen64plus_next ppsspp flycast gearsystem beetle_supergrafx pokemini beetle_vb fake08 tic80 melondsds dsperate dosbox_pure scummvm yabause; do [ -e "$P/cores/${c}_libretro.so" ] || missing="$missing cores/${c}_libretro.so"; done
if [ -n "$missing" ]; then
  say "missing:$missing"
  stop_starting
  give_up missing
fi

file_stamp() {
  if [ -e "$1" ]; then
    stat -L -c '%s:%Y' "$1" 2>/dev/null || wc -c <"$1" 2>/dev/null || echo missing
  else
    echo missing
  fi
}

file_hash() {
  if [ -r "$1" ]; then
    if command -v sha256sum >/dev/null 2>&1; then
      sha256sum "$1" 2>/dev/null | cut -d' ' -f1
    elif command -v cksum >/dev/null 2>&1; then
      cksum <"$1" 2>/dev/null | tr -s ' ' ':'
    else
      file_stamp "$1"
    fi
  else
    echo missing
  fi
}

glibc_cache_key() {
  printf '%s|%s|%s|%s\n' \
    "$(cat "$P/RELEASE" 2>/dev/null)" \
    "$BOARD" \
    "$(file_stamp "$P/bin/pocket-ui")" \
    "$(file_stamp "${BRICK_LIBC:-/lib/libc.so.6}")"
}

check_glibc() {
  glibc_key=$(glibc_cache_key)
  if [ ! -e "$D/logs/FIRMWARE-TOO-OLD.txt" ] && [ -f "$STATE/glibc-ok" ] && [ "$(cat "$STATE/glibc-ok" 2>/dev/null)" = "$glibc_key" ]; then
    say "glibc check: cached"
    return 0
  fi
  out=$(LD_LIBRARY_PATH="$P/lib:$FW/lib" "$P/bin/pocket-ui" --version 2>&1)
  ver_rc=$?
  case "$out" in
    *GLIBC*)
      rm -f "$STATE/glibc-ok" 2>/dev/null
      say "the firmware's C library is too old for pocket-ui ($out)"
      echo "This handheld's firmware is too old for pocket-ui: update TrimUI's firmware to 1.0.4 or later (1.1.1 or later on a Smart Pro), then start again. ($out)" >"$D/logs/FIRMWARE-TOO-OLD.txt"
      return 1
      ;;
  esac
  rm -f "$D/logs/FIRMWARE-TOO-OLD.txt" 2>/dev/null
  if [ "$ver_rc" = 0 ]; then
    mkdir -p "$STATE" 2>/dev/null
    printf '%s\n' "$glibc_key" >"$STATE/glibc-ok.tmp" 2>/dev/null && mv -f "$STATE/glibc-ok.tmp" "$STATE/glibc-ok" 2>/dev/null
  fi
  return 0
}

# Our programs need the C library of TrimUI's firmware 1.0.4 and later (glibc 2.33); a Smart Pro on 1.0.3 or older has 2.29, and none of
# them would start, not even the one that paints the failure pictures. Said where a person looks: a file beside boot.log.
if ! check_glibc; then
  stop_starting
  give_up missing
fi

# A chip this card is not made for: a note on the screen, nothing written to its hardware.
if [ -n "$UNSUPPORTED" ]; then
  say "this is $UNSUPPORTED: pocket-ui does not run here yet, stopping before the hardware"
  stop_starting
  if [ -x "$P/bin/pocket-fb" ] && LD_LIBRARY_PATH="$P/lib:$FW/lib" "$P/bin/pocket-fb" --message "pocket-ui does not run on|this handheld yet.|Take the card out to get|back to TrimUI's menu.||pocket-ui laeuft auf diesem|Geraet noch nicht.|Karte herausnehmen, dann|startet TrimUI's Menue." --hold "$SHOW_FOR" --fb "$FB" >>"$LOG" 2>&1; then :; else show missing "$SHOW_FOR"; fi
  say "showed the unsupported note for $SHOW_FOR s, powering off"
  sync
  [ -n "${BRICK_NO_POWEROFF:-}" ] || poweroff
  exit 1
fi

# --- 3. the hardware ----------------------------------------------------------------------------------------------
# TrimUI's own runtrimui-original.sh has done, before it runs the card's MainUI: the 5 V rail, rumble off, the DIP-switch pin, syslogd,
# bluetoothd, the LED effect, the USB mode, and it has STOPPED wpa_supplicant and udhcpc and put wlan0 down when its own setting says
# Wi-Fi is off (/mnt/UDISK/system.json "wifi":0). It has NOT started keymon, trimui_inputd, scened, trimui_btmanager or hardwareservice
# (it looks for them in the card's trimui/app, where we have none). The updater hook runs before any of that.
# So the same set-up runs here for both (all of it harmless twice), and what neither does for us is done below.
echo 107 >/sys/class/gpio/export 2>/dev/null; echo -n out >/sys/class/gpio/gpio107/direction 2>/dev/null
echo -n 1 >/sys/class/gpio/gpio107/value 2>/dev/null            # the 5 V rail (the pad's board)
echo 227 >/sys/class/gpio/export 2>/dev/null; echo -n out >/sys/class/gpio/gpio227/direction 2>/dev/null
echo -n 0 >/sys/class/gpio/gpio227/value 2>/dev/null            # rumble off
# The Smart Pro's sticks have power rails of their own (gpio110, gpio114: PD14, PD18), which every other project on it switches on;
# without them the sticks may read nothing. Its motor needs a voltage before it moves (it boots with none): pocket-ui sets one per
# pulse between these (µV; 0.5 V to 2.2 V is what feels right there, 3.3 V too strong). Neither is done on a Brick.
if [ "$BOARD" = smartpro ]; then
  for g in 110 114; do
    echo $g >/sys/class/gpio/export 2>/dev/null; echo -n out >/sys/class/gpio/gpio$g/direction 2>/dev/null; echo -n 1 >/sys/class/gpio/gpio$g/value 2>/dev/null
  done
  export POCKETUI_MOTOR_VOLTAGE=${POCKETUI_MOTOR_VOLTAGE:-500000,2200000}
  say "Smart Pro: stick rails on (gpio110, gpio114), motor $POCKETUI_MOTOR_VOLTAGE"
fi
# The kernel prints every message to a serial console nobody reads (console=ttyS0,115200 loglevel=8), with interrupts off while it
# does, and every interrupt is on CPU 0: a burst (Wi-Fi joining, the Wi-Fi chip starting again) held off the sound card's past its
# 21 ms buffer (xruns, 08.11.), and other Brick systems traced I2C timeouts and a kernel panic to the same console. Only critical
# messages go there now; dmesg and pstore keep them all.
[ ! -w "${BRICK_PRINTK:-/proc/sys/kernel/printk}" ] || echo 3 >"${BRICK_PRINTK:-/proc/sys/kernel/printk}"
if [ -x "$FW/bin/trimui_inputd" ] && ! pidof trimui_inputd >/dev/null 2>&1; then
  mkdir -p /tmp/trimui_inputd
  ( cd "$FW/bin" && LD_LIBRARY_PATH="$FW/lib" exec ./trimui_inputd ) >>"$LOG" 2>&1 &   # the pad: "TRIMUI Player1" appears after it
  say "trimui_inputd started"
else
  say "trimui_inputd: $(pidof trimui_inputd 2>/dev/null || echo 'not found')"
fi
LA=${BRICK_LED_ANIM:-/sys/class/led_anim}
[ ! -e "$LA/effect_enable" ] || echo 0 >"$LA/effect_enable" 2>/dev/null
# The Pro boards start dark: every zone's effect off and every brightness file 0 (the firmware's start glow, white rings and green F
# keys, stays on otherwise). The Smart Pro's rings: nobody has mapped them for us, so they stay dark (one brightness for all of them
# there). The Brick Pro has a brightness file per group (max_scale_lr the stick rings, _f1f2, _rear the shoulders; Reddit 03.12.2026:
# only max_scale was written, its rings and F keys stayed lit); pocket-ui puts its Lights choice on. A file a board lacks is skipped.
if [ "$BOARD" != brick ]; then
  for z in l r lr m f1 f2 rear; do [ ! -e "$LA/effect_$z" ] || echo 0 >"$LA/effect_$z" 2>/dev/null; done
  for z in max_scale max_scale_lr max_scale_f1f2 max_scale_rear; do [ ! -e "$LA/$z" ] || echo 0 >"$LA/$z" 2>/dev/null; done
fi
# The driver's raw picture glows on past the effects (03.11.): black from the start, pocket-ui puts the choice on. The 23 LEDs
# are the Brick's; another board's raw picture is left alone (its LED count is unknown, docs/TRIMUI-BRICK-PRO.md).
[ ! -e "$LA/anim_frames_enable" ] || echo 0 >"$LA/anim_frames_enable" 2>/dev/null
[ "$BOARD" = brick ] && [ -e "$LA/frame_hex" ] && printf '%s' '000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 ' >"$LA/frame_hex" 2>/dev/null

# --- 4. /storage --------------------------------------------------------------------------------------------------
# pocket-ui looks for everything below /storage (ROCKNIX's layout). The card's folders are bound there. The folder
# /storage itself is made once in the Brick's own flash (an empty folder, and it stays empty); everything else is the card.
# authorized_keys: SSH keys for Remote access, empty until the player puts some in (made here, not in the card zip, so copying a new
# card over this one keeps them).
[ -e "$D/authorized_keys" ] || : >"$D/authorized_keys" 2>/dev/null
ensure_rom_dirs() {
  set --
  for s in $COVER_SYSTEMS; do
    [ -d "$CARD/Roms/$s" ] || set -- "$@" "$CARD/Roms/$s"
  done
  [ $# -eq 0 ] || mkdir -p "$@"
}

cover_system_active() {
  cs_dir=$CARD/Roms/$1
  for cs_f in "$cs_dir"/*; do
    case "$cs_f" in
      "$cs_dir/*"|"$cs_dir/README.txt"|"$cs_dir/readme.txt") ;;
      *) [ -e "$cs_f" ] && return 0 ;;
    esac
  done
  if [ -d "$cs_dir/.media" ]; then
    [ -e "$cs_dir/.media/.missing" ] && return 0
    for cs_f in "$cs_dir/.media"/*; do
      [ -e "$cs_f" ] && return 0
    done
  fi
  cs_dst=$STORAGE/.config/pocket-ui/covers/$1
  if [ -d "$cs_dst" ]; then
    [ -e "$cs_dst/.missing" ] && return 0
    for cs_f in "$cs_dst"/*; do
      [ -e "$cs_f" ] && return 0
    done
  fi
  return 1
}

mount_cover_systems() {
  cs_mounts=$(cat "${BRICK_MOUNTS:-/proc/mounts}" 2>/dev/null)
  cs_todo=
  set --
  for s in $COVER_SYSTEMS; do
    cover_system_active "$s" || continue
    cs_dst=$STORAGE/.config/pocket-ui/covers/$s
    case "$cs_mounts" in
      *" $cs_dst "*) continue ;;
    esac
    cs_src=$CARD/Roms/$s/.media
    [ -d "$cs_src" ] || set -- "$@" "$cs_src"
    [ -d "$cs_dst" ] || set -- "$@" "$cs_dst"
    cs_todo="$cs_todo $s"
  done
  [ $# -eq 0 ] || mkdir -p "$@"
  for s in $cs_todo; do
    cs_src=$CARD/Roms/$s/.media
    cs_dst=$STORAGE/.config/pocket-ui/covers/$s
    # Keep any cover saved before this folder had a bind mount (for example, a Wi-Fi upload into an empty system).
    for cs_f in "$cs_dst"/* "$cs_dst/.missing"; do
      [ -e "$cs_f" ] || continue
      cs_base=${cs_f##*/}
      [ -e "$cs_src/$cs_base" ] || mv "$cs_f" "$cs_src/$cs_base" 2>/dev/null
    done
    mount --bind "$cs_src" "$cs_dst" >>"$LOG" 2>&1 || say "bind of the $s covers failed"
  done
}

mkdir -p "$D/storage/roms" "$D/storage/.config/pocket-ui" "$D/storage/.config/emulationstation" "$D/storage/pocket-ui" "$D/storage/cores" "$CARD/Roms" "$CARD/Saves/savestates"
ensure_rom_dirs
# Engine data is checked once per release; unchanged files are read, never recopied. The helper uses idle I/O, a
# 2 MiB/s write budget, chunk fsyncs and atomic replacement. It invalidates the marker before changing any file,
# so a failed update's rollback also repairs partially seeded new data from the old app's bundled files.
# A single card hiccup (a slow or briefly busy card) gets one more try after a second; only a second failure stops the start.
seed_data() { # attempt number -> 0 when the data is in place; every failure names its step and exit code in the log
  mkdir -p "$CARD/Roms/bios" >>"$LOG" 2>&1
  seed_rc=$?
  if [ $seed_rc -ne 0 ]; then say "BIOS-folder data, try $1: making Roms/bios failed (exit $seed_rc)"; return 1; fi
  LD_LIBRARY_PATH="$P/lib:$FW/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" nice -n 19 "$P/bin/pocket-ui" --brick-seed-data "$P/bios-data" "$CARD/Roms/bios" "$(cat "$P/RELEASE" 2>/dev/null)" >>"$LOG" 2>&1
  seed_rc=$?
  if [ $seed_rc -ne 0 ]; then say "BIOS-folder data, try $1: the seed helper failed (exit $seed_rc)"; return 1; fi
  return 0
}
if [ -d "$P/bios-data" ] && [ "$(cat "$CARD/Roms/bios/.pocket-ui-data" 2>/dev/null)" != "$(cat "$P/RELEASE" 2>/dev/null)" ]; then
  if seed_data 1 || { say "BIOS-folder data: trying once more in 1 s"; sleep 1; seed_data 2; }; then
    say "BIOS-folder data of $(cat "$P/RELEASE" 2>/dev/null) checked in Roms/bios"
  else
    say "BIOS-folder data could not be prepared after 2 tries"
    stop_starting
    give_up missing
  fi
fi
if [ -z "${BRICK_NO_MOUNT:-}" ]; then
  [ -d "$STORAGE" ] || mkdir "$STORAGE" 2>>"$LOG"
  if grep -q " $STORAGE " /proc/mounts 2>/dev/null; then
    say "$STORAGE is already mounted"
  else
    mount --bind "$D/storage" "$STORAGE" >>"$LOG" 2>&1 || say "bind of $STORAGE failed"
    mount --bind "$CARD/Roms" "$STORAGE/roms" >>"$LOG" 2>&1 || say "bind of Roms failed"
  fi
  mkdir -p "$CARD/Saves/savestates" "$STORAGE/roms/savestates"
  mount --bind "$CARD/Saves/savestates" "$STORAGE/roms/savestates" >>"$LOG" 2>&1 || say "bind of Saves failed"
  mount --bind "$P/cores" "$STORAGE/cores" >>"$LOG" 2>&1 || say "bind of cores failed"
  # Covers lie next to the games: Roms/<system>/.media/<game file name without extension>.png is where pocket-ui keeps (and looks for) its box art
  # (`covers.rs`: <data>/covers/<system>/<stem>.png), so each active system's .media is bound there. Pictures from another card's .media folders work as they are.
  mount_cover_systems
  # Never write on: without these binds /storage would be the Brick's own flash, and saves would end up there.
  for m in "$STORAGE" "$STORAGE/roms" "$STORAGE/roms/savestates"; do
    grep -q " $m " /proc/mounts 2>/dev/null || { say "$m is not a mount of the card: stopping"; give_up crashed; }
  done
fi
mkdir -p "$STORAGE/roms/bios" "$STORAGE/roms/savestates" "$STORAGE/pocket-ui/licences" 2>>"$LOG"
mkdir -p "$STORAGE/home" && cp -f "$P/asoundrc" "$STORAGE/home/.asoundrc" 2>>"$LOG"     # ALSA's "pipewire" device = the sound chip
[ -f "$STORAGE/pocket-ui/licences/README.txt" ] || cp -R "$P"/licences/. "$STORAGE/pocket-ui/licences/" 2>/dev/null   # Settings > About names this folder
# An OTA can add this database to a card whose About licence folder was copied by an older app.
# Refresh only our three notices when changed; never remove the player's other licence files.
if [ -d "$P/licences/libretro-database" ]; then
  mkdir -p "$STORAGE/pocket-ui/licences/libretro-database" 2>>"$LOG"
  for notice in LICENSE README.md ATTRIBUTION.txt; do
    if [ -f "$P/licences/libretro-database/$notice" ]; then
      cmp -s "$P/licences/libretro-database/$notice" "$STORAGE/pocket-ui/licences/libretro-database/$notice" ||
        cp -f "$P/licences/libretro-database/$notice" "$STORAGE/pocket-ui/licences/libretro-database/$notice" 2>>"$LOG"
    fi
  done
fi
cp -f "$P/es_systems.cfg" "$STORAGE/.config/emulationstation/es_systems.cfg" 2>>"$LOG"

# --- 5. stand-ins for the helpers ---------------------------------------------------------------------------------
# pocket-ui's hardware seam looks below a root folder (system_ctl RealHw::with_root; POCKETUI_HW_ROOT): sysfs files for the
# backlight and battery, and programs in usr/bin. The programs are ours (hwroot/usr/bin).
HW=$RUN/hwroot
rm -rf "$HW"; mkdir -p "$HW/sys/class/backlight" "$HW/sys/class/power_supply" "$HW/usr/bin" "$HW/run/systemd/system" "$HW/storage" "$HW/etc" "$HW/usr/share"
# The clock: the card carries its own zone data (pocket-ui/zoneinfo, IANA, public domain), because the firmware's may hold
# few zones or none. The choice is the zone's NAME on the card (a FAT card takes no symlink); the links pocket-ui's hardware
# seam reads (usr/share/zoneinfo, etc/localtime) are rebuilt here, in /tmp, and TZ points every program we start at the
# zone file itself. No name yet: the firmware's own zone (its /etc/localtime link), else UTC. A zone the card has no file
# for falls back the same way, so a bad name can never leave the clock without a zone. The firmware's link goes through
# /tmp (/etc/localtime -> /tmp/localtime -> /usr/share/zoneinfo/Europe/Berlin): followed until the zone's name shows.
ZONEINFO=$P/zoneinfo
[ -d "$ZONEINFO" ] || ZONEINFO=${BRICK_FW_ZONEINFO:-/usr/share/zoneinfo}
fw_zone() {
  z=${BRICK_FW_LOCALTIME:-/etc/localtime}; n=0
  while [ -L "$z" ] && [ $n -lt 8 ]; do
    case "$z" in *zoneinfo/*) break ;; esac
    t=$(readlink "$z" 2>/dev/null) || break
    case "$t" in /*) z=$t ;; *) z=${z%/*}/$t ;; esac
    n=$((n + 1))
  done
  case "$z" in *zoneinfo/*) echo "${z##*zoneinfo/}" ;; *) echo UTC ;; esac
}
LAST_ZONE=
apply_zone() {
  ZONE=$(head -n 1 "$STATE/timezone" 2>/dev/null | tr -d '\r')
  case "$ZONE" in *[!A-Za-z0-9/_+-]* | "") ZONE=$(fw_zone) ;; esac
  [ -f "$ZONEINFO/$ZONE" ] || { say "time zone $ZONE is not in $ZONEINFO, falling back"; ZONE=$(fw_zone); }
  [ -f "$ZONEINFO/$ZONE" ] || ZONE=UTC
  if [ -f "$ZONEINFO/$ZONE" ]; then
    [ -L "$HW/usr/share/zoneinfo" ] || ln -s "$ZONEINFO" "$HW/usr/share/zoneinfo"
    rm -f "$HW/etc/localtime"
    ln -s "../usr/share/zoneinfo/$ZONE" "$HW/etc/localtime"
    export TZ=$ZONEINFO/$ZONE
    if [ "$ZONE" != "$LAST_ZONE" ]; then
      LAST_ZONE=$ZONE
      say "time zone: $ZONE (zone data $ZONEINFO)"
    fi
  elif [ -z "$LAST_ZONE" ]; then
    say "no zone data on the card or in the firmware: the clock page stays empty"
  fi
}
apply_zone
rm -f "$STATE/ntp-synced" 2>/dev/null  # network time has not set this boot's clock yet (the timedatectl stand-in reads this)
ln -s "$BATTERY" "$HW/sys/class/power_supply/battery"
ln -s "${BRICK_RFKILL:-/sys/class/rfkill}" "$HW/sys/class/rfkill"
ln -s "$STORAGE/.config" "$HW/storage/.config"
for f in "$P"/hwroot/usr/bin/*; do ln -s "$f" "$HW/usr/bin/$(basename "$f")"; done
chmod +x "$P"/hwroot/usr/bin/* 2>/dev/null
SAVED_BRIGHT=$(cat "$STATE/brick-brightness" 2>/dev/null); SAVED_BRIGHT=${SAVED_BRIGHT:-70}
"$P/bin/brick-hw" watch "$HW/sys/class/backlight/panel" "$SAVED_BRIGHT" >>"$LOG" 2>&1 &
HWPID=$!
# Power, held for 6 s (what keymon's "6 seconds power off" was): the game saves and quits, then the Brick powers off. Shorter presses are
# pocket-ui's own: short = sleep, long = power menu (Settings > System > Sleep & power).
BRICK_POWER_CMD="$P/hwroot/usr/bin/brick-power-off" BRICK_POWER_LOG=$LOG "$P/bin/brick-hw" power-watch 6 >>"$LOG" 2>&1 &
POWERPID=$!
export BRICK_STATE=$STATE BRICK_HW=$P/bin/brick-hw BRICK_SPEAKER=${BRICK_SPEAKER:-/sys/class/speaker/mute}
# The Settings writer uses this same state folder. Both volume restore and the watcher inherit this single path.
# Older launchers read a file beside storage/. Keep it for rollback, but never replace a newer Settings choice with it.
export BRICK_SLIDER_CFG="$STATE/brick-slider" BRICK_SLIDER_MUTED=${BRICK_SLIDER_MUTED:-1}
export BRICK_SLIDER_STATE="$RUN/brick-slider.state"
if [ ! -e "$BRICK_SLIDER_CFG" ] && [ -f "$D/brick-slider" ]; then
  mkdir -p "$STATE"
  if cp "$D/brick-slider" "$BRICK_SLIDER_CFG.migrating" && mv "$BRICK_SLIDER_CFG.migrating" "$BRICK_SLIDER_CFG"; then
    say "mute slider: kept the older choice in Settings"
  else
    say "mute slider: could not keep the older choice in Settings"
  fi
fi
[ "$BOARD" = brick ] || export BRICK_NO_SLIDER=1
# Overlap mixer setup with the remaining services and graphics probe.
VOLUMEPID=
if [ -x "$P/hwroot/usr/bin/volume" ]; then
  "$P/hwroot/usr/bin/volume" restore >>"$LOG" 2>&1 &
  VOLUMEPID=$!
fi
# The network keeper: a lost default route on wlan0 gets its lease renewed (brick-net; seen on the real Brick after a Wi-Fi restart).
BRICK_NET_LOG="$LOG" "$P/hwroot/usr/bin/brick-net" watch >/dev/null 2>&1 &
NETPID=$!

# The network parts (docs/TRIMUI-BRICK-REMOTE.md). curl (with its own CA bundle) is the card's, first on PATH for pocket-ui (covers,
# updates); an SSH shell finds tailscale, curl and scp in $RUN/bin (dropbear's PATH starts there).
mkdir -p "$RUN/bin"
for t in curl; do [ -x "$P/bin/$t" ] && ln -sf "$P/bin/$t" "$HW/usr/bin/$t" && ln -sf "$P/bin/$t" "$RUN/bin/$t"; done
[ -x "$P/bin/dropbearmulti" ] && ln -sf "$P/bin/dropbearmulti" "$RUN/bin/scp" && ln -sf "$P/bin/dropbearmulti" "$RUN/bin/dropbearkey"
ln -sf "$P/hwroot/usr/bin/tailscale" "$RUN/bin/tailscale"
export BRICK_APP=$P BRICK_DATA=$D BRICK_RUN=$RUN
export POCKETUI_BRICK_BLUETOOTHCTL=$HW/usr/bin/brick-bluetoothctl
# TrimUI's own entry already started its procd BlueZ service and linked its keys into flash.
# The card service may hand over precisely that service, keeping the stock keys untouched.
[ "$ENTRY" != stock-firmware ] || export BRICK_BT_FIRMWARE_INIT=${BRICK_BT_FIRMWARE_INIT:-/etc/bluetooth/bluetoothd}
# Pairing data belongs to this card; the service uses the firmware BlueZ and its own agent.
[ ! -e "$STATE/bluetooth-on" ] || { "$HW/usr/bin/brick-bluetooth" start >>"$LOG" 2>&1 & }
# Tailscale comes up by itself when it was on (Settings > Tailscale writes tailscale.up=1, as on ROCKNIX), not waited for: it joins
# when Wi-Fi is there. Already running (pocket-ui restarted after an update) it stays as it is, and so does an SSH session.
if grep -q '^tailscale.up=1' "$D/storage/.config/system/configs/system.cfg" 2>/dev/null; then
  "$HW/usr/bin/brick-tailscale" start >>"$LOG" 2>&1 &
fi
# Save sync comes up by itself when it was on (Settings > Sync writes syncthing.enabled=1, as on ROCKNIX). It needs the password pocket-ui made
# when it was switched on; without one it does not start (brick-syncthing says so in its log).
if grep -q '^syncthing.enabled=1' "$D/storage/.config/system/configs/system.cfg" 2>/dev/null; then
  "$HW/usr/bin/brick-syncthing" start >>"$LOG" 2>&1 &
fi
# Remote access is off after a restart (as on ROCKNIX), unless this is a developer card (storage/.config/pocket-ui/dev-ssh)
# or an active pocket-ui SSH session across an update restart ($RUN/pocket-ui-ssh-on). On regular cards, stop any stock
# firmware SSH daemon left listening on port 22.
SSHSTOPPID=
if [ -e "$STATE/dev-ssh" ]; then
  "$HW/usr/bin/brick-ssh" start >>"$LOG" 2>&1 &
elif [ ! -e "$RUN/pocket-ui-ssh-on" ]; then
  "$HW/usr/bin/brick-ssh" stop >>"$LOG" 2>&1 &
  SSHSTOPPID=$!
fi

# --- 6. the bridge and pocket-ui ----------------------------------------------------------------------------------
WL=$RUN/wayland-0; IPC=$RUN/sway.sock
export LD_LIBRARY_PATH=$P/lib:$FW/lib
export PATH=$HW/usr/bin:$PATH
export WAYLAND_DISPLAY=$WL SWAYSOCK=$IPC XDG_RUNTIME_DIR=$RUN
export POCKETUI_DEVICE=$BOARD POCKETUI_HW_ROOT=$HW POCKETUI_BACKLIGHT=$HW/sys/class/backlight/panel POCKETUI_BATTERY=$BATTERY
export POCKETUI_HOST_BIN=$P/bin/pocket-core POCKETUI_POWER_KEY=1
export POCKETUI_BRICK_STANDALONE=1 POCKET_CORE_SOFTWARE=1 HOME=$STORAGE/home BRICK_FB=$P/bin/pocket-fb POCKETUI_TAILSCALED_SOCKET=$RUN/tailscaled.sock   # BRICK_FB: the grim stand-in asks pocket-fb for the screen
# Settings > Tailscale drives the card's tailscaled through this CLI; Updates fetch the card's channel (app/update-url) through Tailscale's
# local proxy, and install into this pocket-ui folder.
export POCKETUI_TAILSCALE=$HW/usr/bin/tailscale POCKETUI_TS_PROXY=http://${BRICK_TS_PROXY:-127.0.0.1:1055} POCKETUI_BRICK_CARD=$D
[ -s "$P/update-url" ] && POCKETUI_UPDATE_URL=$(head -n 1 "$P/update-url") && export POCKETUI_UPDATE_URL
[ -n "${POCKETUI_LANG:-}" ] && export POCKETUI_LANG
mkdir -p "$RUN"

gl_lib_hash() {
  if [ -n "${BRICK_GL_LIB:-}" ]; then file_hash "$BRICK_GL_LIB"; return; fi
  for gl_l in "$FW/lib/libEGL.so" "$FW/lib/libEGL.so.1" "$FW/lib/libIMGegl.so" /usr/lib/libEGL.so /usr/lib/libEGL.so.1; do
    if [ -r "$gl_l" ]; then file_hash "$gl_l"; return; fi
  done
  echo none
}

gl_probe_cache_key() {
  printf '%s|%s|%s|%s|%s|%s\n' \
    "$(cat "$P/RELEASE" 2>/dev/null)" \
    "${BRICK_KERNEL:-$(uname -r 2>/dev/null)}" \
    "$BOARD" \
    "${POCKET_GL_WINDOW:-null}" \
    "$(file_hash "$P/bin/brick-egl")" \
    "$(gl_lib_hash)"
}

drop_gl_cache() {
  rm -f "$STATE/gl-probe-ok" 2>/dev/null
}

# The GPU draws transitions and windows through pocket-fb --gl (docs/TRIMUI-BRICK.md, "The GPU"); on this card nothing else holds the GPU,
# so it is on by default (POCKET_BRICK_GL=0 or a file pocket-ui/gl-off turns it off). brick-egl may crash or hang inside the driver, so
# it is asked once in a process of its own with a time limit (cached per release, kernel, board, window, brick-egl and EGL library);
# if that fails, or the bridge or pocket-ui ends at once with the GPU on, the cache is cleared and the CPU copy runs and boot.log says so.
FBGL=
# gl-off is the player's choice, so it lives next to storage/ (D), not in the program folder an update replaces.
if [ "${POCKET_BRICK_GL:-1}" = 0 ] || [ -e "$D/gl-off" ]; then say "GL: off by choice: CPU copy"
elif [ ! -x "$P/bin/brick-egl" ]; then say "GL: no bin/brick-egl: CPU copy"
else
  gl_key=$(gl_probe_cache_key)
  if [ -f "$STATE/gl-probe-ok" ] && [ "$(cat "$STATE/gl-probe-ok" 2>/dev/null)" = "$gl_key" ]; then
    FBGL="--gl --gl-window ${POCKET_GL_WINDOW:-null} $GL_TRUST"
    say "GL: probe cached, the screen goes through the GPU"
  else
    # Our pictures hold the GPU on the Smart Pro: the starting picture goes before the probe asks for it.
    if [ -n "$STILL_GL" ] && [ -n "$STARTING" ]; then stop_starting; fi
    "$P/bin/brick-egl" --probe --window "${POCKET_GL_WINDOW:-null}" >>"$LOG" 2>&1 &
    gp=$!
    ( sleep "${BRICK_GL_PROBE_SECONDS:-10}"; kill -KILL "$gp" 2>/dev/null ) >/dev/null 2>&1 &
    gk=$!
    wait "$gp"; gc=$?
    kill "$gk" 2>/dev/null
    if [ "$gc" = 0 ]; then
      FBGL="--gl --gl-window ${POCKET_GL_WINDOW:-null} $GL_TRUST"
      mkdir -p "$STATE" 2>/dev/null
      printf '%s\n' "$gl_key" >"$STATE/gl-probe-ok.tmp" 2>/dev/null && mv -f "$STATE/gl-probe-ok.tmp" "$STATE/gl-probe-ok" 2>/dev/null
      say "GL: the probe works, the screen goes through the GPU"
    else
      drop_gl_cache
      say "GL: the probe failed (exit $gc): CPU copy"
    fi
  fi
fi

# Each run's own files (run_ui): pocket-ui notes its first picture in the frame file (POCKETUI_FRAME_FILE,
# `rescue::note_first_frame`, also in safe mode); the watcher reads its process id from the pid file and leaves the black
# file when it ended a black screen. Named by this launcher and run, so no watcher ever reads another run's.
# No TERM trap for the watcher: a trap would hold a TERM to the launcher until pocket-ui ends; the watcher instead ends
# itself within a second of its launcher (watch_ui).
RUNS=0; WATCHPID=
# Join before either the slider or the UI can touch the mixer, and before
# Remote access can start a listener that the stock cleanup would stop.
[ -z "$VOLUMEPID" ] || wait "$VOLUMEPID"
# Only the Brick has a mute slider. Restore already respects its position.
if [ "$BOARD" = brick ]; then
  BRICK_SLIDER_CMD="$P/hwroot/usr/bin/volume" "$P/bin/brick-hw" slider-watch >>"$LOG" 2>&1 &
  SLIDERPID=$!
else
  SLIDERPID=
fi
[ -z "$SSHSTOPPID" ] || wait "$SSHSTOPPID"

# Ends the bridge: TERM, and KILL after STOP_SECS when it is still there (a bridge that ignores TERM used to keep the
# launcher waiting for ever). Bounded like the GL probe: a timer process, no `timeout` on the Brick.
stop_bridge() {
  kill "$FBPID" 2>/dev/null
  ( sleep "$STOP_SECS"; kill -KILL "$FBPID" 2>/dev/null ) >/dev/null 2>&1 &
  sk=$!
  wait "$FBPID" 2>/dev/null
  kill "$sk" 2>/dev/null
}
# Watches one run of pocket-ui (in the background; $1: the stage, $2: the launcher's process id). No picture
# FIRST_FRAME_SECS after the start ends it (TERM, KILL after STOP_SECS) and leaves BLACK_FILE: a black screen is a crash for
# the counter, Safe mode and the way back, the first one with the GPU on its fallback to the CPU copy. A
# normal run with a picture that lasts STABLE_SECS makes its version the card's known good one; one without never does.
# It ends with its launcher.
watch_ui() {
  i=0; wifi_checked=
  while :; do
    sleep 1; i=$((i + 1))
    kill -0 "$2" 2>/dev/null || return 0
    pid=$(cat "$UI_PID_FILE" 2>/dev/null)
    case $pid in '' | *[!0-9]*) continue ;; esac
    kill -0 "$pid" 2>/dev/null || return 0
    if [ ! -f "$FRAME_FILE" ]; then
      if [ "$i" -ge "$FIRST_FRAME_SECS" ]; then
        say "no picture $FIRST_FRAME_SECS s after the start (black screen): ending pocket-ui"
        : >"$BLACK_FILE"
        kill -TERM "$pid" 2>/dev/null
        j=0; while kill -0 "$pid" 2>/dev/null && [ $j -lt $((STOP_SECS * 5)) ]; do sleep 0.2; j=$((j + 1)); done
        kill -KILL "$pid" 2>/dev/null
        return 0
      fi
      continue
    fi
    # The radio shares bandwidth with the card. Only bring it up after a
    # picture, without blocking the watchdog or disturbing an existing link.
    if [ -z "$wifi_checked" ]; then
      wifi_checked=1
      if [ ! -e "$STATE/wifi-off" ] && [ -x "$HW/usr/bin/wifictl" ]; then
        (
          "$HW/usr/bin/wifictl" boot
          # Give the radio time to associate before the one-shot clock sync.
          [ ! -e "$STATE/ntp-synced" ] && [ ! -e "$STATE/wifi-off" ] || exit 0
          sleep "${BRICK_NTP_DELAY:-5}"
          "$HW/usr/bin/systemctl" restart systemd-timesyncd && say "network time set the clock" || say "network time did not answer (ntpd or no network)"
        ) >>"$LOG" 2>&1 &
      fi
    fi
    if [ "$i" -ge "$STABLE_SECS" ]; then
      if [ "$1" != safe ] && cp "$P/RELEASE" "$KNOWN_GOOD.new" 2>/dev/null && mv -f "$KNOWN_GOOD.new" "$KNOWN_GOOD"; then
        say "$(cat "$P/RELEASE" 2>/dev/null) ran $STABLE_SECS s: the known good version on this card"
      fi
      return 0
    fi
  done
}
# One run of pocket-ui ($@: its arguments) in the foreground (a background job would start with SIGINT and SIGQUIT ignored
# and pass that on to every game), its process id written down for the watcher. Sets rc, and black (1: the watcher ended
# a black screen).
run_ui() {
  RUNS=$((RUNS + 1))
  FRAME_FILE=$RUN/pocket-ui.$$.$RUNS.frame; UI_PID_FILE=$RUN/pocket-ui.$$.$RUNS.pid; BLACK_FILE=$RUN/pocket-ui.$$.$RUNS.black
  rm -f "$FRAME_FILE" "$UI_PID_FILE" "$BLACK_FILE"
  watch_ui "$stage" "$$" &
  WATCHPID=$!
  POCKETUI_FRAME_FILE=$FRAME_FILE sh -c 'echo $$ >"$1"; shift; exec "$@"' run-ui "$UI_PID_FILE" "$P/bin/pocket-ui" "$@" >>"$LOG" 2>&1
  rc=$?
  kill "$WATCHPID" 2>/dev/null; wait "$WATCHPID" 2>/dev/null; WATCHPID=
  black=; [ -e "$BLACK_FILE" ] && black=1
  rm -f "$FRAME_FILE" "$UI_PID_FILE" "$BLACK_FILE"
}

wait_for_bridge() {
  n=0
  while [ ! -S "$WL" ] || [ ! -S "$IPC" ]; do
    kill -0 "$FBPID" 2>/dev/null || break
    n=$((n + 1)); [ "$n" -gt 250 ] && break
    sleep 0.02
  done
}

fast=0; crashes=0; stage=normal
while :; do
  black=
  # The "starting" picture goes before the bridge takes the screen (the picture's end puts the screen back as it was).
  stop_starting
  rm -f "$WL" "$IPC" "$WL.lock"
  "$P/bin/pocket-fb" --wayland "$WL" --ipc "$IPC" --fb "$FB" ${BRICK_FB_MODE:+--mode "$BRICK_FB_MODE"} $FBGL >>"$LOG" 2>&1 &
  FBPID=$!
  wait_for_bridge
  if [ ! -S "$WL" ] || [ ! -S "$IPC" ]; then
    say "pocket-fb did not come up (sockets missing)"
    stop_bridge
    if [ -n "$FBGL" ]; then say "GL: the bridge stopped with it: CPU copy"; drop_gl_cache; FBGL=; continue; fi
    rc=99; started=$(date +%s)
  else
    started=$(date +%s)
    apply_zone
    say "pocket-ui starts"
    # The black screen guard and the known-good timer watch the run (watch_ui): only a run with a picture counts.
    if [ "$stage" = safe ]; then run_ui --safe; else run_ui; fi
    say "pocket-ui ended with $rc"
    stop_bridge
  fi
  # An update was installed (pocket-ui exits 75): boot.sh starts the new program folder. Tailscale and an SSH session keep running.
  if [ "$rc" = 75 ]; then
    kill "$HWPID" "$POWERPID" "$SLIDERPID" "$NETPID" 2>/dev/null
    undo_mounts
    say "pocket-ui installed an update: restarting from the program folder"
    exit 75
  fi
  if [ "$stage" = safe ] && [ "$rc" = 0 ]; then
    # Restart normally, from the rescue page.
    stage=normal; fast=0; crashes=0
    unset POCKETUI_SAFE_REASON
    continue
  fi
  ran=$(($(date +%s) - started))
  gl_dropped=
  if [ "$ran" -lt "$FAST_END" ]; then
    fast=$((fast + 1))
    [ -n "$FBGL" ] && { say "GL: pocket-ui ended at once with the GPU on: CPU copy from now on"; drop_gl_cache; FBGL=; gl_dropped=1; }
  else fast=0; fi
  # The first black screen with the GPU on may be the GPU's (a stalled GL bridge): the CPU copy next, not a crash. A black
  # screen on the CPU copy counts.
  if [ -n "$black" ] && [ -n "$FBGL" ]; then say "GL: no picture with the GPU on: CPU copy from now on"; drop_gl_cache; FBGL=; gl_dropped=1; fi
  # A just-installed version that ends before it confirmed itself did not start: the way back, at once (give_up ends with 76).
  # Only the GPU's own way back (CPU copy) gets one more try first.
  if pending && [ -z "$gl_dropped" ]; then
    kill "$HWPID" "$POWERPID" "$SLIDERPID" "$NETPID" 2>/dev/null
    give_up crashed
  fi
  # Let the CPU copy try Safe mode too if its first start tripped the GPU fallback.
  if [ "$stage" = safe ]; then
    [ -n "$gl_dropped" ] && continue
    kill "$HWPID" "$POWERPID" "$SLIDERPID" "$NETPID" 2>/dev/null
    give_up crashed
  fi
  # A normal restart or a long run clears earlier crashes. The GPU fallback isn't itself a crash.
  if [ "$rc" = 0 ] || [ "$ran" -ge "$CRASH_RESET_SECS" ]; then crashes=0; fi
  [ "$rc" != 0 ] && [ -z "$gl_dropped" ] && crashes=$((crashes + 1))
  # A version that confirmed itself but never ran long on this card and keeps ending (three crashes, or the three quick ends
  # that would show the failure picture): the previous one instead.
  if { [ "$crashes" -ge "$MAX_FAST" ] || [ "$fast" -ge "$MAX_FAST" ]; } && unproven; then
    kill "$HWPID" "$POWERPID" "$SLIDERPID" "$NETPID" 2>/dev/null
    say "$(cat "$P/RELEASE" 2>/dev/null) keeps ending and never ran $STABLE_SECS s on this card: back to the previous version"
    mkdir -p "$D/storage/pocket-ui" && cp "$P/RELEASE" "$PENDING" 2>/dev/null
    undo_mounts
    exit 76
  fi
  # Three quick endings in a row: the picture, not a fourth try. A long run in between starts the count again.
  if [ "$fast" -ge "$MAX_FAST" ]; then
    kill "$HWPID" "$POWERPID" "$SLIDERPID" "$NETPID" 2>/dev/null
    give_up crashed
  fi
  if [ "$crashes" -ge "$MAX_FAST" ]; then
    say "pocket-ui failed $crashes times in a row (exit $rc): starting it in safe mode"
    export POCKETUI_SAFE_REASON="pocket-ui stopped $crashes times in a row (exit $rc)."
    stage=safe
  fi
  sleep 1
done
