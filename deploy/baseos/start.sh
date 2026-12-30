#!/bin/sh
# Launcher for pocket-ui on BaseOS (Anbernic H700).
# Installed at <card>/pocket-ui/app/start.sh. BaseOS runs <card>/System/launch_frontend.sh, which runs the card's fixed
# pocket-ui/start.sh (deploy/brick/boot.sh: finishes or undoes an interrupted update swap, takes a failed update back), which
# runs this file. Uses unshare -m + tmpfs root view + chroot so BaseOS's read-only `/` stays untouched while /storage points
# cleanly to the card's folders.
#
# Exit codes for boot.sh: 75 pocket-ui installed an update (start the new app/), 76 the version in app/ does not start (take
# app.previous back), anything else ends the frontend session and BaseOS starts it again.
#
# What it guards:
#   - every mount and folder the games, saves and cores depend on: a failure stops before pocket-ui starts (never saves in a
#     folder that a later start would hide), with the reason in logs/boot.log and on BaseOS's own splash
#   - the screen bridge (pocket-fb): it has to be alive with both sockets; GL that fails falls back to the CPU copy
#   - a second card (TF2) with games only: the card's image hook (pocket-cards.sh) keeps this card on /mnt/sdcard and mounts
#     TF2 beside it (/run/pocket-ui-tf2 names where); games and saves then come from TF2, settings stay here
# Plain sh (BusyBox 1.36.1 ash). Test hooks: BASEOS_* variables below move every path (scripts/test-baseos.py).
set -u

ENTRY=${1:-baseos}
UNSHARE=${BASEOS_UNSHARE:-unshare}
CHROOT=${BASEOS_CHROOT:-chroot}
MOUNT=${BASEOS_MOUNT:-mount}
MKDIR=${BASEOS_MKDIR:-mkdir}
ROOTFS=${BASEOS_ROOT:-/}
FB=${BASEOS_FB:-/dev/fb0}
SPLASH=${BASEOS_SPLASH:-/usr/bin/baseos-splash}
FAIL_HOLD=${BASEOS_FAIL_HOLD:-30}     # seconds a failure stays on screen before BaseOS starts the session again
FAST_END=${BASEOS_FAST_END:-20}       # a pocket-ui that ends with an error within this many seconds did not start
MAX_FAST=${BASEOS_MAX_FAST:-3}
STABLE_SECS=${BASEOS_STABLE_SECS:-120} # a run this long makes its version the card's known good one
FB_WAIT=${BASEOS_FB_WAIT:-500}         # x 0.02 s for the bridge's two sockets
GL_PROBE_SECS=${BASEOS_GL_PROBE_SECS:-15}
HDMI_POLL_SECS=${BASEOS_HDMI_POLL_SECS:-1}
HDMI_DEBOUNCE_SECS=${BASEOS_HDMI_DEBOUNCE_SECS:-0.4}
PANEL_RESET=${BASEOS_PANEL_RESET:-/sys/kernel/baseos_panel/reset}
PANEL_UNSAFE=${BASEOS_PANEL_UNSAFE:-${PANEL_RESET%/reset}/allow_unsafe}
DISP_SYS=${BASEOS_DISP_SYS:-/sys/class/disp/disp/attr/sys}
reset_panel_refresh() {
  [ -w "$PANEL_RESET" ] || return 0
  if [ -r "$PANEL_UNSAFE" ]; then
    _u=
    IFS= read -r _u <"$PANEL_UNSAFE" 2>/dev/null || :
    [ "$_u" = 1 ] && return 0
  fi
  [ -r "$DISP_SYS" ] || return 0
  case "$(cat "$DISP_SYS" 2>/dev/null || :)" in
    *"hdmi output"*) return 0 ;;
    *"lcd output"*) ;;
    *) return 0 ;;
  esac
  printf '1\n' >"$PANEL_RESET" 2>/dev/null || :
}

# Log lines carry the kernel's uptime (no fork per line: `date` cost ~15 forks a boot on the A53); the wall clock is in the
# boot header once. BOOT_MARK lines time the start from power-on (BaseOS's own split is in the header).
up() { _up=?; IFS=' ' read -r _up _ </proc/uptime 2>/dev/null || :; }
say() { up; printf '[+%ss] %s\n' "$_up" "$*" >>"$LOG" 2>/dev/null; }
tmark() { up; printf '[+%ss] BOOT_MARK %s%s\n' "$_up" "$1" "${2:+ $2}" >>"$LOG" 2>/dev/null; }
# A one-line file's first line, without a fork (empty when it is missing).
first_line() { _l=; [ -r "$1" ] && IFS= read -r _l <"$1" 2>/dev/null; _l=${_l%"$(printf '\r')"}; printf '%s' "$_l"; }
release() { printf '%s\n' "${APP_REL:-unknown}"; }
# A version an update just installed that has not shown its first picture yet (update-pending names it).
pending() { [ -f "$PENDING" ] && [ "$(first_line "$PENDING")" = "$APP_REL" ]; }
# The version in app/ never ran STABLE_SECS on this card, and there is one to go back to.
unproven() { [ -f "$D/app.previous/start.sh" ] && [ "$(first_line "$KNOWN_GOOD")" != "$APP_REL" ]; }
stop_helpers() {
  for p in ${HDMIPID:-} ${KGPID:-} ${FBPID:-} ${HWPID:-} ${POWERPID:-}; do kill "$p" 2>/dev/null; done
  HDMIPID= KGPID= FBPID= HWPID= POWERPID=
  [ "${HDMI_ACTIVE:-0}" = 0 ] && reset_panel_refresh
}
# Stops before or instead of pocket-ui: the reason in the log and on BaseOS's splash, held FAIL_HOLD seconds so BaseOS does not
# start the session again in a tight loop. A just-installed version stops at once instead (76): boot.sh takes the previous back.
fail_hold() { # reason (log), short text (splash)
  say "STOP: $1"
  stop_helpers
  # A TV that would not take the picture is no fault of the version: never take an update back for it.
  if [ "${HDMI_TROUBLE:-0}" = 1 ]; then
    say "the stop came with the TV output: the version stays (unplug the cable and start again)"
  elif pending; then
    say "$APP_REL was just installed and did not start: back to the previous version"
    exit 76
  fi
  [ -x "$SPLASH" ] && "$SPLASH" --important -1 "POCKET-UI: $2" >/dev/null 2>&1
  if [ -x "$P/bin/brick-hw" ]; then
    # The player can still switch off with a long press while the message shows.
    BRICK_POWER_CMD=/usr/sbin/poweroff BRICK_POWER_LOG="$LOG" "$P/bin/brick-hw" power-watch 6 >>"$LOG" 2>&1 &
    POWERPID=$!
  fi
  sleep "$FAIL_HOLD"
  stop_helpers
  exit 3
}

