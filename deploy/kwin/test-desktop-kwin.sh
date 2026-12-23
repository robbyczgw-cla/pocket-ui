#!/bin/sh
# End-to-end tests for deploy/kwin/{install-desktop.sh,uninstall-desktop.sh,run-pocket-ui-desktop.sh}.
# Runs against a fake HOME (including spaces in paths), fake Wayland/KWin environment, and either
# the real compiled pocket-kwin binary (when POCKET_KWIN_BIN is set) or a lightweight IPC stand-in.
set -u

HERE=$(cd "$(dirname "$0")" && pwd)
T=$(mktemp -d "${TMPDIR:-/tmp}/test-desktop-kwin.XXXXXX")
trap 'rm -rf "$T"' EXIT

fails=0
pass() { printf 'ok   %s\n' "$1"; }
fail() { printf 'FAIL %s\n' "$1"; fails=$((fails + 1)); }
check() {
  if eval "$2"; then pass "$1"; else fail "$1"; fi
}

V="0.13.0-test"

# Build a fake package directory with SHA256SUMS and executable stand-ins.
make_pkg() {
  PKG="$T/pkg"
  rm -rf "$PKG"
  mkdir -p "$PKG/files"
  printf '%s\n' "$V" >"$PKG/files/VERSION"

  # Stand-in pocket-ui: logs startup order, SWAYSOCK, POCKETUI_SECOND_OUTPUT, and optional sleep/exit code.
  cat >"$PKG/files/pocket-ui" <<EOF
#!/bin/sh
if [ "\${1:-}" = "--version" ]; then
  echo "pocket-ui $V"
  exit 0
fi
printf 'ui-start sock=%s second=%s args=%s\n' "\${SWAYSOCK:-}" "\${POCKETUI_SECOND_OUTPUT:-}" "\$*" >>"\${TEST_TRACE:-/dev/null}"
if [ -n "\${TEST_UI_WAIT_FILE:-}" ]; then
  printf '%s\n' "\$\$" >"\${TEST_UI_PID_OUT:-/dev/null}"
  while [ ! -e "\$TEST_UI_WAIT_FILE" ]; do sleep 0.05; done
fi
exit "\${TEST_UI_EXIT:-0}"
EOF

  cat >"$PKG/files/pocket-core" <<EOF
#!/bin/sh
if [ "\${1:-}" = "--version" ]; then
  echo "pocket-core $V"
  exit 0
fi
exit 0
EOF

  if [ -n "${POCKET_KWIN_BIN:-}" ] && [ -x "${POCKET_KWIN_BIN:-}" ]; then
    # Wrap real compiled pocket-kwin binary so --version matches test $V while runtime executes real binary.
    cat >"$PKG/files/pocket-kwin" <<EOF
#!/bin/sh
if [ "\${1:-}" = "--version" ]; then
  echo "pocket-kwin $V"
  exit 0
fi
printf 'bridge-start args=%s\n' "\$*" >>"\${TEST_TRACE:-/dev/null}"
exec "$POCKET_KWIN_BIN" "\$@"
EOF
  else
    # Pure Python stand-in serving real i3-ipc GET_VERSION over the Unix socket and cleaning up on SIGTERM.
    cat >"$PKG/files/pocket-kwin" <<EOF
#!/bin/sh
if [ "\${1:-}" = "--version" ]; then
  echo "pocket-kwin $V"
  exit 0
fi
printf 'bridge-start args=%s\n' "\$*" >>"\${TEST_TRACE:-/dev/null}"
if [ "\${TEST_BRIDGE_CRASH:-0}" = 1 ]; then
  echo "simulated bridge startup crash" >&2
  exit 1
fi
exec python3 -I - "\$@" <<'PY'
import json, os, signal, socket, struct, sys

sock_path = None
args = sys.argv[1:]
i = 0
while i < len(args):
    if args[i] == "--socket" and i + 1 < len(args):
        sock_path = args[i + 1]
        i += 2
    else:
        i += 1
if not sock_path:
    sys.exit(2)

stop = False
def on_term(_sig, _frame):
    global stop
    stop = True

signal.signal(signal.SIGTERM, on_term)
signal.signal(signal.SIGINT, on_term)

bind_path = sock_path + ".bind"
for p in (bind_path, sock_path):
    try:
        os.unlink(p)
    except FileNotFoundError:
        pass

srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(bind_path)
srv.listen(8)
os.rename(bind_path, sock_path)
srv.settimeout(0.1)

try:
    while not stop:
        try:
            conn, _ = srv.accept()
        except socket.timeout:
            continue
        except OSError:
            break
        with conn:
            conn.settimeout(1.0)
            hdr = conn.recv(14)
            if len(hdr) == 14 and hdr[:6] == b"i3-ipc":
                plen, kind = struct.unpack("=II", hdr[6:14])
                if plen:
                    conn.recv(plen)
                body = json.dumps({"major": 1, "minor": 0, "patch": 0, "human_readable": "pocket-kwin mock"}).encode()
                conn.sendall(b"i3-ipc" + struct.pack("=II", len(body), kind) + body)
finally:
    srv.close()
    try:
        os.unlink(sock_path)
    except FileNotFoundError:
        pass
    trace = os.environ.get("TEST_TRACE")
    if trace:
        with open(trace, "a") as f:
            f.write("bridge-stopped\n")
PY
EOF
  fi

  chmod 755 "$PKG/files/pocket-ui" "$PKG/files/pocket-core" "$PKG/files/pocket-kwin"
  (cd "$PKG/files" && sha256sum pocket-ui pocket-core pocket-kwin VERSION >SHA256SUMS)
}

