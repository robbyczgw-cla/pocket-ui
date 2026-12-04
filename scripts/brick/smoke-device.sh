#!/bin/sh
# The device half of scripts/brick-smoke.sh (docs/TRIMUI-BRICK-SMOKE.md): runs ON the Brick (BusyBox sh, no bash, no python, no timeout, whole
# seconds only in sleep), reads the card, the services and sysfs, and with --owner-ok drives pocket-ui through its FIFO. Prints one line per check:
#   RESULT <PASS|FAIL|SKIP> <id> <detail>        CAP <name> <file> <stride> <y>        INFO <text>        DONE
# It writes only below <card>/.pocket-ui-test/smoke and /tmp, plus a per-game settings file for its own test game (removed again).
# Never: reboot, sound on, pkill; no suspend unless --allow-suspend (below). Sound (owner's rule, 04.11.): the run starts only when the speaker and jack switches are off and the
# DAC is 0 (else FAIL 0-mute and nothing else runs); a watcher puts them back off every second for the whole run (each time it had to is a FAIL);
# at the end the Brick must be muted AND dark (the power press over the FIFO, the dark state), checked. With --owner-ok the panel is kept dim
# (brick-hw bl-set, raw 3) while pocket-ui has it on: the picture checks read the framebuffer, not the light.
# The run ends with its session (30.11.2026: a run went on through a Brick suspend and kept muting): when the ssh session that
# started it is gone, after --max-seconds of wall time (suspended time counts) or on SIGPIPE/HUP, it ends its own game, stops the
# mute watcher and leaves the screen as it is (no power press without a session). The watcher ends with this script, even after
# a kill -9. --heartbeat (brick-smoke.sh): a line on stdin every few seconds; EOF or none for SMOKE_HB_GRACE s (30) = the session
# is gone, also when the TCP connection is only half open. The dark state and the wake always go over pocket-ui's FIFO words
# `dark`/`wake` (no suspend whatever sleep.json says); the power key itself is pressed only with --allow-suspend (5-power-key:
# Sleep must suspend, by the kernel's suspend counter, and wake within SMOKE_SUSPEND_WAIT s; Screen off must only darken).
# Tests: scripts/test-brick-smoke.sh runs this file against a fake tree (R=<dir> moves /sys /proc /tmp /mnt /dev below it).
#   smoke-device.sh [--owner-ok] [--allow-suspend] [--max-seconds N] [--heartbeat] [--rom FILE] [--system gb] [--expect-version V]

R=${R:-}
SYS=$R/sys; PROC=$R/proc
SDC=${SMOKE_CARD:-$R/mnt/SDCARD}
D=$SDC/pocket-ui
STATE=$D/storage/.config/pocket-ui
RUN=${SMOKE_RUN:-$R/tmp/pocket-ui}
FIFO=${SMOKE_FIFO:-$R/tmp/pocket-ui.in}
CORECMD=${SMOKE_CORECMD:-$R/tmp/pocket-core.cmd}
FB=${SMOKE_FB:-$R/dev/fb0}
BL=${SMOKE_BACKLIGHT:-$RUN/hwroot/sys/class/backlight/panel/brightness}
BATT=${SMOKE_BATTERY:-$SYS/class/power_supply/axp2202-battery}
WORK=$SDC/.pocket-ui-test/smoke
AMIXER=${SMOKE_AMIXER:-amixer}
HW=${SMOKE_HW:-$D/app/bin/brick-hw}
DIM=${SMOKE_DIM:-3}
CPUF=$SYS/devices/system/cpu/cpufreq
LEDS=$SYS/class/led_anim
STEP=${SMOKE_STEP:-1}            # seconds per wait step (the host test makes it small)
OWNER=0; ROM=; SYSTEM=gb; EXPECT=; ALLOW_SUSPEND=0; MAXS=${SMOKE_MAX:-540}; HB=0
while [ $# -gt 0 ]; do
  case $1 in
    --owner-ok) OWNER=1 ;;
    --allow-suspend) ALLOW_SUSPEND=1 ;;
    --max-seconds) MAXS=$2; shift ;;
    --heartbeat) HB=1 ;;
    --rom) ROM=$2; shift ;;
    --system) SYSTEM=$2; shift ;;
    --expect-version) EXPECT=$2; shift ;;
  esac
  shift
done