if [ "$ENTRY" != "--inside" ]; then
  CARD=${BASEOS_CARD:-$(cd "$(dirname "$0")/../.." && pwd)}
  D=$CARD/pocket-ui
  P=$D/app
  APP_REL=
  IFS= read -r APP_REL <"$P/RELEASE" 2>/dev/null || IFS= read -r APP_REL <"$P/VERSION" 2>/dev/null || :
  APP_REL=${APP_REL%"$(printf '\r')"}
  APP_REL=${APP_REL:-unknown}
  RUN=${BASEOS_RUN:-/tmp/pocket-ui-baseos}
  LOG=$D/logs/boot.log
  PENDING=$D/storage/pocket-ui/update-pending
  KNOWN_GOOD=$D/storage/pocket-ui/known-good
  mkdir -p "$D/logs" "$RUN"
  # When the boot before last wrote to the card's logs, kept as the times of empty files before this start adds its first
  # line: a boot that ended without a clean shutdown is dated by them (src/logs.rs, POCKETUI_LAST_LOGS). Once per boot ($RUN is
  # in RAM): a second start in the same boot must not take this boot's own lines for the last one's.
  if [ ! -e "$RUN/last-logs" ] && mkdir "$RUN/last-logs" 2>/dev/null; then
    for f in boot.log bluetooth.log; do
      # An empty one was made or cut off without a word in it (a card that lost its last writes): the half before it counts.
      for g in "$f" "$f.old"; do
        [ -s "$D/logs/$g" ] && touch -r "$D/logs/$g" "$RUN/last-logs/$f" 2>/dev/null && break
      done
    done
  fi
  [ -f "$LOG" ] && [ "$(wc -c <"$LOG" 2>/dev/null || echo 0)" -gt 200000 ] && mv -f "$LOG" "$LOG.old"
  # Everything this script and its helpers print lands in the card's log (readable on any computer), not only in
  # BaseOS's /tmp/generic.log, which is gone after a restart.
  exec >>"$LOG" 2>&1

  # Map BaseOS BASEOS_TARGET -> pocket-ui POCKETUI_DEVICE (assets/data/devices.toml) and the panel's size (fb0).
  TARGET=${BASEOS_TARGET:-rg35xxplus}
  case "$TARGET" in
    rg28xx)     DEVICE=rg28xx      SCREEN=480x640 ;;
    rg34xx)     DEVICE=rg34xx      SCREEN=720x480 ;;
    rg34xxsp)   DEVICE=rg34xx-sp   SCREEN=720x480 ;;
    rg35xxplus) DEVICE=rg35xx-plus SCREEN=640x480 ;;
    rg35xxh)    DEVICE=rg35xx-h    SCREEN=640x480 ;;
    rg35xxpro)  DEVICE=rg35xx-pro  SCREEN=640x480 ;;
    rg35xxsp)   DEVICE=rg35xx-sp   SCREEN=640x480 ;;
    rg40xxh)    DEVICE=rg40xx-h    SCREEN=640x480 ;;
    rg40xxv)    DEVICE=rg40xx-v    SCREEN=640x480 ;;
    rgcubexx)   DEVICE=rgcubexx    SCREEN=720x720 ;;
    rgsp)       DEVICE=rg-sp       SCREEN=720x480 ;;
    *)          DEVICE=rg35xx-plus SCREEN=640x480 ;;
  esac
  # The RG35XX 2024 boots BaseOS's Plus image and is told apart by nothing safe at boot. A player names it once:
  # `rg35xx-2024` in pocket-ui/device (no radio, its own name in About).
  if [ "$TARGET" = rg35xxplus ] && [ -f "$D/device" ] && [ "$(first_line "$D/device" | tr -d ' ')" = rg35xx-2024 ]; then
    DEVICE=rg35xx-2024
  fi

  TURN= PANEL=
  if [ "${BASEOS_PANEL_ROTATION_CCW:-0}" = 90 ] || [ "$TARGET" = rg28xx ]; then
    TURN=ccw
    PANEL=480x640
  fi

  # On clamshell SP targets, clear axp2202 os_sleep so opening the lid wakes directly without pressing Power.
  OS_SLEEP=${BASEOS_OS_SLEEP:-/sys/class/power_supply/axp2202-battery/os_sleep}
  case "$TARGET" in
    rg35xxsp|rg34xxsp|rgsp)
      [ -w "$OS_SLEEP" ] && printf '0' >"$OS_SLEEP" 2>/dev/null || :
      ;;
  esac

  # A second card with games only (TF2): the image's card hook mounted it beside this one and wrote where.
  TF2=$(first_line "${BASEOS_TF2_FILE:-/run/pocket-ui-tf2}")
  if [ -n "$TF2" ] && { [ ! -d "$TF2" ] || [ "$TF2" = "$CARD" ]; }; then
    say "TF2: $TF2 is not a folder: games and saves stay on this card"
    TF2=
  fi
  # A 2-partition ROCKNIX SD card in TF2: pocket-cards.sh mounted its ext4 storage strictly read-only for migration.
  ROCKNIX_TF2=$(first_line "${BASEOS_ROCKNIX_TF2_FILE:-/run/pocket-ui-rocknix-tf2}")
  if [ -n "$ROCKNIX_TF2" ] && { [ ! -d "$ROCKNIX_TF2" ] || [ "$ROCKNIX_TF2" = "$CARD" ]; }; then
    say "ROCKNIX TF2: $ROCKNIX_TF2 is not a folder; ignoring"
    ROCKNIX_TF2=
  fi

  say "=== BaseOS boot: target=$TARGET device=$DEVICE rot=${BASEOS_PANEL_ROTATION_CCW:-0} BaseOS=${BASEOS_VERSION:-?} app=$APP_REL entry=$ENTRY at $(date '+%Y-%m-%d %H:%M:%S' 2>/dev/null) ==="
  [ -r /run/boot-clock-handoff ] && tmark baseos_handoff "$(first_line /run/boot-clock-handoff)"
  tmark start_enter
  # The random generator ready now instead of ~8 s after power-on (kernel 4.9, no hardware generator): the window
  # system's first hash tables wait for it. brick-hw counts the seed BaseOS keeps across boots and renews it.
  [ -x "$P/bin/brick-hw" ] && "$P/bin/brick-hw" seed-rng "${BASEOS_RANDOM_SEED:-/data/random-seed}" >>"$LOG" 2>&1
  tmark rng_ready "rc=$?"
  BASE_SCREEN=$SCREEN BASE_TURN=$TURN BASE_PANEL=$PANEL
  export BASEOS_TARGET="$TARGET"
  export APP_REL CARD D P RUN LOG PENDING KNOWN_GOOD DEVICE SCREEN TURN PANEL BASE_SCREEN BASE_TURN BASE_PANEL TF2 ROCKNIX_TF2 UNSHARE CHROOT MOUNT MKDIR ROOTFS FB
  exec "$UNSHARE" -m /bin/sh "$P/start.sh" --inside
  say "could not enter a private mount namespace ($UNSHARE -m)"
  exit 1
fi

STATE=$D/storage/.config/pocket-ui
VIEW=$RUN/view
HW=$RUN/hwroot
WL=$RUN/wayland-0
IPC=$RUN/sway.sock
HDMIPID= KGPID= FBPID= HWPID= POWERPID=

# Folders pocket-ui needs: the missing ones made in one mkdir (no fork when all are there), or the start stops here
# with the name of the one that is not.
need_dir() {
  _miss=
  for dir in "$@"; do [ -d "$dir" ] || _miss=1; done
  [ -z "$_miss" ] && return 0
  "$MKDIR" -p "$@" 2>>"$LOG"
  for dir in "$@"; do
    [ -d "$dir" ] || fail_hold "could not create $dir" "CARD FOLDER ERROR, SEE BOOT.LOG"
  done
}
# A mount pocket-ui needs (what, then mount's arguments): done, or the start stops before pocket-ui with source and target.
need_mount() {
  what=$1; shift
  "$MOUNT" "$@" 2>>"$LOG" || fail_hold "could not mount $what ($MOUNT $*)" "CARD MOUNT ERROR, SEE BOOT.LOG"
}