# Syntax check under both sh and bash.
check "sh -n on all deploy/kwin scripts" 'sh -n "$HERE/run-pocket-ui-desktop.sh" && sh -n "$HERE/install-desktop.sh" && sh -n "$HERE/uninstall-desktop.sh"'
if command -v bash >/dev/null 2>&1; then
  check "bash -n on all deploy/kwin scripts" 'bash -n "$HERE/run-pocket-ui-desktop.sh" && bash -n "$HERE/install-desktop.sh" && bash -n "$HERE/uninstall-desktop.sh"'
fi

make_pkg

# Use a fake HOME containing spaces to verify safe quoting everywhere.
FAKE_HOME="$T/home with spaces"
mkdir -p "$FAKE_HOME/ROMs" "$FAKE_HOME/.config/pocket-ui"
echo "my-save" >"$FAKE_HOME/ROMs/zelda.sav"
echo "my-cfg" >"$FAKE_HOME/.config/pocket-ui/settings.json"
PREFIX="$FAKE_HOME/.local/share/pocket ui desktop"
APPS_DIR="$FAKE_HOME/.local/share/applications"

# 1. --check must write NOTHING to PREFIX or APPS_DIR.
HOME="$FAKE_HOME" XDG_DATA_HOME="$FAKE_HOME/.local/share" \
  sh "$HERE/install-desktop.sh" --check --source "$PKG" --prefix "$PREFIX" --apps-dir "$APPS_DIR" >"$T/check.out" 2>&1
rc=$?
check "install-desktop --check succeeds" '[ "$rc" = 0 ] && grep -q "All checks passed" "$T/check.out"'
check "install-desktop --check writes nothing to prefix or apps-dir" '[ ! -e "$PREFIX" ] && [ ! -e "$APPS_DIR" ]'

# 2. Tampered SHA256SUMS must be rejected without touching target.
printf 'tamper\n' >>"$PKG/files/pocket-core"
HOME="$FAKE_HOME" sh "$HERE/install-desktop.sh" --source "$PKG" --prefix "$PREFIX" --apps-dir "$APPS_DIR" >"$T/bad.out" 2>&1
rc=$?
check "tampered SHA256SUMS is rejected" '[ "$rc" != 0 ] && grep -q "SHA256SUMS mismatch" "$T/bad.out" && [ ! -e "$PREFIX" ]'
make_pkg