res() { printf 'RESULT %s %s %s\n' "$1" "$2" "$3"; }
info() { printf 'INFO %s\n' "$*"; }
# --- the session: the process that started this run (sshd's child on the Brick); SMOKE_SESSION for the host test
MAIN=$$; SESSION=${SMOKE_SESSION:-$PPID}
now() { s=$(date +%s); [ -z "${SMOKE_NOW_FILE:-}" ] || s=$((s + $(cat "$SMOKE_NOW_FILE" 2>/dev/null || echo 0))); echo "$s"; }   # wall time (suspend counts)
START=$(now)
HB_GRACE=${SMOKE_HB_GRACE:-30}
in_time() { [ $(( $(now) - START )) -lt "$MAXS" ]; }
hb_ok() { [ "$HB" = 0 ] || { [ ! -e "$WORK/hb.eof" ] && [ $(( $(now) - $(cat "$WORK/hb" 2>/dev/null || echo 0) )) -le "$HB_GRACE" ]; }; }
session_ok() { kill -0 "$SESSION" 2>/dev/null && in_time && hb_ok; }
why_lost() { if ! kill -0 "$SESSION" 2>/dev/null; then echo "its ssh session (pid $SESSION) is gone"
  elif ! in_time; then echo "the run took over $MAXS s (wall time, a suspend counts)"
  else echo "no heartbeat from the dev machine for over $HB_GRACE s (the connection is gone or half open)"; fi; }
LOST=
nap() {   # k steps (STEP is seconds, the host test makes it small); ends the run when its session is gone or the time is up
  sleep "$(awk -v s="$STEP" -v k="${1:-1}" 'BEGIN { print s * k }')"
  session_ok || { LOST=$(why_lost); exit 3; }
}
rd() { tr -d ' \r\n' <"$1" 2>/dev/null; }                 # a sysfs value without blanks, empty if unreadable
num() { v=$(rd "$1"); case $v in '' | *[!0-9]*) echo 0 ;; *) echo "$v" ;; esac; }

# --- processes, by looking into /proc (BusyBox ps differs between builds)
pids_of() { # comm
  for p in "$PROC"/[0-9]*; do
    [ "$(rd "$p/comm")" = "$1" ] && echo "${p##*/}"
  done
}
has_cmd() { # text that the command line must contain (arguments joined by a blank)
  for p in "$PROC"/[0-9]*; do
    [ "${p##*/}" = "$$" ] && continue
    c=$(tr '\0' ' ' <"$p/cmdline" 2>/dev/null)
    case $c in *"$1"*) return 0 ;; esac
  done
  return 1
}
ticks() { # pid -> utime+stime (clock ticks)
  s=$(sed 's/^.*) //' "$PROC/$1/stat" 2>/dev/null) || { echo 0; return; }
  set -- $s
  echo $(( ${12:-0} + ${13:-0} ))
}
game_running() { [ -n "$(pids_of pocket-core)" ]; }
bl_now() { num "$BL"; }
# --- the short power press on this card: "sleep" (a real suspend, the Brick card's default) or "screen_off"
power_key() { k=$(sed -n 's/.*"power_button"[ ]*:[ ]*"\([a-z_]*\)".*/\1/p' "$STATE/sleep.json" 2>/dev/null | head -n 1); echo "${k:-sleep}"; }
key_sleeps() { [ "$(power_key)" != screen_off ]; }
# dark/wake without suspending: pocket-ui's own FIFO words when the key would suspend, the key when it only darkens
# dark/wake never through the key: sleep.json may be unreadable or overridden by a backup (review P1), the words never suspend
go_dark() { send "$FIFO" dark; }
go_wake() { send "$FIFO" wake; }
suspends() { # the kernel's successful suspends, or nothing when this kernel does not show them
  sed -n 's/^success: *//p' "$SYS/kernel/debug/suspend_stats" 2>/dev/null | head -n 1 | grep . || tr -d ' \n' <"$SYS/power/suspend_stats/success" 2>/dev/null; }

# --- the FIFO, opened without waiting (a pocket-ui that is gone must not hang the check)
send() { # file word...
  f=$1; shift
  [ -p "$f" ] || [ -e "$f" ] || return 1
  ( echo "$*" >"$f" ) & wp=$!
  sleep "$STEP"
  kill "$wp" 2>/dev/null
  return 0
}
waitfor() { # seconds condition
  n=0
  while [ $n -lt "$1" ]; do
    eval "$2" && return 0
    if [ -n "$CLEANING" ]; then sleep "$STEP"; else nap 1; fi; n=$((n + 1))
  done
  eval "$2"
}
CLEANING=