need_dir "$D/storage/roms" "$D/storage/.config/pocket-ui" "$D/storage/.config/emulationstation" \
  "$D/storage/.config/system/configs" "$D/storage/.cache" \
  "$D/storage/pocket-ui" "$D/storage/cores" "$D/storage/home" \
  "$CARD/Roms" "$CARD/Roms/bios" "$CARD/Saves/savestates" "$VIEW" "$HW"

# Whether a folder takes a file: a new file of our own (created exclusively, so never an existing file or a link someone
# left there), with a little data in it (a full card with a free directory entry takes an empty file), removed again.
# Only that file is ever removed.
writable_dir() { # folder
  _probe=$1/.pocket-rw-probe.$$.${_up%.*}${_up#*.}
  ( set -C; printf 'pocket-ui write test, safe to delete\n' >"$_probe" ) 2>>"$LOG" || return 1
  if [ -f "$_probe" ] && [ ! -L "$_probe" ] && [ -s "$_probe" ]; then
    rm -f "$_probe" 2>>"$LOG"
    return 0
  fi
  return 1
}

# Which card holds the games and saves: TF2 when the hook mounted one and it is writable, else this card (both, never a mix).
GAMES=$CARD
if [ -n "${TF2:-}" ]; then
  up
  if "$MKDIR" -p "$TF2/Roms" "$TF2/Saves/savestates" 2>>"$LOG" && [ -d "$TF2/Roms" ] && [ -d "$TF2/Saves/savestates" ] &&
     writable_dir "$TF2/Saves"; then
    GAMES=$TF2
    say "cards: games and saves from TF2 ($TF2/Roms, $TF2/Saves), pocket-ui and its settings on TF1 ($CARD)"
  else
    say "cards: TF2 ($TF2) takes no Roms/Saves folders (read only?): games and saves stay on TF1"
  fi
fi

# 0. Seed bundled PSP/ScummVM BIOS engine data into Roms/bios on standalone ZIP installs and updates.
#    Checked once per release via .pocket-ui-data; unchanged files are never rewritten.
BIOS_SRC=
if [ -d "$P/bios-data" ] && [ ! -L "$P/bios-data" ]; then
  if [ -d "$P/bios-data/bios" ] && [ ! -L "$P/bios-data/bios" ] && [ ! -d "$P/bios-data/PPSSPP" ] && [ ! -d "$P/bios-data/scummvm" ]; then
    BIOS_SRC="$P/bios-data/bios"
  else
    BIOS_SRC="$P/bios-data"
  fi
fi
SEED_REL=$APP_REL
SEED_MARK="$CARD/Roms/bios/.pocket-ui-data"
SEED_HAVE=
if [ -f "$SEED_MARK" ] && [ ! -L "$SEED_MARK" ]; then
  SEED_HAVE=$(first_line "$SEED_MARK")
fi
if [ -n "$BIOS_SRC" ] && [ -x "$P/bin/pocket-ui" ] && [ "$SEED_HAVE" != "$SEED_REL" ]; then
  seed_bios() {
    LD_LIBRARY_PATH="$P/lib:/usr/lib:/usr/lib/aarch64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
      "$P/bin/pocket-ui" --brick-seed-data "$BIOS_SRC" "$CARD/Roms/bios" "$SEED_REL" >>"$LOG" 2>&1
  }
  if seed_bios || { say "BIOS-folder data: retrying once in 1 s"; sleep 1; seed_bios; }; then
    say "BIOS-folder data ($SEED_REL) seeded into Roms/bios"
  else
    say "BIOS-folder data seeding failed (continuing startup)"
  fi
fi
if [ -n "$BIOS_SRC" ] && [ ! -L "$P/bios-data" ] && [ ! -L "$BIOS_SRC" ] && [ -d "$BIOS_SRC/PPSSPP" ] && [ ! -L "$BIOS_SRC/PPSSPP" ]; then
  export POCKETUI_PPSSPP_ASSETS="$BIOS_SRC/PPSSPP"
fi

# 1. Build private mount view over read-only BaseOS root
need_mount "the root view" -t tmpfs -o mode=0755 pocket-view "$VIEW"
# The view's folders in one mkdir, then the binds.
VIEW_DIRS=
for d in bin data dev etc lib media mnt proc root run sbin sys tmp usr var; do
  src="${ROOTFS%/}/$d"
  [ ! -L "$src" ] && [ -d "$src" ] && VIEW_DIRS="$VIEW_DIRS $VIEW/$d"
done
# shellcheck disable=SC2086
[ -z "$VIEW_DIRS" ] || need_dir $VIEW_DIRS
for d in bin data dev etc lib media mnt proc root run sbin sys tmp usr var; do
  src="${ROOTFS%/}/$d"
  if [ -L "$src" ]; then
    ln -s "$(readlink "$src")" "$VIEW/$d" 2>>"$LOG" || fail_hold "could not link /$d into the view" "CARD MOUNT ERROR, SEE BOOT.LOG"
    continue
  fi
  [ -d "$src" ] || continue
  if [ "$d" = tmp ]; then
    need_mount "/$d" --bind "$src" "$VIEW/$d"
  else
    need_mount "/$d" --rbind "$src" "$VIEW/$d"
  fi
done

# 2. Bind /storage inside view to card folders. Games, saves and cores are required: without the save bind the states would
#    land in Roms/savestates and a later start would hide them behind the bind.
need_dir "$VIEW/storage"
need_mount "/storage <- $D/storage" --bind "$D/storage" "$VIEW/storage"
need_mount "/storage/roms <- $GAMES/Roms" --bind "$GAMES/Roms" "$VIEW/storage/roms"
need_dir "$VIEW/storage/roms/savestates" "$VIEW/storage/cores"
need_mount "/storage/roms/savestates <- $GAMES/Saves/savestates" --bind "$GAMES/Saves/savestates" "$VIEW/storage/roms/savestates"
need_mount "/storage/cores <- $P/cores" --bind "$P/cores" "$VIEW/storage/cores"
# Games on TF2: the PSP and ScummVM engine data this card carries in Roms/bios, unless TF2 has its own.
# Refuse symlinks at every level on both cards so bind-mounting can never escape Roms/bios.
is_real_dir() { [ -d "$1" ] && [ ! -L "$1" ]; }
if [ "$GAMES" != "$CARD" ]; then
  for e in PPSSPP scummvm; do
    if ! is_real_dir "$CARD/Roms" || ! is_real_dir "$CARD/Roms/bios" || ! is_real_dir "$CARD/Roms/bios/$e"; then
      continue
    fi
    if ! is_real_dir "$GAMES/Roms" || { [ -e "$GAMES/Roms/bios" ] && ! is_real_dir "$GAMES/Roms/bios"; } ||
       { [ -e "$GAMES/Roms/bios/$e" ] && ! is_real_dir "$GAMES/Roms/bios/$e"; }; then
      say "cards: refusing symlink on TF2 Roms/bios/$e"
      continue
    fi
    [ -z "$(ls -A "$GAMES/Roms/bios/$e" 2>/dev/null)" ] || continue
    if "$MKDIR" -p "$GAMES/Roms/bios/$e" 2>>"$LOG" &&
       is_real_dir "$CARD/Roms/bios/$e" && is_real_dir "$GAMES/Roms/bios/$e" &&
       "$MOUNT" --bind "$CARD/Roms/bios/$e" "$VIEW/storage/roms/bios/$e" 2>>"$LOG"; then
      say "cards: Roms/bios/$e from TF1"
    else
      say "cards: could not show TF1's Roms/bios/$e on TF2 (PSP/ScummVM need their own copy there)"
    fi
  done
fi
# ROCKNIX SD in TF2: expose its ext4 storage strictly read-only inside the view so migration can read it safely.
if [ -n "${ROCKNIX_TF2:-}" ] && [ -d "$ROCKNIX_TF2" ]; then
  need_dir "$VIEW/run/pocket-rocknix-tf2"
  if "$MOUNT" --bind "$ROCKNIX_TF2" "$VIEW/run/pocket-rocknix-tf2" 2>>"$LOG" &&
     "$MOUNT" -o remount,ro,bind "$VIEW/run/pocket-rocknix-tf2" 2>>"$LOG"; then
    say "cards: ROCKNIX TF2 bound read-only at /run/pocket-rocknix-tf2"
  else
    say "cards: could not bind ROCKNIX TF2 ($ROCKNIX_TF2) read-only into view"
  fi
fi

UHOME=$D/storage/home
# Copied only when missing or different: es_systems.cfg keeps its time stamp, so pocket-ui's library cache (keyed on it)
# holds across boots instead of a full card scan before the first picture at every start.
copy_changed() { # from to
  [ -f "$1" ] || return 0
  cmp -s "$1" "$2" 2>/dev/null && return 0
  cp -f "$1" "$2.new" 2>>"$LOG" && mv -f "$2.new" "$2" 2>>"$LOG" || { rm -f "$2.new"; say "could not copy $1 to $2"; }
}
copy_changed "$P/asoundrc" "$UHOME/.asoundrc"
copy_changed "$P/es_systems.cfg" "$D/storage/.config/emulationstation/es_systems.cfg"

tmark mounts_ready

# Create missing per-system folders under $GAMES/Roms from es_systems.cfg (single source of truth).
# Runs after all required mounts and need_dir calls so a nearly full card never blocks the save bind mount.
# Zero mkdir forks when all folders already exist; failures are logged and never block startup.
ensure_rom_dirs() {
  [ -r "$P/es_systems.cfg" ] || return 0
  _rom_root=$GAMES/Roms
  _seen=' '
  set --
  while IFS= read -r _line || [ -n "$_line" ]; do
    _rest=$_line
    while :; do
      case "$_rest" in
        *'<path>/storage/roms/'*'</path>'*)
          _rest=${_rest#*'<path>/storage/roms/'}
          _sys=${_rest%%'</path>'*}
          _rest=${_rest#*'</path>'}
          case "$_sys" in
            ''|.|..|*'..'*|-*|*[!A-Za-z0-9._-]*) continue ;;
          esac
          case "$_seen" in
            *" $_sys "*) continue ;;
          esac
          _seen="$_seen$_sys "
          [ -d "$_rom_root/$_sys" ] || set -- "$@" "$_rom_root/$_sys"
          ;;
        *) break ;;
      esac
    done
  done <"$P/es_systems.cfg"
  [ $# -eq 0 ] && return 0
  if ! "$MKDIR" -p -- "$@" 2>>"$LOG"; then
    say "could not create all ROM system folders under $_rom_root (continuing startup)"
  fi
}
ensure_rom_dirs