# 3. Full install into path with spaces + idempotent reinstall.
HOME="$FAKE_HOME" sh "$HERE/install-desktop.sh" --source "$PKG" --prefix "$PREFIX" --apps-dir "$APPS_DIR" >"$T/inst1.out" 2>&1
rc=$?
check "install-desktop installs into path with spaces" '[ "$rc" = 0 ] && [ -x "$PREFIX/pocket-ui" ] && [ -x "$PREFIX/pocket-kwin" ] && [ -x "$PREFIX/run-pocket-ui-desktop.sh" ] && [ -f "$APPS_DIR/pocket-ui-desktop.desktop" ]'
check "desktop entry quotes Exec path with spaces" 'grep -q "^Exec=\"$PREFIX/run-pocket-ui-desktop.sh\"$" "$APPS_DIR/pocket-ui-desktop.desktop" && grep -q "^Path=$PREFIX$" "$APPS_DIR/pocket-ui-desktop.desktop"'

HOME="$FAKE_HOME" sh "$HERE/install-desktop.sh" --source "$PKG" --prefix "$PREFIX" --apps-dir "$APPS_DIR" >"$T/inst2.out" 2>&1
rc=$?
check "reinstall over existing directory is idempotent" '[ "$rc" = 0 ] && [ -x "$PREFIX/pocket-ui" ] && [ -f "$PREFIX/installed-by-desktop" ]'

# 3b. Foreign non-empty --prefix directories and symlinks must NEVER be moved or deleted; empty existing dirs are allowed.
FOREIGN_DIR="$FAKE_HOME/Games"
mkdir -p "$FOREIGN_DIR"
echo "precious-rom" >"$FOREIGN_DIR/chronotrigger.sfc"
echo "hidden-file" >"$FOREIGN_DIR/.keep"
HOME="$FAKE_HOME" sh "$HERE/install-desktop.sh" --source "$PKG" --prefix "$FOREIGN_DIR" --apps-dir "$APPS_DIR" >"$T/foreign.out" 2>&1
rc=$?
check "install-desktop refuses foreign non-empty --prefix and preserves all files" '[ "$rc" != 0 ] && grep -q "does not look like a pocket-ui desktop installation" "$T/foreign.out" && [ "$(cat "$FOREIGN_DIR/chronotrigger.sfc")" = "precious-rom" ] && [ "$(cat "$FOREIGN_DIR/.keep")" = "hidden-file" ] && [ ! -e "$FOREIGN_DIR/installed-by-desktop" ]'

FOREIGN_HIDDEN="$FAKE_HOME/HiddenOnly"
mkdir -p "$FOREIGN_HIDDEN"
echo "secret" >"$FOREIGN_HIDDEN/.dotfile"
HOME="$FAKE_HOME" sh "$HERE/install-desktop.sh" --source "$PKG" --prefix "$FOREIGN_HIDDEN" --apps-dir "$APPS_DIR" >"$T/foreign-hidden.out" 2>&1
rc=$?
check "install-desktop refuses --prefix with only hidden files" '[ "$rc" != 0 ] && [ "$(cat "$FOREIGN_HIDDEN/.dotfile")" = "secret" ]'

FOREIGN_LS_ERR="$FAKE_HOME/LsError"
mkdir -p "$FOREIGN_LS_ERR"
echo "precious-save" >"$FOREIGN_LS_ERR/save.srm"
FAIL_LS_BIN="$T/fail-ls-bin"
mkdir -p "$FAIL_LS_BIN"
printf '#!/bin/sh\nexit 1\n' >"$FAIL_LS_BIN/ls"
chmod 755 "$FAIL_LS_BIN/ls"
PATH="$FAIL_LS_BIN:$PATH" HOME="$FAKE_HOME" sh "$HERE/install-desktop.sh" --source "$PKG" --prefix "$FOREIGN_LS_ERR" --apps-dir "$APPS_DIR" >"$T/foreign-ls-err.out" 2>&1
rc=$?
check "install-desktop refuses foreign --prefix even if ls fails with empty output" '[ "$rc" != 0 ] && [ -f "$FOREIGN_LS_ERR/save.srm" ] && [ "$(cat "$FOREIGN_LS_ERR/save.srm")" = "precious-save" ] && [ ! -e "$FOREIGN_LS_ERR/installed-by-desktop" ]'

