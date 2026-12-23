#!/bin/sh
# Isolated desktop launcher for pocket-ui under KDE Plasma 6 Wayland (Steam Deck Desktop Mode and Linux KDE desktops).
# Starts pocket-kwin on a private runtime socket, exports SWAYSOCK for pocket-ui, and tears everything down cleanly
# on exit, crash or signal without touching any ROCKNIX or Sway boot path.
#
# Usage:
#   run-pocket-ui-desktop.sh [options] [-- pocket-ui-args...]
#     --second-output NAME   place the second-screen deck on output NAME (sets POCKETUI_SECOND_OUTPUT)
#     --auto-second          pick the second enabled output from kscreen-doctor -j (explicit opt-in)
#     --backend MODE         pocket-kwin backend: auto (default), wayland, script, or fake
#     --app-dir DIR          folder containing pocket-ui and pocket-kwin (default: this script's folder)
#     -h, --help             show this help
set -u

HERE=$(cd "$(dirname "$0")" && pwd)
APP_DIR=${POCKETUI_DESKTOP_DIR:-$HERE}
BACKEND=${POCKETUI_KWIN_BACKEND:-auto}
SECOND_OUTPUT=${POCKETUI_SECOND_OUTPUT:-}
AUTO_SECOND=0
BRIDGE_WAIT=${POCKETUI_BRIDGE_WAIT:-10}
HELPER_SECS=${POCKETUI_HELPER_SECS:-5}
RESTORE_DPMS=${POCKETUI_DESKTOP_RESTORE_DPMS:-1}
KSCREEN_BIN=${POCKETUI_KSCREEN_DOCTOR:-kscreen-doctor}
KWIN_SCRIPT_NAME="pocket-ui-kwin-bridge"

usage() {
  sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'
}

die() {
  printf 'pocket-ui-desktop: %s\n' "$*" >&2
  exit 1
}

bounded() {
  secs=$1
  shift
  if command -v timeout >/dev/null 2>&1; then
    timeout -k 2 "$secs" "$@"
  else
    "$@"
  fi
}

valid_output_name() {
  case $1 in
    '' | *[!A-Za-z0-9._-]*) return 1 ;;
    *) return 0 ;;
  esac
}

while [ $# -gt 0 ]; do
  case $1 in
    --second-output)
      [ $# -ge 2 ] || die "--second-output requires an output name"
      SECOND_OUTPUT=$2
      shift 2
      ;;
    --auto-second)
      AUTO_SECOND=1
      shift
      ;;
    --backend)
      [ $# -ge 2 ] || die "--backend requires auto, wayland, script, or fake"
      BACKEND=$2
      shift 2
      ;;
    --app-dir)
      [ $# -ge 2 ] || die "--app-dir requires a directory"
      APP_DIR=$2
      shift 2
      ;;
    --)
      shift
      break
      ;;
    -h | --help)
      usage
      exit 0
      ;;
    *)
      break
      ;;
  esac
done

case $BACKEND in
  auto | wayland | script | fake) ;;
  *) die "unknown --backend '$BACKEND' (expected auto, wayland, script, or fake)" ;;
esac

if [ -n "$SECOND_OUTPUT" ] && ! valid_output_name "$SECOND_OUTPUT"; then
  die "invalid output name '$SECOND_OUTPUT'"
fi

# Verify runtime directory and Wayland/KWin Desktop session before touching any files or spawning processes.
if [ -z "${XDG_RUNTIME_DIR:-}" ] || [ ! -d "${XDG_RUNTIME_DIR:-}" ]; then
  die "XDG_RUNTIME_DIR is missing or not a directory; start this launcher from a logged-in KDE Plasma 6 Wayland session"
fi

if [ -z "${WAYLAND_DISPLAY:-}" ]; then
  if [ "${XDG_SESSION_TYPE:-}" = x11 ] || [ -n "${DISPLAY:-}" ]; then
    die "an X11 session is active, not Wayland; switch to KDE Plasma 6 Wayland Desktop Mode to run pocket-ui with pocket-kwin"
  fi
  die "WAYLAND_DISPLAY is not set; start this launcher inside a KDE Plasma 6 Wayland Desktop session"