# 3. Hardware seam ($POCKETUI_HW_ROOT)
rm -rf "$HW"
mkdir -p "$HW/sys/class/backlight" "$HW/sys/class/power_supply" "$HW/usr/bin" \
  "$HW/run/systemd/system" "$HW/storage" "$HW/etc" "$HW/usr/share"
ln -s /sys/class/power_supply/axp2202-battery "$HW/sys/class/power_supply/battery"
[ -e "${ROOTFS%/}/sys/class/power_supply/axp2202-usb" ] && ln -s /sys/class/power_supply/axp2202-usb "$HW/sys/class/power_supply/axp2202-usb"
[ -e "${ROOTFS%/}/sys/class/power_supply/axp2202-ac" ]  && ln -s /sys/class/power_supply/axp2202-ac  "$HW/sys/class/power_supply/axp2202-ac"
ln -s /sys/class/rfkill "$HW/sys/class/rfkill"
ln -s /usr/share/zoneinfo "$HW/usr/share/zoneinfo"
ln -s /run/localtime "$HW/etc/localtime"
ln -s "$D/storage/.config" "$HW/storage/.config"
# Bluetooth: pocket-ui's own service only where this board and this BaseOS have it (no pretend switch on the RG28XX or
# the RG35XX 2024; system_ctl::RealHw::has_bluetooth looks for these links).
BT_HW=0
POCKETUI_DEVICE=$DEVICE "$P/hwroot/usr/bin/brick-bluetooth" available 2>/dev/null && BT_HW=1
# Remote access (dropbear) and Tailscale need the network: only boards with a Wi-Fi chip get them (not the RG28XX, not the
# RG35XX 2024), and only with their programs in the card's bin/ (remote::brick_card, tailscale::brick_card, baseos::hides).
case "$DEVICE" in rg28xx|rg35xx-2024) WIFI_HW=0 ;; *) WIFI_HW=${BASEOS_WIFI:-1} ;; esac
NET_HW=0
SYNC_HW=0
[ "$WIFI_HW" = 1 ] && [ -x "$P/bin/dropbearmulti" ] && SSH_HW=1 || SSH_HW=0
[ "$WIFI_HW" = 1 ] && [ -x "$P/bin/tailscale" ] && [ -x "$P/bin/tailscaled" ] && NET_HW=1
[ "$WIFI_HW" = 1 ] && [ -x "$P/bin/syncthing" ] && SYNC_HW=1
for f in "$P"/hwroot/usr/bin/*; do
  [ -e "$f" ] || continue
  case "${f##*/}" in
    brick-bluetooth|brick-bluetoothctl) [ "$BT_HW" = 1 ] || continue ;;
    brick-ssh) [ "$SSH_HW" = 1 ] || continue ;;
    brick-tailscale|tailscale) [ "$NET_HW" = 1 ] || continue ;;
    brick-syncthing) [ "$SYNC_HW" = 1 ] || continue ;;
  esac
  ln -s "$f" "$HW/usr/bin/${f##*/}"
done