FOREIGN_UNREADABLE="$FAKE_HOME/Unreadable"
mkdir -p "$FOREIGN_UNREADABLE"
echo "locked-save" >"$FOREIGN_UNREADABLE/locked.srm"
chmod 000 "$FOREIGN_UNREADABLE"
HOME="$FAKE_HOME" sh "$HERE/install-desktop.sh" --source "$PKG" --prefix "$FOREIGN_UNREADABLE" --apps-dir "$APPS_DIR" >"$T/foreign-unreadable.out" 2>&1
rc=$?
chmod 700 "$FOREIGN_UNREADABLE"
check "install-desktop refuses unreadable non-empty --prefix and preserves files" '[ "$rc" != 0 ] && [ "$(cat "$FOREIGN_UNREADABLE/locked.srm")" = "locked-save" ]'

FOREIGN_LINK="$FAKE_HOME/GamesLink"
ln -s "$FOREIGN_DIR" "$FOREIGN_LINK"
HOME="$FAKE_HOME" sh "$HERE/install-desktop.sh" --source "$PKG" --prefix "$FOREIGN_LINK" --apps-dir "$APPS_DIR" >"$T/foreign-link.out" 2>&1
rc=$?
check "install-desktop refuses symlink --prefix and leaves target intact" '[ "$rc" != 0 ] && [ -L "$FOREIGN_LINK" ] && [ "$(cat "$FOREIGN_DIR/chronotrigger.sfc")" = "precious-rom" ]'

EMPTY_PREFIX="$FAKE_HOME/empty-desktop-prefix"
mkdir -p "$EMPTY_PREFIX"
HOME="$FAKE_HOME" sh "$HERE/install-desktop.sh" --source "$PKG" --prefix "$EMPTY_PREFIX" --apps-dir "$T/empty-apps" >"$T/empty-prefix.out" 2>&1
rc=$?
check "install-desktop accepts an existing empty --prefix directory" '[ "$rc" = 0 ] && [ -x "$EMPTY_PREFIX/pocket-ui" ] && [ -f "$EMPTY_PREFIX/installed-by-desktop" ]'

# 4. Desktop launcher session checks (X11 and Gamescope rejected clearly).
RUNTIME_DIR="$T/runtime"
mkdir -p "$RUNTIME_DIR"
TRACE="$T/trace.log"
: >"$TRACE"

env -u WAYLAND_DISPLAY XDG_RUNTIME_DIR="$RUNTIME_DIR" XDG_SESSION_TYPE=x11 DISPLAY=":0" \
  sh "$PREFIX/run-pocket-ui-desktop.sh" >"$T/x11.out" 2>&1
rc=$?
check "launcher refuses X11 session cleanly" '[ "$rc" != 0 ] && grep -q "X11 session is active" "$T/x11.out"'

env XDG_RUNTIME_DIR="$RUNTIME_DIR" WAYLAND_DISPLAY="wayland-0" GAMESCOPE_WAYLAND_DISPLAY="gamescope-0" XDG_CURRENT_DESKTOP="gamescope" \
  sh "$PREFIX/run-pocket-ui-desktop.sh" >"$T/gs.out" 2>&1
rc=$?
check "launcher refuses Gamescope Game Mode cleanly" '[ "$rc" != 0 ] && grep -q "Gamescope Game Mode detected" "$T/gs.out"'