# --- the CPU clusters
cluster_dump() { # one line per cluster: name governor max (the current speed moves, so it is not part of a comparison)
  for p in "$CPUF"/policy*; do
    [ -d "$p" ] || continue
    echo "${p##*/} $(rd "$p/scaling_governor") $(num "$p/scaling_max_freq")"
  done
}
low_freq() { # cluster dir -> its lowest available frequency
  f=$(tr ' ' '\n' <"$1/scaling_available_frequencies" 2>/dev/null | grep '^[0-9]' | sort -n | head -n 1)
  [ -n "$f" ] || f=$(num "$1/cpuinfo_min_freq")
  echo "$f"
}
# check_clusters <id> <what> <want: dark|play|menu>
check_clusters() {
  id=$1; what=$2; want=$3; bad=; seen=0; shown=
  for p in "$CPUF"/policy*; do
    [ -d "$p" ] || continue
    seen=$((seen + 1))
    g=$(rd "$p/scaling_governor"); mx=$(num "$p/scaling_max_freq"); cur=$(num "$p/scaling_cur_freq")
    top=$(num "$p/cpuinfo_max_freq"); low=$(low_freq "$p")
    shown="$shown ${p##*/}:$g,max=$((mx / 1000))MHz,now=$((cur / 1000))MHz"
    case $want in
      dark)
        [ "$g" = powersave ] || bad="$bad ${p##*/} governor $g (want powersave)"
        [ "$mx" = "$low" ] || bad="$bad ${p##*/} max $((mx / 1000)) MHz (want $((low / 1000)))"
        [ "$cur" -le "$low" ] || bad="$bad ${p##*/} runs at $((cur / 1000)) MHz" ;;
      play)
        [ "$g" = performance ] || bad="$bad ${p##*/} governor $g (want performance)"
        [ "$top" -eq 0 ] || [ "$mx" = "$top" ] || bad="$bad ${p##*/} max $((mx / 1000)) of $((top / 1000)) MHz"
        [ "$top" -eq 0 ] || [ $((cur * 2)) -ge "$top" ] || bad="$bad ${p##*/} runs at $((cur / 1000)) MHz of $((top / 1000))" ;;
      dark-menu)
        # The dark menu without a game: no game is held, so pocket-ui leaves the governor; it must rest (not performance, not pinned high).
        case $g in performance|userspace) bad="$bad ${p##*/} governor $g (want a resting one)" ;; esac
        [ "$g" = powersave ] || [ "$top" -eq 0 ] || [ "$(num "$p/scaling_min_freq")" -lt "$top" ] || bad="$bad ${p##*/} pinned at the top" ;;
      menu)
        [ "$g" != powersave ] || bad="$bad ${p##*/} governor powersave"
        [ "$top" -eq 0 ] || [ "$mx" = "$top" ] || bad="$bad ${p##*/} max capped at $((mx / 1000)) of $((top / 1000)) MHz" ;;
    esac
  done
  if [ $seen -eq 0 ]; then res SKIP "$id" "$what: no cpufreq here"
  elif [ -n "$bad" ]; then res FAIL "$id" "$what:$bad |$shown"
  else res PASS "$id" "$what:$shown"; fi
}