export LD_LIBRARY_PATH="$P/lib:/usr/lib:/usr/lib/aarch64-linux-gnu"
export PATH="$HW/usr/bin:/usr/sbin:/usr/bin:/sbin:/bin"
export WAYLAND_DISPLAY="$WL" SWAYSOCK="$IPC" XDG_RUNTIME_DIR="$RUN" HOME=/storage/home
export POCKETUI_HOST=baseos POCKETUI_DEVICE="$DEVICE" POCKETUI_H700_SUSPEND_MODE=inherit
export POCKETUI_HW_ROOT="$HW" POCKETUI_BACKLIGHT="$HW/sys/class/backlight/panel"
export POCKETUI_BATTERY="$HW/sys/class/power_supply/battery"
export POCKETUI_POWER_KEY=1 POCKET_CORE_SOFTWARE=1 POCKET_CORE_BRICK_DIRECT=0
export POCKETUI_HOST_BIN="$P/bin/pocket-core" POCKETUI_CORES=/storage/cores
export POCKETUI_BRICK_CARD="$D" BRICK_FB="$P/bin/pocket-fb"
export BRICK_WPA_SOCKETS=/run/wpa_supplicant
export BASEOS_STATE="$STATE" BASEOS_RUN="$RUN" BASEOS_HW="$P/bin/brick-hw" BASEOS_LOG="$LOG"
# Bluetooth keeps every step and failure on the card (pocket-ui drops the helper's output; $RUN is gone after a restart).
export BASEOS_BT_LOG="$D/logs/bluetooth.log"
export POCKETUI_LAST_LOGS="$RUN/last-logs"
export BRICK_STATE="$STATE" BRICK_HW="$P/bin/brick-hw" BRICK_RUN="$RUN"
export POCKETUI_BRICK_BLUETOOTHCTL="$HW/usr/bin/brick-bluetoothctl"
# Remote access and Tailscale are the Brick card's helpers (brick-ssh, brick-tailscale): the card's dropbear and tailscaled, the
# login and host key on the card, the daemon's socket and state in $RUN; the node is called pocket-<model> in the tailnet.
export BRICK_APP="$P" BRICK_DATA="$D" BRICK_TS_HOSTNAME="pocket-$DEVICE"
export BRICK_CARD="$CARD"
export BRICK_PORTMASTER_DATA="$D/portmaster"
export BRICK_PORTMASTER_HOME="$D/portmaster/current/PortMaster"
export BRICK_PORTMASTER_RUNTIME="$D/portmaster/current/runtime"
export BRICK_PORTMASTER_HELPER="$P/bin/portmaster"
export BRICK_PORTMASTER_RUN="$P/bin/portmaster-run"
export BRICK_PICO8_RUN="$P/bin/pico8-run"
export BRICK_PORTS_DIR="/storage/roms/ports"
export BRICK_PORTMASTER_CURL="/usr/bin/curl"
export BRICK_FIRMWARE="/usr"
export POCKETUI_TAILSCALE="$HW/usr/bin/tailscale" POCKETUI_TAILSCALED_SOCKET="$RUN/tailscaled.sock"
export POCKETUI_TS_PROXY="http://127.0.0.1:1055"
# A private test card names its own update list (a file:// feed or a test server); otherwise the signed BaseOS channel.
if [ -s "$D/update-url" ]; then
  POCKETUI_BASEOS_UPDATE_URL=$(head -n 1 "$D/update-url" | tr -d '\r')
  export POCKETUI_BASEOS_UPDATE_URL
fi

# 4. Backlight bridge (/dev/disp ioctl) + 6 s emergency power hold + HDMI switch/guard + ALSA restore
#    TV output is on by default (opt out with POCKET_BASEOS_HDMI=0): baseos-hdmi only switches when
#    HPD is connected, dispdbg confirms hdmi output, fb0 resizes to 1280x720, and the DE2 scanout
#    layer sticks; any error rolls back cleanly to the built-in LCD, backlight, and audiocodec.
HDMI_ENABLED=1
[ "${POCKET_BASEOS_HDMI:-1}" = 0 ] && HDMI_ENABLED=0
HDMI_ACTIVE=0
HDMI_FAILED_PLUG=0
# The TV took part in this start: a failure now is the cable's, not the version's (no GL lock, no update taken back).
HDMI_TROUBLE=0
HDMI_SWITCH_FILE=$RUN/hdmi-switch
HDMI_CMD=$HW/usr/bin/baseos-hdmi
rm -f "$HDMI_SWITCH_FILE" "$HDMI_SWITCH_FILE.tmp"
on_lcd() { HDMI_ACTIVE=0; TURN=$BASE_TURN; PANEL=$BASE_PANEL; SCREEN=$BASE_SCREEN; }
on_hdmi() { HDMI_ACTIVE=1; HDMI_FAILED_PLUG=0; TURN=; PANEL=; SCREEN=1280x720; }
# The TV, switched and checked from outside as well: the output says hdmi and fb0 is 1280x720.
switch_hdmi() {
  "$HDMI_CMD" switch hdmi "$UHOME/.asoundrc" "$P/asoundrc" "$BASE_SCREEN" >>"$LOG" 2>&1 &&
    "$HDMI_CMD" active >/dev/null 2>&1 &&
    [ "$("$HDMI_CMD" fb-size 2>/dev/null || true)" = "1280x720" ]
}
# Back to the built-in screen, proven (baseos-hdmi lcd-ok: fb0 has the panel's size and disp0 says lcd output), tried
# twice. When the panel cannot be proven but the TV still shows the picture with the cable in, the TV stays the screen
# (a consistent state beats a panel size the bridge would refuse); otherwise the panel's sizes, said loudly.
restore_lcd() { # why
  _try=1
  while [ "$_try" -le 2 ]; do
    if "$HDMI_CMD" switch lcd "$UHOME/.asoundrc" "$P/asoundrc" "$BASE_SCREEN" >>"$LOG" 2>&1 &&
       "$HDMI_CMD" lcd-ok "$BASE_SCREEN" >>"$LOG" 2>&1; then
      on_lcd
      say "HDMI: $1; built-in screen ($BASE_SCREEN) confirmed"
      return 0
    fi
    _try=$((_try + 1))
  done
  HDMI_TROUBLE=1
  if "$HDMI_CMD" active >/dev/null 2>&1 && "$HDMI_CMD" connected >/dev/null 2>&1 &&
     [ "$("$HDMI_CMD" fb-size 2>/dev/null || true)" = "1280x720" ]; then
    on_hdmi
    "$HDMI_CMD" sync-audio "$UHOME/.asoundrc" "$P/asoundrc" >>"$LOG" 2>&1 || :
    say "HDMI: $1; the built-in screen did not come back, the TV stays the screen (1280x720)"
    return 1
  fi
  on_lcd
  say "HDMI: $1; the built-in screen could NOT be confirmed (fb0 $("$HDMI_CMD" fb-size 2>/dev/null || echo unknown)); starting with the panel's sizes"
  return 1
}
# No cable and no TV output: nothing to switch, the speaker route noted without a helper (no fork on a normal start).
hdmi_idle() {
  for _h in "${BASEOS_HDMI_EXTCON:-/sys/class/extcon/hdmi}/state" "${BASEOS_HDMI_EXTCON:-/sys/class/extcon/hdmi}/cable.0/state" \
            "${BASEOS_HDMI_EXTCON:-/sys/class/extcon/hdmi}/cable.1/state" "${BASEOS_HDMI_SWITCH:-/sys/class/switch/hdmi/state}"; do
    [ -r "$_h" ] || continue
    while IFS= read -r _l || [ -n "$_l" ]; do
      case "$_l" in ''|0|HDMI=0|hdmi=0) ;; *) return 1 ;; esac
    done <"$_h"
  done
  _ds=${BASEOS_DISP_SYS:-/sys/class/disp/disp/attr/sys}
  if [ -r "$_ds" ]; then
    while IFS= read -r _l || [ -n "$_l" ]; do
      case "$_l" in *'hdmi output'*) return 1 ;; esac
    done <"$_ds"
  fi
  return 0
}
if [ -x "$HDMI_CMD" ]; then
  if hdmi_idle; then
    mkdir -p "$RUN" && printf 'audiocodec\n' >"$RUN/audio-route" 2>/dev/null || :
  elif "$HDMI_CMD" connected >/dev/null 2>&1; then
    if [ "$HDMI_ENABLED" = 1 ]; then
      HDMI_TROUBLE=1
      if switch_hdmi; then
        on_hdmi
        say "HDMI: connected at boot; switched output to 1280x720 and synced audio route"
      else
        HDMI_FAILED_PLUG=1
        restore_lcd "connected at boot, the TV output did not switch cleanly" || :
        [ "$HDMI_ACTIVE" = 1 ] && HDMI_FAILED_PLUG=0
      fi
    else
      if "$HDMI_CMD" active >/dev/null 2>&1; then
        restore_lcd "cable connected at boot, TV output disabled (POCKET_BASEOS_HDMI=0)" || :
      else
        "$HDMI_CMD" sync-audio "$UHOME/.asoundrc" "$P/asoundrc" audiocodec >>"$LOG" 2>&1 || :
        say "HDMI: cable connected at boot; TV output disabled (POCKET_BASEOS_HDMI=0), built-in screen stays on"
      fi
    fi
  elif "$HDMI_CMD" active >/dev/null 2>&1; then
    HDMI_TROUBLE=1
    restore_lcd "disp0 was left on HDMI with no cable at boot" || :
  else
    "$HDMI_CMD" sync-audio "$UHOME/.asoundrc" "$P/asoundrc" audiocodec >>"$LOG" 2>&1 || :
  fi