fi

if [ "$BACKEND" != fake ]; then
  # Detect Gamescope / SteamOS Game Mode without KDE Plasma Desktop Mode.
  if [ -n "${GAMESCOPE_WAYLAND_DISPLAY:-}" ]; then
    case ${XDG_CURRENT_DESKTOP:-} in
      *KDE* | *plasma* | *Plasma*) ;;
      *) die "Gamescope Game Mode detected; switch to KDE Plasma 6 Desktop Mode to use the KWin desktop launcher" ;;
    esac
  fi
  if [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ]; then
    if [ -S "$XDG_RUNTIME_DIR/bus" ]; then
      DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
      export DBUS_SESSION_BUS_ADDRESS
    else
      die "DBUS_SESSION_BUS_ADDRESS is not set and $XDG_RUNTIME_DIR/bus was not found; KDE Plasma 6 Desktop Mode requires a session D-Bus"
    fi
  fi
fi

BRIDGE_BIN=$APP_DIR/pocket-kwin
UI_BIN=$APP_DIR/pocket-ui
[ -x "$BRIDGE_BIN" ] || die "pocket-kwin is missing or not executable at $BRIDGE_BIN"
[ -x "$UI_BIN" ] || die "pocket-ui is missing or not executable at $UI_BIN"

# Optional explicit second-output discovery via kscreen-doctor -j (single-screen stays the default).
if [ "$AUTO_SECOND" = 1 ] && [ -z "$SECOND_OUTPUT" ]; then
  if command -v "$KSCREEN_BIN" >/dev/null 2>&1 && command -v python3 >/dev/null 2>&1; then
    detected=$(bounded "$HELPER_SECS" "$KSCREEN_BIN" -j 2>/dev/null | python3 -I -c '
import json, sys
try:
    data = json.load(sys.stdin)
except Exception:
    sys.exit(0)
outs = [o.get("name", "") for o in data.get("outputs", []) if o.get("enabled") and o.get("connected", True) and o.get("name")]
if len(outs) >= 2:
    print(outs[1])
' 2>/dev/null)
    if [ -n "$detected" ] && valid_output_name "$detected"; then
      SECOND_OUTPUT=$detected
    fi
  fi
fi

RUNTIME="$XDG_RUNTIME_DIR/pocket-ui-desktop.$$"
SOCK="$RUNTIME/sway-ipc.sock"
LOG=${POCKETUI_DESKTOP_LOG:-$RUNTIME/pocket-kwin.log}
mkdir -m 700 -p "$RUNTIME" || die "cannot create private runtime directory $RUNTIME"

BRIDGE_PID=
UI_PID=
CLEANED=0

probe_bridge_version() {
  [ -S "$SOCK" ] || return 1
  if command -v python3 >/dev/null 2>&1; then
    python3 -I - "$SOCK" <<'PY' >/dev/null 2>&1
import socket, struct, sys
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.settimeout(0.5)
try:
    s.connect(sys.argv[1])
    s.sendall(b"i3-ipc" + struct.pack("=II", 0, 7))
    hdr = b""
    while len(hdr) < 14:
        chunk = s.recv(14 - len(hdr))
        if not chunk:
            sys.exit(1)
        hdr += chunk
    if hdr[:6] != b"i3-ipc":
        sys.exit(1)
    plen, kind = struct.unpack("=II", hdr[6:14])
    if kind != 7 or plen > 65536:
        sys.exit(1)
    body = b""
    while len(body) < plen:
        chunk = s.recv(plen - len(body))
        if not chunk:
            sys.exit(1)
        body += chunk
    sys.exit(0 if b"major" in body else 1)
finally:
    s.close()
PY
    return $?
  fi
  return 0
}

unload_kwin_script() {
  [ "$BACKEND" = fake ] && return 0
  if command -v qdbus6 >/dev/null 2>&1; then
    bounded "$HELPER_SECS" qdbus6 org.kde.KWin /Scripting org.kde.kwin.Scripting.unloadScript "$KWIN_SCRIPT_NAME" >/dev/null 2>&1 || :
  elif command -v qdbus >/dev/null 2>&1; then
    bounded "$HELPER_SECS" qdbus org.kde.KWin /Scripting org.kde.kwin.Scripting.unloadScript "$KWIN_SCRIPT_NAME" >/dev/null 2>&1 || :
  elif command -v dbus-send >/dev/null 2>&1; then
    bounded "$HELPER_SECS" dbus-send --session --type=method_call --dest=org.kde.KWin /Scripting org.kde.kwin.Scripting.unloadScript "string:$KWIN_SCRIPT_NAME" >/dev/null 2>&1 || :
  fi
}

restore_outputs() {
  [ "$BACKEND" = fake ] && return 0
  [ "$RESTORE_DPMS" = 0 ] && return 0
  if command -v "$KSCREEN_BIN" >/dev/null 2>&1; then
    bounded "$HELPER_SECS" "$KSCREEN_BIN" --dpms on >/dev/null 2>&1 || :
  fi
}

cleanup() {
  [ "$CLEANED" = 1 ] && return 0
  CLEANED=1
  if [ -n "$UI_PID" ] && kill -0 "$UI_PID" 2>/dev/null; then
    kill -TERM "$UI_PID" 2>/dev/null || :
    wait "$UI_PID" 2>/dev/null || :
  fi
  if [ -n "$BRIDGE_PID" ]; then
    if kill -0 "$BRIDGE_PID" 2>/dev/null; then
      kill -TERM "$BRIDGE_PID" 2>/dev/null || :
      i=0
      while kill -0 "$BRIDGE_PID" 2>/dev/null && [ "$i" -lt 20 ]; do
        sleep 0.1
        i=$((i + 1))
      done
      if kill -0 "$BRIDGE_PID" 2>/dev/null; then
        kill -KILL "$BRIDGE_PID" 2>/dev/null || :
      fi
    fi
    wait "$BRIDGE_PID" 2>/dev/null || :
    BRIDGE_PID=
  fi
  unload_kwin_script
  restore_outputs
  rm -f "$SOCK" "$SOCK.bind"
  if [ "$LOG" = "$RUNTIME/pocket-kwin.log" ]; then
    rm -f "$LOG"
  fi
  rmdir "$RUNTIME" 2>/dev/null || rm -rf "$RUNTIME" 2>/dev/null || :
}

on_signal() {
  sig=$1
  cleanup
  exit "$sig"
}

trap 'cleanup' EXIT
trap 'on_signal 130' INT
trap 'on_signal 143' TERM
trap 'on_signal 129' HUP

# Launch pocket-kwin on the isolated private socket.
if [ -n "${POCKET_KWIN_FAKE_CTL:-}" ]; then
  "$BRIDGE_BIN" --socket "$SOCK" --backend "$BACKEND" --fake-ctl "$POCKET_KWIN_FAKE_CTL" >>"$LOG" 2>&1 &
else
  "$BRIDGE_BIN" --socket "$SOCK" --backend "$BACKEND" >>"$LOG" 2>&1 &
fi
BRIDGE_PID=$!

# Bounded readiness wait: poll every 50 ms until GET_VERSION answers or pocket-kwin exits.
max_ticks=$((BRIDGE_WAIT * 20))
[ "$max_ticks" -gt 0 ] || max_ticks=20
ticks=0
ready=0
while [ "$ticks" -lt "$max_ticks" ]; do
  if ! kill -0 "$BRIDGE_PID" 2>/dev/null; then
    break
  fi
  if probe_bridge_version; then
    ready=1
    break
  fi
  sleep 0.05
  ticks=$((ticks + 1))
done

if [ "$ready" != 1 ]; then
  if [ -s "$LOG" ]; then
    tail -n 10 "$LOG" >&2
  fi
  die "pocket-kwin did not become ready on $SOCK within ${BRIDGE_WAIT} s"
fi

export SWAYSOCK="$SOCK"
if [ -n "$SECOND_OUTPUT" ]; then
  export POCKETUI_SECOND_OUTPUT="$SECOND_OUTPUT"
fi

# Run pocket-ui in foreground (wait handles signals cleanly through our trap).
"$UI_BIN" "$@" &
UI_PID=$!
wait "$UI_PID"
rc=$?
UI_PID=
exit "$rc"