# 5. Normal launch with --second-output + private SWAYSOCK isolation + clean teardown.
MOCK_BIN="$T/mock-bin"
mkdir -p "$MOCK_BIN"
cat >"$MOCK_BIN/kscreen-doctor" <<'EOF'
#!/bin/sh
if [ "${1:-}" = "-j" ]; then
  echo '{"outputs":[{"name":"eDP-1","enabled":true,"connected":true},{"name":"HDMI-A-1","enabled":true,"connected":true}]}'
  exit 0
fi
printf 'kscreen-doctor %s\n' "$*" >>"${TEST_TRACE:-/dev/null}"
exit 0
EOF
cat >"$MOCK_BIN/qdbus6" <<'EOF'
#!/bin/sh
printf 'qdbus6 %s\n' "$*" >>"${TEST_TRACE:-/dev/null}"
exit 0
EOF
chmod 755 "$MOCK_BIN/kscreen-doctor" "$MOCK_BIN/qdbus6"

OUTSIDE_SOCK="$RUNTIME_DIR/external-sway.sock"
: >"$OUTSIDE_SOCK"
: >"$TRACE"
PATH="$MOCK_BIN:$PATH" XDG_RUNTIME_DIR="$RUNTIME_DIR" WAYLAND_DISPLAY="wayland-0" \
  DBUS_SESSION_BUS_ADDRESS="unix:path=$RUNTIME_DIR/bus" SWAYSOCK="$OUTSIDE_SOCK" \
  TEST_TRACE="$TRACE" POCKETUI_KWIN_BACKEND=fake \
  sh "$PREFIX/run-pocket-ui-desktop.sh" --second-output HDMI-A-1 -- --demo-flag >"$T/run1.out" 2>&1
rc=$?
check "launcher runs bridge before pocket-ui and exits 0" '[ "$rc" = 0 ] && head -n 1 "$TRACE" | grep -q "^bridge-start " && grep -q "^ui-start " "$TRACE"'
check "launcher exports private SWAYSOCK and POCKETUI_SECOND_OUTPUT" 'grep -q "sock=$RUNTIME_DIR/pocket-ui-desktop\." "$TRACE" && grep -q "second=HDMI-A-1" "$TRACE" && grep -q "args=--demo-flag" "$TRACE"'
check "launcher leaves external SWAYSOCK untouched and cleans private runtime dir" '[ -e "$OUTSIDE_SOCK" ] && [ -z "$(find "$RUNTIME_DIR" -maxdepth 1 -name "pocket-ui-desktop.*" -print)" ]'

# 6. --auto-second picks second enabled output from kscreen-doctor -j.
: >"$TRACE"
PATH="$MOCK_BIN:$PATH" XDG_RUNTIME_DIR="$RUNTIME_DIR" WAYLAND_DISPLAY="wayland-0" \
  DBUS_SESSION_BUS_ADDRESS="unix:path=$RUNTIME_DIR/bus" \
  TEST_TRACE="$TRACE" POCKETUI_KWIN_BACKEND=fake \
  sh "$PREFIX/run-pocket-ui-desktop.sh" --auto-second >"$T/run2.out" 2>&1
rc=$?
check "--auto-second selects second enabled output from kscreen-doctor -j" '[ "$rc" = 0 ] && grep -q "second=HDMI-A-1" "$TRACE"'