fi
tmark hdmi_done "active=$HDMI_ACTIVE"
[ "$HDMI_ACTIVE" = 0 ] && reset_panel_refresh
SAVED_BRIGHT=$(first_line "$STATE/brick-brightness"); SAVED_BRIGHT=${SAVED_BRIGHT:-70}
"$P/bin/brick-hw" watch "$HW/sys/class/backlight/panel" "$SAVED_BRIGHT" >>"$LOG" 2>&1 &
HWPID=$!
BRICK_POWER_CMD=/usr/sbin/poweroff BRICK_POWER_LOG="$LOG" "$P/bin/brick-hw" power-watch 6 >>"$LOG" 2>&1 &
POWERPID=$!
# The sound: the chip's switches and level (`volume restore`), then one block in the log with what ALSA sees, so a silent
# handheld's boot.log shows why (Beta 2 on a RG40XX-V: no sound at all, nothing in the log). In the background, written
# to the log in one piece.
audio_check() {
  _a=$RUN/audio-check.txt
  {
    echo "--- audio check ($APP_REL, $DEVICE) ---"
    if [ -x "$HW/usr/bin/volume" ]; then
      "$HW/usr/bin/volume" restore 2>&1; echo "volume restore: exit $?"
    else
      echo "volume restore: no volume shim"
    fi
    echo "route: $(first_line "$RUN/audio-route")  asoundrc: $(grep -c pocket_codec "$UHOME/.asoundrc" 2>/dev/null || echo 0) pocket_codec lines"
    [ -d "${BASEOS_SYSVIPC:-/proc/sysvipc}" ] && echo "kernel: System V IPC present" || echo "kernel: no System V IPC (no ALSA dmix possible)"
    _cards=${BASEOS_ASOUND_CARDS:-/proc/asound/cards}
    echo "cards:"; cat "$_cards" 2>&1
    _c=$(awk '/audiocodec/{print $1; exit}' "$_cards" 2>/dev/null); _c=${_c:-0}
    for _n in 'SPK' 'LINEOUT' 'lineout volume' 'digital volume' 'OutputL Mixer DACL' 'OutputR Mixer DACR'; do
      printf '%s: ' "$_n"; "${BASEOS_AMIXER:-amixer}" -c "$_c" sget "$_n" 2>&1 | grep -E "Mono|Front|Left|Right|: values|Unable" | head -n 2 | tr '\n' ' '; echo
    done
    echo "playback devices:"; HOME=$UHOME "${BASEOS_APLAY:-aplay}" -L 2>&1 | grep -E '^(default|sysdefault|hw:CARD=audiocodec|hw:CARD=ahubhdmi|bluealsa)' | head -n 8
    echo "--- end of audio check ---"
  } >"$_a" 2>&1
  cat "$_a" >>"$LOG" 2>/dev/null
  rm -f "$_a"
}
audio_check &

# 5. Mali-G31 fbdev GL (the picture effects and shaders): on by default on every upright panel. The probe runs in a process
#    of its own with a time limit, so a blob that crashes or hangs costs a log line, not the screen. Off with
#    POCKET_BASEOS_GL=0, on the turned RG28XX (pocket-fb turns its CPU copy), and for a version whose GL bridge failed on this
#    card before (baseos-gl-off names it; the next update tries again). Any failure: the CPU copy, as before.
GL_OFF=$STATE/baseos-gl-off
# A passed probe is kept per version, model, BaseOS version and screen size: the next start skips the probe (~1 s of a
# second Mali start). Any GL failure removes it at once, so the probe runs again only after the next update.
GL_OK=$STATE/baseos-gl-ok
# A GL failure on the TV only stops GL on the TV, for this session (never the panel's GL for the whole version).
GL_OFF_TV=$RUN/gl-off-tv
FBGL=
probe_gl() {
  FBGL=
  gl_key="$APP_REL|$TARGET_KEY|${BASEOS_VERSION:-?}|${SCREEN:-default}"
  if [ "${POCKET_BASEOS_GL:-1}" = 0 ]; then
    say "GL: off (POCKET_BASEOS_GL=0), CPU copy"
  elif [ -n "$TURN" ]; then
    say "GL: off on the turned panel ($TURN), CPU copy"
  elif [ ! -x "$P/bin/brick-egl" ]; then
    say "GL: no brick-egl, CPU copy"
  elif [ "$HDMI_ACTIVE" = 0 ] && [ "$(first_line "$GL_OFF")" = "$APP_REL" ]; then
    say "GL: the GL bridge failed with $APP_REL on this card before, CPU copy (remove $GL_OFF to try again)"
  elif [ "$HDMI_ACTIVE" = 1 ] && [ -f "$GL_OFF_TV" ]; then
    say "GL: the GL bridge failed on the TV in this session, CPU copy on the TV"
  elif [ "$(first_line "$GL_OK")" = "$gl_key" ]; then
    FBGL="--gl --gl-window fbdev --gl-trust"
    say "GL: Mali fbdev passed before with this version and screen, no probe ($gl_key)"
  else
    say "GL: probing Mali fbdev (${SCREEN:-default size})"
    "$P/bin/brick-egl" --probe --window fbdev ${SCREEN:+--size "$SCREEN"} >>"$LOG" 2>&1 &
    PROBEPID=$!
    n=0
    while kill -0 "$PROBEPID" 2>/dev/null && [ "$n" -lt $((GL_PROBE_SECS * 20)) ]; do sleep 0.05; n=$((n + 1)); done
    if kill -0 "$PROBEPID" 2>/dev/null; then
      kill -KILL "$PROBEPID" 2>/dev/null
      wait "$PROBEPID" 2>/dev/null
      say "GL: probe still running after $GL_PROBE_SECS s, stopped; CPU copy"
    elif wait "$PROBEPID"; then
      FBGL="--gl --gl-window fbdev --gl-trust"
      { printf '%s\n' "$gl_key" >"$GL_OK.new" && mv -f "$GL_OK.new" "$GL_OK"; } 2>/dev/null || rm -f "$GL_OK.new" 2>/dev/null
      say "GL: Mali fbdev probe passed"
    else
      say "GL: Mali fbdev probe failed (exit $?), CPU copy"
      rm -f "$GL_OK" 2>/dev/null
    fi
  fi
}
TARGET_KEY=${BASEOS_TARGET:-?}/$DEVICE
probe_gl
tmark gl_ready "${FBGL:+gl}${FBGL:-cpu}"
gl_failed() { # reason: the CPU copy from now on (the panel: for this version on this card; the TV: this session)
  rm -f "$GL_OK" "$GL_OK.new" 2>/dev/null
  FBGL=
  if [ "$HDMI_ACTIVE" = 1 ]; then
    say "GL: $1 (on the TV): CPU copy on the TV for this session; the panel keeps GL"
    : >"$GL_OFF_TV" 2>/dev/null
    return 0
  fi
  say "GL: $1: CPU copy from now on for $APP_REL"
  mkdir -p "$STATE" && printf '%s\n' "$APP_REL" >"$GL_OFF.new" && mv -f "$GL_OFF.new" "$GL_OFF"
}