# --- the lights (Lights=Off must leave nothing lit)
lights_mode() { sed -n 's/.*"mode"[ ]*:[ ]*"\([a-z]*\)".*/\1/p' "$STATE/leds.json" 2>/dev/null | head -n 1; }
check_leds() { # id what
  id=$1; what=$2
  [ -d "$LEDS" ] || { res SKIP "$id" "$what: no LED driver (led_anim)"; return; }
  m=$(lights_mode); m=${m:-off}
  [ "$m" = off ] || { res SKIP "$id" "$what: Lights is '$m', not Off"; return; }
  bad=; n=0
  for f in "$LEDS"/effect_*; do
    [ -f "$f" ] || continue
    case ${f##*/} in effect_rgb_hex_* | effect_duration_* | effect_cycles_*) continue ;; esac
    n=$((n + 1))
    [ "$(num "$f")" = 0 ] || bad="$bad ${f##*/}=$(rd "$f")"
  done
  if [ -f "$LEDS/frame_hex" ]; then
    n=$((n + 1))
    [ -z "$(tr -d '0 \r\n' <"$LEDS/frame_hex" 2>/dev/null)" ] || bad="$bad frame_hex=$(head -c 40 "$LEDS/frame_hex" | tr -d '\n')"
  fi
  if [ -f "$LEDS/anim_frames_enable" ]; then n=$((n + 1)); [ "$(num "$LEDS/anim_frames_enable")" = 0 ] || bad="$bad anim_frames_enable=$(rd "$LEDS/anim_frames_enable")"; fi
  n=$((n + 1)); [ ! -f "$LEDS/effect_enable" ] || [ "$(num "$LEDS/effect_enable")" = 0 ] || bad="$bad effect_enable=$(rd "$LEDS/effect_enable")"
  for f in "$SYS"/class/leds/sunxi_led*/brightness; do
    [ -f "$f" ] || continue
    n=$((n + 1))
    [ "$(num "$f")" = 0 ] || bad="$bad ${f#$SYS/class/leds/}=$(rd "$f")"
  done
  if [ -n "$bad" ]; then res FAIL "$id" "$what: lit:$bad"; else res PASS "$id" "$what: $n values all 0 (max_scale $(rd "$LEDS/max_scale"))"; fi
}

# --- the framebuffer, read only: the page that is shown (pan "x,y"), 1024 rows
capture() { # name -> CAP line
  [ -r "$FB" ] || { info "capture $1: $FB is not readable"; return 1; }
  stride=4096; [ -r "$SYS/class/graphics/fb0/stride" ] && stride=$(num "$SYS/class/graphics/fb0/stride")
  [ "$stride" -gt 0 ] || stride=4096
  tries=0
  while [ $tries -lt 3 ]; do
    p1=$(rd "$SYS/class/graphics/fb0/pan"); y=${p1#*,}; case $y in '' | *[!0-9]*) y=0 ;; esac
    mkdir -p "$WORK/cap"
    dd if="$FB" of="$WORK/cap/$1.raw" bs="$stride" skip="$y" count=768 2>/dev/null
    p2=$(rd "$SYS/class/graphics/fb0/pan")
    [ "$p1" = "$p2" ] && break
    tries=$((tries + 1))
  done
  printf 'CAP %s %s %s %s\n' "$1" "$WORK/cap/$1.raw" "$stride" "$y"
}

# --- what is the owner's (never changes in a smoke run)
guard_list() {
  ( cd "$SDC" 2>/dev/null || exit 0
    [ ! -d Saves ] || find Saves -type f 2>/dev/null | sort | while IFS= read -r f; do md5sum "$f"; done
    [ ! -d Roms ] || find Roms -type f ! -path '*/.media/*' 2>/dev/null | sort | while IFS= read -r f; do echo "$(wc -c <"$f" | tr -d ' ') $f"; done ) >"$1" 2>/dev/null
}

# --- sound: the mixer's switches and DAC (`volume` stand-in's names); muted = both switches off and DAC 0,0
mix() { "$AMIXER" -c 0 cget name="$1" 2>/dev/null | sed -n 's/^ *: values=//p'; }
sound_state() { echo "HpSpeaker=$(mix 'HpSpeaker Switch') Headphone=$(mix 'Headphone Switch') DAC=$(mix 'DAC volume')"; }
muted() { [ "$(mix 'HpSpeaker Switch')" = off ] && [ "$(mix 'Headphone Switch')" = off ] && [ "$(mix 'DAC volume')" = 0,0 ]; }
mute_now() { for c in 'HpSpeaker Switch' 'Headphone Switch'; do "$AMIXER" -c 0 -q cset name="$c" off >/dev/null 2>&1; done; "$AMIXER" -c 0 -q cset name='DAC volume' 0,0 >/dev/null 2>&1; }

# --- clean-up on every way out: end a game we started, remove the settings file we wrote, then the Brick dark and muted (checked)
GAME=0; SETFILE=; WATCH=; HBPID=
cleanup() {
  trap - EXIT INT TERM HUP; trap "" PIPE   # in the clean-up a closed stdout must not kill us half-way
  CLEANING=1
  # No session: nobody reads stdout (a write would raise SIGPIPE again); say it in a file on the card, touch no screen.
  if [ -z "$LOST" ] && ! session_ok; then LOST=$(why_lost); fi
  # best effort: a card that went read-only must not stop the clean-up at this redirection (review P2)
  if [ -n "$LOST" ]; then if { : >>"$WORK/lost.log"; } 2>/dev/null; then exec >>"$WORK/lost.log" 2>&1; else exec >/dev/null 2>&1; fi
    echo "$(date '+%F %T') smoke-device ended: $LOST"; fi
  # our test game, also one that 'play' started but whose core is not up yet (review P1): wait for it, then end it
  if [ $GAME = 1 ]; then game_running || waitfor 40 'game_running'; if game_running; then send "$CORECMD" quit nosave; waitfor 15 '! game_running'; fi; fi
  [ -z "$SETFILE" ] || rm -f "$SETFILE" 2>/dev/null
  if [ -n "$WATCH" ]; then
    # Dark at the end: the dark state over the FIFO (a press on a dark screen would only wake it, so only when it is on); never
    # the key when it suspends (go_dark), never without a session (a Brick that just woke from a suspend is the owner's).
    if [ -z "$LOST" ] && [ "$(bl_now)" != 0 ] && [ -p "$FIFO" ]; then go_dark; waitfor 10 '[ "$(bl_now)" = 0 ]'; fi
    touch "$WORK/mute.stop"; sleep 1; kill "$WATCH" 2>/dev/null; rm -f "$WORK/watch.pid"
    muted || mute_now
    if muted; then res PASS 9-end-muted "$(sound_state)"; else res FAIL 9-end-muted "STILL NOT MUTED: $(sound_state)"; fi
    if [ -n "$LOST" ]; then res SKIP 9-end-dark "ended without its session ($LOST): the screen was left as it was"
    elif [ "$(bl_now)" = 0 ]; then res PASS 9-end-dark "backlight 0, pocket-ui in its dark state"; else res FAIL 9-end-dark "the screen is STILL ON ($(bl_now)): press the power key on the Brick"; fi
    # Still (night runs: silent, dark, still): the test games run with rumble off and nothing here writes the motor; its pin must be 0.
    m=$SYS/class/gpio/gpio227/value
    if [ ! -e "$m" ] || [ "$(num "$m")" = 0 ]; then res PASS 9-end-still "motor pin 0 (the test games ran with rumble off)"; else res FAIL 9-end-still "the motor pin reads $(rd "$m")"; fi
    n=$(grep -c . "$WORK/mute.log" 2>/dev/null); n=${n:-0}
    if [ "$n" = 0 ]; then res PASS 9-sound-stayed-off "the watcher never had to mute"; else res FAIL 9-sound-stayed-off "something switched the sound on $n time(s) during the run, muted again at once ($(tail -n 1 "$WORK/mute.log"))"; fi
  fi
  [ -z "$HBPID" ] || kill "$HBPID" 2>/dev/null   # a half-open connection never sends EOF to the reader
  [ -n "$LOST" ] || echo DONE
}
trap cleanup EXIT INT TERM
# stdout gone or a hang-up: nobody reads us any more; a further write would be one more SIGPIPE (default action: die mid-clean-up)
# exit, not cleanup: a handler that returns would resume the interrupted step after the clean-up (review P1); EXIT cleans up
trap 'LOST="its output was closed (SIGPIPE)"; exit 3' PIPE
trap 'LOST="hang-up (SIGHUP)"; exit 3' HUP
mkdir -p "$WORK"
rm -f "$WORK/hb" "$WORK/hb.eof"
if [ "$HB" = 1 ]; then
  now >"$WORK/hb"
  # an asynchronous list gets /dev/null as stdin unless redirected: hand it ours on fd 7
  exec 7<&0
  ( while read -r _; do now >"$WORK/hb"; done; : >"$WORK/hb.eof" ) <&7 &
  HBPID=$!
  exec 7<&- 0</dev/null
fi
# ============================== 0. sound off before anything, and a watcher for the whole run
if ! muted; then res FAIL 0-mute "sound is not off ($(sound_state)): nothing was run. Mute first: both switches off, DAC 0"; exit 1; fi
res PASS 0-mute "$(sound_state)"
rm -f "$WORK/mute.stop" "$WORK/mute.log"
# The watcher lives only as long as this script and its session (30.11.: one outlived its run and muted on through a suspend).
( while [ ! -e "$WORK/mute.stop" ] && kill -0 "$MAIN" 2>/dev/null && in_time; do
    muted || { echo "$(date +%H:%M:%S) $(sound_state)" >>"$WORK/mute.log"; mute_now; }
    # --owner-ok at night: the panel dim while pocket-ui has it on (the picture checks read the framebuffer)
    [ "$OWNER" = 1 ] && [ "$(bl_now)" != 0 ] && "$HW" bl-set "$DIM" >/dev/null 2>&1
    sleep 1
  done ) &
WATCH=$!; echo "$WATCH" >"$WORK/watch.pid"
guard_list "$WORK/guard.before"

# ============================== 1. the card's version
REL=$D/app/RELEASE
ver=$(head -n 1 "$REL" 2>/dev/null | tr -d '\r')
vline=$(head -n 1 "$D/app/VERSION" 2>/dev/null)
commit=$(echo "$vline" | sed -n 's/.*commit \([0-9a-f]*\).*/\1/p')
if [ -z "$ver" ]; then res FAIL 1-version "no $REL on the card"
elif [ -n "$EXPECT" ] && [ "$ver" != "$EXPECT" ]; then res FAIL 1-version "card has $ver, expected $EXPECT"
elif [ -e "$STATE/../../pocket-ui/rolled-back" ] || [ -e "$D/storage/pocket-ui/rolled-back" ]; then res FAIL 1-version "$ver, but the last update was ROLLED BACK ($(rd "$D/storage/pocket-ui/rolled-back"))"
elif [ -e "$D/storage/pocket-ui/update-pending" ]; then res FAIL 1-version "$ver is installed but never confirmed itself (update-pending)"
else res PASS 1-version "$ver (commit ${commit:-unknown})"; fi

# ============================== 2. services and the route
miss=; ok=
for pair in "pocket-ui:pocket-ui" "pocket-fb:pocket-fb"; do
  nm=${pair%%:*}
  if [ -n "$(pids_of "$nm")" ]; then ok="$ok $nm"; else miss="$miss $nm"; fi
done
if has_cmd "brick-hw watch "; then ok="$ok brick-hw-watch"; else miss="$miss brick-hw-watch"; fi
if has_cmd "brick-net watch"; then ok="$ok brick-net"; else miss="$miss brick-net"; fi
if grep -q '^tailscale.up=1' "$D/storage/.config/system/configs/system.cfg" 2>/dev/null; then
  if [ -n "$(pids_of tailscaled)" ]; then ok="$ok tailscaled"; else miss="$miss tailscaled(switched on, not running)"; fi
else
  [ -z "$(pids_of tailscaled)" ] || ok="$ok tailscaled(on)"
  info "tailscale is switched off on this card: tailscaled not required"
fi
route=$(awk 'NR>1 && $2=="00000000" {print $1; exit}' "$PROC/net/route" 2>/dev/null)
[ -n "$route" ] || miss="$miss default-route"
if [ -n "$miss" ]; then res FAIL 2-services "missing:$miss | running:$ok | route via ${route:-NONE}"
else res PASS 2-services "running:$ok | default route on ${route}"; fi

# ============================== 3. the clock in the menu
if [ "$(bl_now)" = 0 ] && [ -e "$BL" ]; then res SKIP 3-clock-menu "the screen is dark right now"
elif game_running; then res SKIP 3-clock-menu "a game is running"
else check_clusters 3-clock-menu "menu" menu; fi

# ============================== 4. the lights with Lights=Off
check_leds 4-lights "menu, Lights=Off"

# A Brick left dark (the end state of every session) is woken for 5 and 6 (dim, see above); the clean-up darkens it again.
if [ "$OWNER" = 1 ] && [ -p "$FIFO" ] && ! game_running && [ "$(bl_now)" = 0 ]; then
  go_wake
  if waitfor 10 '[ "$(bl_now)" != 0 ]'; then info "woken from the dark state for 5 and 6"; else info "did not wake from the dark state"; fi
fi
# ============================== 5. the dark screen, started the way pocket-ui does it (its FIFO)
if [ $OWNER = 0 ]; then
  res SKIP 5-dark "needs --owner-ok (the screen goes dark for ~25 s)"
elif ! [ -p "$FIFO" ]; then res FAIL 5-dark "no FIFO $FIFO: is pocket-ui running?"
elif game_running; then res SKIP 5-dark "a game is running"
elif [ "$(bl_now)" = 0 ]; then res SKIP 5-dark "the screen is dark already"
else
  before=$(cluster_dump | tr '\n' ';')
  DARKENED=1
  how="pocket-ui's FIFO 'dark' (the power key itself only with --allow-suspend)"
  go_dark
  if waitfor 10 '[ "$(bl_now)" = 0 ]'; then res PASS 5-dark-goes-dark "backlight 0 after $how"
  else res FAIL 5-dark-goes-dark "backlight still $(bl_now) 10 s after $how"; fi
  nap 3
  if game_running; then check_clusters 5-dark-clock "dark, a game waiting" dark; else check_clusters 5-dark-clock "dark menu" dark-menu; fi
  check_leds 5-dark-lights "dark, Lights=Off"
  # CPU load of ours over a window: a dark screen must leave them idle (each under 5 % of one CPU)
  hz=$(getconf CLK_TCK 2>/dev/null); hz=${hz:-100}
  win=${SMOKE_WINDOW:-6}
  names="pocket-ui pocket-fb pocket-core"; t0=;
  for n in $names; do for p in $(pids_of $n); do t0="$t0 $n:$p:$(ticks "$p")"; done; done
  sleep "$win"
  bad=; shown=
  for e in $t0; do
    n=${e%%:*}; r=${e#*:}; p=${r%%:*}; a=${r#*:}
    b=$(ticks "$p"); pct=$(( (b - a) * 100 / (hz * win) ))
    shown="$shown $n=${pct}%"
    [ "$pct" -le 5 ] || bad="$bad $n=${pct}%"
  done
  if [ -z "$t0" ]; then res FAIL 5-dark-load "no pocket-ui/pocket-fb/pocket-core process to measure"
  elif [ -n "$bad" ]; then res FAIL 5-dark-load "busy while dark:$bad (all:$shown)"
  else res PASS 5-dark-load "idle over ${win} s:$shown"; fi
  # wake: the power key again (a dark Brick card wakes only by it), or 'wake' when the key would suspend
  go_wake
  waitfor 10 '[ "$(bl_now)" != 0 ]' || { go_wake; waitfor 10 '[ "$(bl_now)" != 0 ]'; }
  if [ "$(bl_now)" != 0 ]; then DARKENED=0; res PASS 5-wake "backlight back at $(bl_now)"; else res FAIL 5-wake "still dark"; fi
  nap 3
  check_clusters 5-wake-clock "awake again" menu
  check_leds 5-wake-lights "awake again, Lights=Off"
  [ "$(cluster_dump | tr '\n' ';')" = "$before" ] || info "clusters before: $before"
  # The power key itself: only with --allow-suspend (a hand on Power; Wi-Fi and this session may drop for a while).
  # Sleep: a pass is the kernel's suspend counter one higher (a clock jump only where the kernel shows no counter) and the panel
  # lit again within SMOKE_SUSPEND_WAIT s of wall time. Screen off: Power must only darken. The run's deadline still holds.
  if [ "$ALLOW_SUSPEND" != 1 ]; then res SKIP 5-power-key "the power key is pressed only with --allow-suspend (short Power: $(power_key))"
  elif [ "$(bl_now)" = 0 ]; then res SKIP 5-power-key "the screen is dark (the wake above failed)"
  elif ! key_sleeps; then
    send "$FIFO" power
    if waitfor 10 '[ "$(bl_now)" = 0 ]'; then res PASS 5-power-key "Screen off: Power darkened the screen"; go_wake; waitfor 10 '[ "$(bl_now)" != 0 ]'
    else res FAIL 5-power-key "Screen off: the screen stayed on after Power"; fi
  else
    info "5-power-key: pressing Power (Sleep): the Brick suspends; wake it with a short press on Power"
    lim=${SMOKE_SUSPEND_WAIT:-120}; c0=$(suspends); HB_GRACE=$((HB_GRACE + lim))
    # measured from before the press: the Brick freezes right after it, inside send's own short wait
    t0=$(now); a=$t0; gap=0; woke=0
    send "$FIFO" power
    while [ $(( $(now) - t0 )) -lt "$lim" ]; do
      in_time || { LOST=$(why_lost); exit 3; }
      sleep "$STEP"; b=$(now)
      [ $((b - a)) -le 3 ] || gap=$((gap + b - a)); a=$b
      c1=$(suspends)
      if [ -n "$c0" ] && [ -n "$c1" ]; then [ "$c1" -gt "$c0" ] && [ "$(bl_now)" != 0 ] && { woke=1; break; }
      else [ "$gap" -gt 0 ] && [ "$(bl_now)" != 0 ] && { woke=1; break; }; fi
    done
    HB_GRACE=${SMOKE_HB_GRACE:-30}; session_ok || { LOST=$(why_lost); exit 3; }
    if [ -n "$c0" ] && [ -n "$c1" ]; then ev="suspend counter $c0 -> $c1"; sus=$([ "$c1" -gt "$c0" ] && echo 1 || echo 0)
    else ev="no suspend counter, clock jump ~$gap s"; sus=$([ "$gap" -gt 0 ] && echo 1 || echo 0); fi
    if [ $woke = 1 ]; then res PASS 5-power-key "suspended and woke ($ev), backlight $(bl_now), $(( $(now) - t0 )) s in all"
    elif [ "$sus" = 1 ]; then res FAIL 5-power-key "suspended ($ev) but the screen was still dark after $lim s"
    elif [ "$(bl_now)" = 0 ]; then go_wake; res FAIL 5-power-key "Power only darkened the screen ($ev): sleep.json says Sleep"
    else res FAIL 5-power-key "no suspend within $lim s after Power ($ev)"; fi
  fi
fi

# ============================== 6. a short test game: the clock in play, a picture option, Over the game
cap_ok=0
if [ $OWNER = 0 ]; then
  res SKIP 6-game "needs --owner-ok (starts a test game on the screen)"
elif [ -z "$ROM" ] || [ ! -f "$ROM" ]; then res SKIP 6-game "no test game on the Brick (--rom)"
elif ! [ -p "$FIFO" ]; then res FAIL 6-game "no FIFO $FIFO: is pocket-ui running?"
elif game_running; then res SKIP 6-game "a game is running"
elif [ "$(bl_now)" = 0 ]; then res SKIP 6-game "the screen is dark"
else
  pct=$(num "$BATT/capacity")
  if [ -e "$BATT/capacity" ] && [ "$pct" -lt 20 ]; then res SKIP 6-game "battery at $pct % (below 20 %)"
  else
    stem=${ROM##*/}; stem=${stem%.*}
    SETFILE=$STATE/game-settings/$SYSTEM/$stem.json
    mkdir -p "$STATE/game-settings/$SYSTEM"
    gl_line=$(grep 'GL: ' "$D/logs/boot.log" 2>/dev/null | tail -n 1)
    info "bridge: ${gl_line:-no GL line in boot.log}"
    pre=$(cluster_dump | tr '\n' ';')
    # run <name> <settings json> [second capture]
    run_game() {
      printf '%s\n' "$2" >"$SETFILE"
      GAME=1
      send "$FIFO" play "$SYSTEM" "$ROM"
      if ! waitfor 40 'game_running'; then
        res FAIL "6-start-$1" "pocket-core did not start within 40 s (a pocket-ui without the FIFO 'play' command, or the game failed: see logs/boot.log)"
        GAME=0; return 1
      fi
      nap 10
      game_running || { res FAIL "6-start-$1" "the game ended by itself"; GAME=0; return 1; }
      [ "$1" != A ] || check_clusters 6-game-clock "in the game" play
      capture "$1"
      [ "$3" != twice ] || { nap 2; capture "${1}2"; }
      send "$CORECMD" quit nosave
      waitfor 20 '! game_running' || { res FAIL "6-end-$1" "the game did not end within 20 s"; return 1; }
      GAME=0
      nap 3
      return 0
    }
    if run_game A '{"scaling":"native","effect":"none","sharpness":"sharp","show_fps":"off","rumble":"off"}' twice; then
      cap_ok=1
      run_game B '{"scaling":"fullscreen","effect":"none","sharpness":"sharp","show_fps":"off","rumble":"off"}'
      run_game C '{"scaling":"native","effect":"scanlines","sharpness":"sharp","show_fps":"off","rumble":"off"}'
      run_game D '{"scaling":"native","effect":"none","sharpness":"sharp","show_fps":"fps","rumble":"off"}'
      post=$(cluster_dump | tr '\n' ';')
      if [ "$post" = "$pre" ]; then res PASS 6-end-clock "after the games the clock is as before: $post"
      else check_clusters 6-end-clock "after the games (before: $pre)" menu; fi
    fi
  fi
fi

# ============================== 7. the owner's files
guard_list "$WORK/guard.after"
if cmp -s "$WORK/guard.before" "$WORK/guard.after"; then res PASS 7-owner-files "Saves (md5) and Roms (name+size), $(wc -l <"$WORK/guard.after" | tr -d ' ') files, same as before"
else res FAIL 7-owner-files "CHANGED: $(diff "$WORK/guard.before" "$WORK/guard.after" | grep '^[<>]' | head -n 5 | tr '\n' ';')"; fi
rm -f "$WORK/guard.before" "$WORK/guard.after"
[ "$cap_ok" = 1 ] && echo "CAPS ready"
exit 0