# 7. Non-fake backend cleanup calls qdbus6 unloadScript and kscreen-doctor --dpms on.
if [ -z "${POCKET_KWIN_BIN:-}" ]; then
  : >"$TRACE"
  PATH="$MOCK_BIN:$PATH" XDG_RUNTIME_DIR="$RUNTIME_DIR" WAYLAND_DISPLAY="wayland-0" \
    DBUS_SESSION_BUS_ADDRESS="unix:path=$RUNTIME_DIR/bus" \
    TEST_TRACE="$TRACE" POCKETUI_KWIN_BACKEND=auto TEST_UI_EXIT=42 \
    sh "$PREFIX/run-pocket-ui-desktop.sh" >"$T/run3.out" 2>&1
  rc=$?
  check "launcher propagates pocket-ui crash exit code and runs full KWin cleanup" '[ "$rc" = 42 ] && grep -q "qdbus6 .*unloadScript pocket-ui-kwin-bridge" "$TRACE" && grep -q "kscreen-doctor --dpms on" "$TRACE" && [ -z "$(find "$RUNTIME_DIR" -maxdepth 1 -name "pocket-ui-desktop.*" -print)" ]'

  # 8. Bridge startup crash fails fast without starting pocket-ui.
  : >"$TRACE"
  PATH="$MOCK_BIN:$PATH" XDG_RUNTIME_DIR="$RUNTIME_DIR" WAYLAND_DISPLAY="wayland-0" \
    DBUS_SESSION_BUS_ADDRESS="unix:path=$RUNTIME_DIR/bus" \
    TEST_TRACE="$TRACE" TEST_BRIDGE_CRASH=1 POCKETUI_BRIDGE_WAIT=5 \
    sh "$PREFIX/run-pocket-ui-desktop.sh" >"$T/crash.out" 2>&1
  rc=$?
  check "bridge crash fails fast without starting pocket-ui" '[ "$rc" != 0 ] && ! grep -q "^ui-start " "$TRACE" && [ -z "$(find "$RUNTIME_DIR" -maxdepth 1 -name "pocket-ui-desktop.*" -print)" ]'
fi

# 9. SIGTERM to launcher tears down both pocket-ui and pocket-kwin and removes private runtime dir.
WAIT_FILE="$T/release-ui"
UI_PID_OUT="$T/ui.pid"
: >"$TRACE"
PATH="$MOCK_BIN:$PATH" XDG_RUNTIME_DIR="$RUNTIME_DIR" WAYLAND_DISPLAY="wayland-0" \
  DBUS_SESSION_BUS_ADDRESS="unix:path=$RUNTIME_DIR/bus" \
  TEST_TRACE="$TRACE" TEST_UI_WAIT_FILE="$WAIT_FILE" TEST_UI_PID_OUT="$UI_PID_OUT" POCKETUI_KWIN_BACKEND=fake \
  sh "$PREFIX/run-pocket-ui-desktop.sh" >"$T/sigterm.out" 2>&1 &
LPID=$!
i=0
while [ ! -s "$UI_PID_OUT" ] && [ "$i" -lt 100 ]; do
  sleep 0.05
  i=$((i + 1))
done
kill -TERM "$LPID" 2>/dev/null
wait "$LPID" 2>/dev/null
rc=$?
check "SIGTERM cleans up private runtime dir and exits cleanly" '[ "$rc" != 0 ] && [ -z "$(find "$RUNTIME_DIR" -maxdepth 1 -name "pocket-ui-desktop.*" -print)" ]'

# 10. Uninstall removes ONLY installer-owned files and is idempotent.
HOME="$FAKE_HOME" sh "$PREFIX/uninstall-desktop.sh" --prefix "$PREFIX" --apps-dir "$APPS_DIR" >"$T/uninst1.out" 2>&1
rc=$?
check "uninstall removes prefix and desktop entry while keeping ROMs and config" '[ "$rc" = 0 ] && [ ! -e "$PREFIX" ] && [ ! -e "$APPS_DIR/pocket-ui-desktop.desktop" ] && [ "$(cat "$FAKE_HOME/ROMs/zelda.sav")" = "my-save" ] && [ "$(cat "$FAKE_HOME/.config/pocket-ui/settings.json")" = "my-cfg" ]'

HOME="$FAKE_HOME" sh "$HERE/uninstall-desktop.sh" --prefix "$PREFIX" --apps-dir "$APPS_DIR" >"$T/uninst2.out" 2>&1
rc=$?
check "uninstall is safe when run twice" '[ "$rc" = 0 ]'

echo
if [ "$fails" -eq 0 ]; then
  echo "test-desktop-kwin: all passed"
  exit 0
fi
echo "test-desktop-kwin: $fails failed"
exit 1