# 6. pocket-fb, alive with both sockets. Runs inside chroot "$VIEW" so it shares the exact /storage view
#    (including custom frame packs in /storage/roms/frames, TF2 binds, and /storage/.config/pocket-ui/frames)
#    with pocket-ui and pocket-core.
start_bridge() {
  rm -f "$WL" "$IPC" "$WL.lock"
  "$CHROOT" "$VIEW" "$P/bin/pocket-fb" --wayland "$WL" --ipc "$IPC" --fb "$FB" --no-save-fb --sockets-first ${TURN:+--turn "$TURN"} ${PANEL:+--panel "$PANEL"} $FBGL >>"$LOG" 2>&1 &
  FBPID=$!
  n=0
  while [ ! -S "$WL" ] || [ ! -S "$IPC" ]; do
    if ! kill -0 "$FBPID" 2>/dev/null; then
      wait "$FBPID" 2>/dev/null; code=$?
      FBPID=
      BRIDGE_WHY="pocket-fb ended at once (exit $code${TURN:+, panel $PANEL turned $TURN})"
      return 1
    fi
    n=$((n + 1))
    if [ "$n" -gt "$FB_WAIT" ]; then
      wayland=missing ipc=missing
      [ -S "$WL" ] && wayland=ready
      [ -S "$IPC" ] && ipc=ready
      BRIDGE_WHY="pocket-fb did not come up within $((FB_WAIT / 50)) s (Wayland $wayland, IPC $ipc)"
      kill "$FBPID" 2>/dev/null; sleep 0.2; kill -KILL "$FBPID" 2>/dev/null
      FBPID=
      return 1
    fi
    sleep 0.02
  done
  say "pocket-fb ready${FBGL:+ (GL)} after $((n * 2 / 100)).$((n * 2 % 100 / 10)) s"
}
bridge_up() {
  start_bridge && return 0
  say "$BRIDGE_WHY"
  if [ -n "$FBGL" ]; then
    gl_failed "the screen bridge did not start with the GPU"
    start_bridge && return 0
  fi
  fail_hold "$BRIDGE_WHY" "SCREEN BRIDGE FAILED, SEE BOOT.LOG"
}
bridge_up
tmark fb_ready

# Deferred Wi-Fi auto-connect once wlan0 appears (BaseOS loads 8821cs after ~3.8 s). Models without a radio skip it.
if [ "$WIFI_HW" = 1 ] && [ -x "$HW/usr/bin/wifictl" ]; then
  "$HW/usr/bin/wifictl" boot >>"$LOG" 2>&1 &
else
  say "Wi-Fi: no radio on $DEVICE (BASEOS_WIFI=${BASEOS_WIFI:-?}), not started"
fi
# Tailscale comes up by itself when it was on (Settings > Tailscale writes tailscale.up=1), in the background: it joins once
# Wi-Fi is there, and never holds up the start.
if [ "$NET_HW" = 1 ] && grep -q '^tailscale.up=1' "$D/storage/.config/system/configs/system.cfg" 2>/dev/null; then
  "$HW/usr/bin/brick-tailscale" start >>"$LOG" 2>&1 &
fi
# Syncthing runs inside the chroot view so /storage (including TF2 ROM/save binds) matches pocket-ui's paths, started
# in the background after fb_ready so it adds zero cold-start delay.
if [ "$SYNC_HW" = 1 ] && grep -q '^syncthing.enabled=1' "$D/storage/.config/system/configs/system.cfg" 2>/dev/null; then
  "$CHROOT" "$VIEW" "$HW/usr/bin/brick-syncthing" start >>"$LOG" 2>&1 &
fi
# Bluetooth comes back by itself when the player left it on (Settings writes bluetooth-on), in the background.
if [ "$BT_HW" = 1 ] && [ -e "$STATE/bluetooth-on" ]; then
  "$HW/usr/bin/brick-bluetooth" start >>"$LOG" 2>&1 &
elif [ "$BT_HW" = 0 ]; then
  say "Bluetooth: none on $DEVICE (BASEOS_BLUETOOTH=${BASEOS_BLUETOOTH:-?}), no Bluetooth row"
fi

# 7. pocket-ui, in the foreground (a background job would start with SIGINT and SIGQUIT ignored and pass that on to every
#    game); its process id goes to a file for the watcher. A run of STABLE_SECS with the update confirmed makes this version
#    the card's known good one. A pocket-ui that ends at once with the GPU on gets one more start right away on the CPU copy
#    (also a just-installed version: the GPU's way back comes before the update's).
UI_PID_FILE=$RUN/pocket-ui.pid
stop_hdmi_watch() {
  if [ -n "${HDMIPID:-}" ]; then
    kill "$HDMIPID" 2>/dev/null || :
    wait "$HDMIPID" 2>/dev/null || :
    HDMIPID=
  fi
}
# A suspend is under way (or its wake not through): baseos-suspend holds an exclusive flock on this file. The kernel drops it
# with the process, so a suspend that was killed never leaves the watcher waiting until a reboot.
SUSPEND_LOCK=$RUN/suspend.flock
command -v flock >/dev/null 2>&1 && HAVE_FLOCK=1 || HAVE_FLOCK=0
suspending() {
  [ "$HAVE_FLOCK" = 1 ] && [ -e "$SUSPEND_LOCK" ] || return 1
  ! ( flock -n 9 ) 9>>"$SUSPEND_LOCK" 2>/dev/null
}
start_hdmi_watch() {
  stop_hdmi_watch
  [ "$HDMI_ENABLED" = 1 ] && [ -x "$HW/usr/bin/baseos-hdmi" ] && "$HW/usr/bin/baseos-hdmi" ready >/dev/null 2>&1 || return 0
  (
    SPID=
    trap '[ -n "$SPID" ] && kill "$SPID" 2>/dev/null; exit 0' TERM INT
    want_hdmi=$HDMI_ACTIVE
    failed_plug=$HDMI_FAILED_PLUG
    while :; do
      sleep "$HDMI_POLL_SECS" &
      SPID=$!
      wait "$SPID" 2>/dev/null || :
      SPID=
      suspending && continue
      [ -f "$HDMI_SWITCH_FILE" ] && exit 0
      now_conn=0
      "$HW/usr/bin/baseos-hdmi" connected >/dev/null 2>&1 && now_conn=1
      if [ "$failed_plug" = 1 ]; then
        # A plug that did not switch is left alone until it is pulled; then the panel, in case the TV output stayed.
        [ "$now_conn" = 1 ] && continue
        failed_plug=0
        "$HW/usr/bin/baseos-hdmi" active >/dev/null 2>&1 || continue
        now_conn=0
        want_hdmi=1
      fi
      if [ "$now_conn" != "$want_hdmi" ]; then
        if [ "$HDMI_DEBOUNCE_SECS" != 0 ]; then
          sleep "$HDMI_DEBOUNCE_SECS" &
          SPID=$!
          wait "$SPID" 2>/dev/null || :
          SPID=
        fi
        suspending && continue
        confirm_conn=0
        "$HW/usr/bin/baseos-hdmi" connected >/dev/null 2>&1 && confirm_conn=1
        [ "$confirm_conn" = "$now_conn" ] || continue
        next=lcd
        [ "$now_conn" = 1 ] && next=hdmi
        # pocket-ui is stopped only once the request is in place: a full /tmp or a failed mv must not look like a
        # crash to this script (GL lock, update taken back). It is asked again at the next poll.
        if ! { printf '%s\n' "$next" >"$HDMI_SWITCH_FILE.tmp" && mv -f "$HDMI_SWITCH_FILE.tmp" "$HDMI_SWITCH_FILE"; } 2>/dev/null; then
          rm -f "$HDMI_SWITCH_FILE.tmp" 2>/dev/null
          say "HDMI: could not note the switch to $next ($HDMI_SWITCH_FILE); pocket-ui keeps running"
          continue
        fi
        say "HDMI: hotplug change detected -> switching to $next"
        ui_pid=$(first_line "$UI_PID_FILE")
        if [ -n "$ui_pid" ] && kill -0 "$ui_pid" 2>/dev/null; then
          kill -TERM "$ui_pid" 2>/dev/null || :
          w=0
          while kill -0 "$ui_pid" 2>/dev/null && [ "$w" -lt 25 ]; do sleep 0.2; w=$((w + 1)); done
          kill -0 "$ui_pid" 2>/dev/null && kill -KILL "$ui_pid" 2>/dev/null || :
        fi
        exit 0
      fi
    done
  ) </dev/null &
  HDMIPID=$!
}
while :; do
  # Both screens use FB-0. Only a confirmed HDMI switch makes it a TV.
  if [ "$HDMI_ACTIVE" = 1 ]; then
    export POCKETUI_TV_OUTPUT=FB-0
  else
    unset POCKETUI_TV_OUTPUT
  fi
  # The shared /tmp survives a display restart. Drop the previous session's
  # runtime seats before a game can resume, including a restart on the LCD.
  rm -f "$VIEW/tmp/pocket-core.effective-players.json"
  say "starting pocket-ui ($DEVICE${HDMI_ACTIVE:+ hdmi=$HDMI_ACTIVE})"
  up; STARTED=${_up%.*}
  rm -f "$UI_PID_FILE"
  (
    sleep "$STABLE_SECS"
    pid=$(cat "$UI_PID_FILE" 2>/dev/null)
    if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null && ! pending && [ "$(first_line "$KNOWN_GOOD")" != "$APP_REL" ]; then
      mkdir -p "$D/storage/pocket-ui" && release >"$KNOWN_GOOD.new" && mv -f "$KNOWN_GOOD.new" "$KNOWN_GOOD" &&
        say "$APP_REL ran $STABLE_SECS s: the known good version on this card"
    fi
  ) &
  KGPID=$!
  start_hdmi_watch
  tmark ui_exec
  sh -c 'echo $$ >"$1"; shift; exec "$@"' run-ui "$UI_PID_FILE" "$CHROOT" "$VIEW" "$P/bin/pocket-ui" >>"$LOG" 2>&1
  rc=$?
  rm -f "$UI_PID_FILE"
  stop_hdmi_watch
  kill "$KGPID" 2>/dev/null; KGPID=
  [ "$HDMI_ACTIVE" = 0 ] && reset_panel_refresh
  up; ran=$((${_up%.*} - STARTED))
  # An installed update (75) comes before a screen change asked for at the same moment: the new version starts on the
  # screen that is there then (the boot path below checks the cable and the output itself), never the old one again.
  if [ "$rc" = 75 ]; then
    [ -f "$HDMI_SWITCH_FILE" ] && say "the HDMI switch ($(first_line "$HDMI_SWITCH_FILE")) waits for the new version"
    rm -f "$HDMI_SWITCH_FILE" "$HDMI_SWITCH_FILE.tmp"
    say "pocket-ui exited with $rc after $ran s"
    break
  fi
  if [ -f "$HDMI_SWITCH_FILE" ]; then
    next_mode=$(first_line "$HDMI_SWITCH_FILE")
    rm -f "$HDMI_SWITCH_FILE" "$HDMI_SWITCH_FILE.tmp"
    say "pocket-ui stopped for HDMI switch ($next_mode, exit $rc after $ran s)"
    w=0
    while pidof pocket-core >/dev/null 2>&1 && [ "$w" -lt 20 ]; do sleep 0.1; w=$((w + 1)); done
    if [ -n "${FBPID:-}" ]; then
      kill -TERM "$FBPID" 2>/dev/null || :
      w=0
      while kill -0 "$FBPID" 2>/dev/null && [ "$w" -lt 20 ]; do sleep 0.1; w=$((w + 1)); done
      kill -0 "$FBPID" 2>/dev/null && kill -KILL "$FBPID" 2>/dev/null || :
      wait "$FBPID" 2>/dev/null || :
      FBPID=
    fi
    if [ "$next_mode" = hdmi ] && [ "$HDMI_ENABLED" = 1 ]; then
      HDMI_TROUBLE=1
      reset_panel_refresh
      if switch_hdmi; then
        on_hdmi
        say "HDMI: hotplug switched output to 1280x720 and synced audio route"
      else
        HDMI_FAILED_PLUG=1
        restore_lcd "hotplug switch failed, rolled back" || :
        [ "$HDMI_ACTIVE" = 1 ] && HDMI_FAILED_PLUG=0
        [ "$HDMI_ACTIVE" = 0 ] && reset_panel_refresh
      fi
    else
      HDMI_FAILED_PLUG=0
      restore_lcd "returned from the TV" || :
      [ "$HDMI_ACTIVE" = 0 ] && reset_panel_refresh
    fi
    probe_gl
    bridge_up
    continue
  fi
  say "pocket-ui exited with $rc after $ran s"
  if [ "$rc" != 0 ] && [ "$rc" != 75 ] && [ "$ran" -lt "$FAST_END" ] && [ -n "$FBGL" ]; then
    gl_failed "pocket-ui ended at once with the GPU on"
    kill "$FBPID" 2>/dev/null; FBPID=
    sleep 0.2
    bridge_up
    continue
  fi
  break
done

if [ "$rc" = 75 ]; then
  say "pocket-ui installed an update: restarting from the program folder"
  # Syncthing runs inside this start's view and writes to /storage: it stops (its state saved to the card) before the
  # program folder changes, and the new version's start brings it back in its own view.
  if [ "$SYNC_HW" = 1 ] && [ -x "$HW/usr/bin/brick-syncthing" ]; then
    "$HW/usr/bin/brick-syncthing" stop >>"$LOG" 2>&1 || say "Syncthing did not stop cleanly before the update restart"
  fi
  stop_helpers
  exit 75
fi
# Quick failed ends in a row, counted across BaseOS's restarts of the session (in RAM: a new boot starts at 0).
fast=$(cat "$RUN/fast-ends" 2>/dev/null); case "$fast" in ''|*[!0-9]*) fast=0 ;; esac
if [ "$rc" != 0 ] && [ "$ran" -lt "$FAST_END" ]; then
  fast=$((fast + 1))
else
  fast=0
fi
echo "$fast" >"$RUN/fast-ends" 2>/dev/null
stop_helpers
# A just-installed version that ends before it confirmed itself: boot.sh takes the previous one back (update-pending stays).
if pending; then
  say "$APP_REL ended before its first picture: back to the previous version"
  exit 76
fi
# A version that confirmed itself but never ran long on this card and keeps ending: the previous one instead.
if [ "$fast" -ge "$MAX_FAST" ] && unproven; then
  say "$APP_REL keeps ending and never ran $STABLE_SECS s on this card: back to the previous version"
  mkdir -p "$D/storage/pocket-ui" && release >"$PENDING"
  echo 0 >"$RUN/fast-ends" 2>/dev/null
  exit 76
fi
if [ "$fast" -ge "$MAX_FAST" ]; then
  fail_hold "pocket-ui ended $fast times in a row within $FAST_END s (exit $rc)" "POCKET-UI DOES NOT START, SEE BOOT.LOG"
fi
exit "$rc"
