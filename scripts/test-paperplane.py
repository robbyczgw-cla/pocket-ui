#!/usr/bin/env python3
"""Exercise the packaged frontend without root, a network or any real devices."""
import contextlib
import http.server
import json
import os
from pathlib import Path
import re
import shutil
import signal
import ssl
import struct
import subprocess as sp
import tempfile
import threading
import time
import unittest

PACKAGE = Path(__file__).resolve().parents[1] / "deploy/paperplane/frontend"
SSID = 'München:"A"'
HEX = SSID.encode().hex()
SECRET = 'secret:"$()!'


def _atomic_mkdir_override():
    """Return a POSIX-atomic mkdir path when host /bin/mkdir is uutils coreutils."""
    try:
        out = sp.run(["/bin/mkdir", "--version"], stdout=sp.PIPE, stderr=sp.STDOUT, text=True, timeout=5).stdout
    except (OSError, sp.SubprocessError):
        return None
    if "uutils" not in out.lower():
        return None
    return shutil.which("gnumkdir") or ("/bin/busybox" if Path("/bin/busybox").is_file() else None)


_ATOMIC_MKDIR = _atomic_mkdir_override()

# A player with the parts that matter for quitting: it answers TERM once, gets
# TERM when its parent dies, and writes through the mounts that exist by then.
GAME = '''#!/usr/bin/python3
import ctypes, os, signal, time
root, me, plan = os.environ["ROOT"], os.getpid(), os.environ["GAME"]
mark = root + "/tmp/pocket-core.saving"
start = open("/proc/self/stat").read().rsplit(") ", 1)[1].split()[19]
def through_mounts(path):
    rows = [row.split()[:2] for row in open(root + "/proc/mounts")]
    for source, target in sorted(rows, key=lambda row: -len(row[1])):
        if path.startswith(target + "/"):
            return source + path[len(target):]
    return path
signal.pthread_sigmask(signal.SIG_BLOCK, [signal.SIGTERM])
ctypes.CDLL(None).prctl(1, signal.SIGTERM)
os.symlink(f"/proc/{me}", f"{root}/proc/{me}")
open(root + "/playing", "w").close()
signal.sigwait([signal.SIGTERM])
if plan in ("slow", "claim"):
    # The real mark has no newline either.
    with open(mark, "w") as out:
        out.write(f"{me} {start}")
if plan in ("hang", "claim"):
    time.sleep(30)
time.sleep(1 if plan == "slow" else 0.3)
request = open(os.environ["PAPERPLANE_REQUEST"]).read().strip()
state = through_mounts(root + "/storage/roms/savestates/game.state")
os.makedirs(os.path.dirname(state), exist_ok=True)
with open(state, "w") as out:
    out.write("saved")
with open(root + "/events", "a") as log:
    print("saved before", request or "any request", file=log)
if plan == "slow":
    os.remove(mark)
    time.sleep(0.3)
'''


def left_behind(roots):
    """Processes that belong to these folders of the tests. All of them inherit ROOT; zombies don't count."""
    marks = [f"ROOT={root}".encode() for root in roots]
    found = {}
    for proc in Path("/proc").glob("[0-9]*"):
        with contextlib.suppress(OSError):
            env = (proc / "environ").read_bytes().split(b"\0")
            if any(mark in env for mark in marks) and " Z " not in (proc / "stat").read_text().rsplit(")", 1)[1][:3]:
                found[int(proc.name)] = (proc / "cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace").strip()
    return found


def end_left_behind(roots):
    """Kills them, and says which there were. A helper that is ending by itself gets a moment."""
    limit = time.monotonic() + 1
    while (found := left_behind(roots)) and time.monotonic() < limit:
        time.sleep(0.02)
    for pid in found:
        with contextlib.suppress(ProcessLookupError):
            os.kill(pid, signal.SIGKILL)
    return found


class Group(sp.Popen):
    """A command in a process group of its own: whatever it starts ends with it, also when a test fails or runs out of time."""

    def __init__(self, *args, **kwargs):
        super().__init__(*args, start_new_session=True, **kwargs)

    def running(self):
        self.poll()
        try:
            os.killpg(self.pid, 0)
        except ProcessLookupError:
            return False
        # Somebody else's zombies keep the group's number for a while.
        for stat in Path("/proc").glob("[0-9]*/stat"):
            with contextlib.suppress(OSError):
                state, _, group = stat.read_text().rsplit(")", 1)[1].split()[:3]
                if int(group) == self.pid and state not in "ZX":
                    return True
        return False

    def end(self):
        # TERM first: start.sh then ends its helpers and unmounts.
        for sig, seconds in ((signal.SIGTERM, 2), (signal.SIGKILL, 2)):
            if not self.running():
                break
            with contextlib.suppress(ProcessLookupError):
                os.killpg(self.pid, sig)
            limit = time.monotonic() + seconds
            while self.running() and time.monotonic() < limit:
                time.sleep(0.02)
        self.wait(timeout=2)

    def __exit__(self, *exc):
        self.end()
        super().__exit__(*exc)


# The folder of every test so far.
ROOTS = []


def tearDownModule():
    found = end_left_behind(ROOTS)
    print(f"{len(found)} processes left of {len(ROOTS)} test folders", flush=True)
    if found:
        raise AssertionError(f"left behind: {found}")


class Frontend(unittest.TestCase):
    shell = "/bin/dash"
    # Long enough for the HDMI watcher to look twice.
    watched = 0.5

    def put(self, path, body="", script=False):
        path = self.root / path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(("#!/bin/sh\n" if script else "") + body)
        if script or body.startswith("#!"):
            path.chmod(0o755)
        return path

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="pp-")
        self.addCleanup(tmp.cleanup)
        self.root = r = Path(tmp.name)
        ROOTS.append(r)
        self.addCleanup(self.nothing_left)
        self.events = self.put("events")
        self.mounts = self.put("proc/mounts")
        self.put("proc/bus/input/devices", 'N: Name="axp20x-pek"\nH: Handlers=kbd event7\n'
                 'N: Name="Codec Headphone Jack"\nH: Handlers=event9\n')
        self.put("sys/class/backlight/backlight/max_brightness", "240\n")
        self.put("sys/class/backlight/backlight/brightness", "10\n")
        self.put("run/ppwifi/summary")
        self.put("etc/ppwifi/device.conf")
        self.mark = self.put("tmp/pocket-core.saving")
        self.mark.unlink()
        self.addCleanup(self.end_games)
        self.put("run/ppbt/devices")
        self.put("run/paperplane/request")
        self.put("run/pocket-ui/headphones", "0\n")
        self.put("storage/.config/pocket-ui/volume", "5\n")
        self.put("radio", "off\n")
        self.put("bt", "off\n")
        self.put("run/pocket-ui/hwroot/sys/class/rfkill/rfkill0/soft", "1")
        self.front = r / "frontend"
        shutil.copytree(PACKAGE / "overlay/frontend/pocket-ui", self.front)
        self.app = self.front / "app"
        self.bin = self.app / "hwroot/usr/bin"
        self.start = self.front / "start.sh"
        self.put("shell", 'exec /bin/busybox sh "$@"\n', True)
        for script in [self.start, *self.bin.iterdir()]:
            self.assertTrue(os.access(script, os.X_OK), script)
            text = script.read_text().replace("#!/bin/sh", "#!" + (str(r / "shell") if self.shell == "ash" else self.shell))
            # Redirect only fixed system paths in disposable copies. The power
            # device appends to the event stream so ordering stays observable.
            text = text.replace(">/sys/power/state", '>>"$ROOT/events"')
            for path in ["/proc/mounts", "/proc/asound", "/proc/bus/input/devices", "/run/pocket-ui", "/run/ppbt",
                         "/run/ppwifi", "/run/ppnet", "/run/${service", "/etc/ppwifi/device.conf", "/sys/class/backlight/backlight", "/sys/class/power_supply/battery", "/sys/block/mmcblk0/stat", "/sys/block/mmcblk0/queue/read_ahead_kb", "/dev/rtc", "/sys/class/rtc/rtc1", "storage=/storage", "/bin/busybox",
                         "proc=/proc", "/run/paperplane-gamescard", "/dev/mmcblk1", "/sys/class/block", "system_certs=/etc/ssl/certs/ca-certificates.crt", "mark=/tmp/pocket-core.saving", "/tmp/pocket-core.effective-players.json"]:
                value = path.split("=")[-1]
                text = text.replace(path, path.replace(value, str(r) + value))
            text = text.replace(":/usr/sbin:/usr/bin:/sbin:/bin", ':$ROOT/bin:/usr/bin:/bin')
            text = text.replace("|| mount -o", '|| "$ROOT/bin/mount" -o').replace("then umount ", 'then "$ROOT/bin/umount" ')
            text = text.replace("mount -t ", '"$ROOT/bin/mount" -t ').replace('umount "$card2"', '"$ROOT/bin/umount" "$card2"')
            # ash runs its own sleep before one on the PATH; the tests count the looks for the second card.
            text = text.replace("sleep 0.2\n", '"$ROOT/bin/sleep" 0.2\n')
            text = text.replace("/sys/power/state", str(r / "power-state"))
            # BusyBox sh prefers its own sync and date over the ones in PATH.
            text = text.replace("\nsync ||", '\n"$ROOT/bin/sync" ||')
            text = text.replace("$(date +", '$("$ROOT/bin/date" +').replace(" date -s ", ' "$ROOT/bin/date" -s ')
            script.write_text(text)
        # Never look for games among the processes of the host.
        self.assertIn(f"\nproc={r}/proc\nmark={r}/tmp/", (self.bin / "game-end").read_text())
        self.env = dict(ROOT=str(r), PATH=f"{self.bin}:{r}/bin:/usr/bin:/bin",
                        PAPERPLANE_GAMES=str(r / "games"), PAPERPLANE_RUN=str(r / "run/paperplane"),
                        PAPERPLANE_LIB=str(r / "lib"), PAPERPLANE_FRONTEND_FOLDER=str(self.front),
                        PAPERPLANE_REQUEST=str(r / "run/paperplane/request"), POCKETUI_DRM_ROOT=str(r / "drm"),
                        POCKETUI_PROC_CMDLINE=str(r / "proc/cmdline"),
                        POCKETUI_DEVICE="rg35xx-sp", POCKETUI_HW_ROOT=str(r / "run/pocket-ui/hwroot"),
                        POCKETUI_BACKLIGHT=str(r / "sys/class/backlight/backlight"),
                        BRICK_STATE=str(r / "storage/.config/pocket-ui"), XDG_RUNTIME_DIR=str(r / "run/pocket-ui"),
                        BRICK_HEADPHONES=str(r / "run/pocket-ui/headphones"))
        self.put("lib/common.sh", '''
device_facts() { PP_DEVICE=rg35xx-sp; }
mark() { echo "$1" >>"$ROOT/events"; }
mount_games() { echo games >>"$ROOT/events"; [ "$FAIL" != games ]; }
''')
        self.put("bin/busybox", '''
if [ "$1" = modprobe ]; then
    echo "$*" >>"$ROOT/events"
    if [ "$2:$FAIL" = snd_soc_sunxi_machine: ]; then mkdir -p "$ROOT/proc/asound/HDMI/pcm0p"; fi
    exit 0
fi
[ "$1" != hwclock ] || { echo "$*" >>"$ROOT/events"; exit 1; }
exec /bin/busybox "$@"
''', True)
        self.put("bin/date", 'exec /bin/date "$@"\n', True)
        # A card's volume is a folder under cards/: mounting it puts a link to its tree at the mount point.
        self.put("bin/mount", '''
if [ "$1" = -t ]; then
    volume=$ROOT/cards/${5##*/}
    [ "$(cat "$volume/fs" 2>/dev/null)" = "$2" ] || exit 32
    case $4 in rw,*) mode=rw ;; *) mode=ro ;; esac
    [ ! -e "$volume/locked" ] || mode=ro
    if [ -e "$volume/slow" ]; then
        : >"$ROOT/mounting"
        n=0
        while [ ! -e "$ROOT/go" ] && [ "$n" -lt 2000 ]; do /bin/sleep 0.01; n=$((n+1)); done
    fi
    echo "card-mount ${5##*/} $2 $4" >>"$ROOT/events"
    rmdir "$6" && ln -s "$volume/tree" "$6" || exit 1
    echo "$5 $6 $2 $mode,noatime 0 0" >>"$ROOT/proc/mounts"
    exit 0
fi
echo "bind $4" >>"$ROOT/events"
if [ "$4" = "$ROOT/storage/cores" ]; then
    [ -d "$3" ] && [ -d "$4" ] || exit 1
    echo "cores $3" >>"$ROOT/events"
fi
[ "$FAIL" != "$(basename "$4")" ] || exit 1
echo "$3 $4 vfat rw 0 0" >>"$ROOT/proc/mounts"
''', True)
        self.put("bin/umount", '''
echo "unmount $1" >>"$ROOT/events"
if [ -L "$1" ]; then rm "$1" && mkdir "$1"; fi
awk -v path="$1" '$2!=path' "$ROOT/proc/mounts" >"$ROOT/m"
mv "$ROOT/m" "$ROOT/proc/mounts"
''', True)
        self.put("bin/sleep", 'exec /bin/sleep 0.01\n', True)
        self.put("lib/fatrepair.sh", '''
if [ "$1" = check ]; then [ -e "$ROOT/cards/${2##*/}/dirty" ]; exit; fi
echo "fatrepair $1 ${2##*/}" >>"$ROOT/events"
for save in "$ROOT/cards/${2##*/}/tree"/Roms/*/*.srm; do truncate -s 512 "$save"; done
''', True)
        if _ATOMIC_MKDIR:
            if _ATOMIC_MKDIR == "/bin/busybox":
                self.put("bin/mkdir", 'exec /bin/busybox mkdir "$@"\n', True)
            else:
                (r / "bin/mkdir").symlink_to(_ATOMIC_MKDIR)
        self.put("bin/sync", 'echo sync >>"$ROOT/events"\n', True)
        self.put("bin/amixer", 'echo "$*" >>"$ROOT/events"\n', True)
        self.put("frontend/app/bin/brick-hw", '''
echo "$1" >>"$ROOT/events"
case $1 in jack-get) echo 0;; *-watch) exec /bin/sleep 15;; esac
''', True)
        self.put("frontend/app/bin/pocket-fb", '''#!/usr/bin/python3
import os, signal, socket, struct, sys
def receive(sock):
    head = sock.recv(14, socket.MSG_WAITALL)
    size, kind = struct.unpack("<II", head[6:])
    return kind, sock.recv(size, socket.MSG_WAITALL).decode()
def send(sock, kind, text):
    sock.sendall(b"i3-ipc" + struct.pack("<II", len(text), kind) + text.encode())
if sys.argv[1] == "--ipc-send":
    sock = socket.socket(socket.AF_UNIX)
    sock.connect(sys.argv[2])
    send(sock, 0, sys.argv[3])
    reply = receive(sock)[1]
    print(reply)
    sys.exit('"success":true' not in reply)
with open(os.environ["ROOT"]+"/events", "a") as log:
    print("display", *sys.argv[1:], file=log)
    print("fb pid", os.getpid(), file=log)
if "--gl" in sys.argv and os.getenv("FAIL")=="gpu":
    os.kill(os.getpid(), signal.SIGALRM)
def stopping(*args):
    with open(os.environ["ROOT"]+"/sys/class/backlight/backlight/brightness") as light:
        with open(os.environ["ROOT"]+"/events", "a") as log:
            print("fb stopped", light.read().strip(), file=log)
    sys.exit(0)
signal.signal(signal.SIGTERM, stopping)
sockets = []
for name in ("WAYLAND_DISPLAY", "SWAYSOCK"):
    sock=socket.socket(socket.AF_UNIX)
    sock.bind(os.environ[name])
    sock.listen()
    sockets.append(sock)
if "--gl" in sys.argv and os.getenv("FAIL")=="late":
    import time
    while not os.path.exists(os.environ["ROOT"]+"/ready"):
        time.sleep(0.01)
    os.kill(os.getpid(), signal.SIGALRM)
# As the real one: a TV that does not come up leaves the framebuffer, FB-0.
name = "FB-0"
if "--gl" in sys.argv:
    name = "DPI-1" if "panel" in sys.argv else "FB-0" if os.path.exists(os.environ["ROOT"]+"/bad-tv") else "HDMI-A-1"
while True:
    conn = sockets[1].accept()[0]
    kind, text = receive(conn)
    if kind == 3:
        send(conn, 3, '[{"name":"%s"}]' % name)
    else:
        send(conn, 0, '[{"success":%s}]' % str(text != "pocket_gpu" or name != "FB-0").lower())
    conn.close()
''')
        self.put("frontend/app/bin/pocket-ui", '''
[ "$POCKETUI_HOST:$POCKETUI_DEVICE:$MESA_SHADER_CACHE_DISABLE" = paperplane:rg35xx-sp:true ] || exit 35
[ "$POCKETUI_FRAME_FILE" = "$PAPERPLANE_RUN/menu_first_draw" ] || exit 36
[ "$BRICK_POWER_DEV:$BRICK_JACK_DEV" = /dev/input/event7:/dev/input/event9 ] || exit 37
[ "$(cat "$XDG_RUNTIME_DIR/pocket-ui.pid")" = "$$" ] || exit 38
[ -z "$POCKETUI_BRICK_CARD" ] || exit 39
[ "$POCKETUI_SYSTEM_CFG" = "$ROOT/storage/.config/system/configs/system.cfg" ] || exit 40
echo "ui $0" >>"$ROOT/events"
echo "player $POCKETUI_HOST_BIN|$POCKETUI_CORES|$POCKET_CORE_BRICK_DIRECT|$POCKET_CORE_BRICK_DMABUF|$POCKET_CORE_SOFTWARE|$BRICK_RUN" >>"$ROOT/events"
if [ "$FAIL" = late ]; then touch "$ROOT/ready"; /bin/sleep 0.1; fi
exit 17
''', True)
        for tool in ("ppwifi", "ppbt"):
            self.put("lib/" + tool, '''
tool=$(basename "$0")
file=$ROOT/radio
[ "$tool" = ppwifi ] || file=$ROOT/bt
case "$1" in
    suspend)
        if [ "$tool" = ppbt ]; then [ "$PPBT_WIFI_PID" -gt 1 ] || exit 1
        else sleep 0.02; fi
        echo "$tool suspend" >>"$ROOT/events"
        [ "$FAIL" != "$tool" ] ;;
    resume) echo "$tool resume" >>"$ROOT/events" ;;
    on|off)
        echo "$1" >"$file.next"
        echo starting >"$file"
        [ "$tool" != ppwifi ] || echo starting >"$ROOT/run/ppwifi/state" ;;
    status)
        echo "state=$(cat "$file")"
        if [ -f "$file.next" ]; then mv "$file.next" "$file"; fi
        if [ -f "$file.reply" ]; then cat "$file.reply"; fi ;;
    scan) echo "scan=done count=1" >"$file.reply" ;;
    scan_results|list) cat "$ROOT/$1" ;;
    connect_hex)
        echo "$1 $2" >>"$ROOT/events"
        echo "$3" >&2
        if [ "$FAIL" = key ]; then result="failed reason=wrong_password"; else result=ok; fi
        echo "connect=$result ssid_hex=$2" >"$file.reply" ;;
    pair|connect|disconnect|forget)
        echo "$tool $1 $2" >>"$ROOT/events"
        printf 'op=%s\\nop_id=%s\\nop_state=ok\\n' "$1" "$2" >"$file.reply" ;;
    forget_hex) echo "$1 $2" >>"$ROOT/events" ;;
    *) exit 2 ;;
esac
''', True)

    def nothing_left(self):
        self.assertEqual(end_left_behind([self.root]), {}, "still running after the test")

    def games(self):
        """The games of this test that still run, without zombies."""
        found = []
        for link in (self.root / "proc").glob("[0-9]*"):
            try:
                if link.is_symlink() and ") Z " not in (link / "stat").read_text():
                    found.append(int(link.name))
            except OSError:
                pass
        return found

    def end_games(self):
        for pid in self.games():
            os.kill(pid, signal.SIGKILL)

    def wait_until(self, done, what):
        limit = time.monotonic() + 5
        while not done():
            self.assertLess(time.monotonic(), limit, what)
            time.sleep(0.01)

    def play(self, plan):
        """A running game started by the test itself."""
        (self.root / "playing").unlink(missing_ok=True)
        game = Group([self.put("frontend/app/bin/pocket-core", GAME)], env=dict(self.env, GAME=plan))
        self.addCleanup(game.end)
        self.wait_until((self.root / "playing").exists, "game start")
        return game

    def call(self, cmd, *args, rc=0, timeout=6, **extra):
        exe = self.start if cmd == "start" else self.bin / cmd
        with Group([exe, *args], env=dict(self.env, **extra), stdout=sp.PIPE, stderr=sp.PIPE, text=True) as out:
            stdout, stderr = out.communicate(timeout=timeout)
        self.assertNotIn(SECRET, stdout + stderr + self.events.read_text())
        if out.returncode != rc and (self.root / "games/pocket-ui/logs/boot.log").exists():
            print((self.root / "games/pocket-ui/logs/boot.log").read_text())
        self.assertEqual(out.returncode, rc, (cmd, stdout, stderr, self.events.read_text()))
        return stdout.strip()

    def test_nothing_outlives_a_call_that_hangs(self):
        self.put(self.app / "bin/pocket-core", GAME)
        self.put(self.app / "bin/pocket-ui", '"$POCKETUI_HOST_BIN" &\nwhile :; do /bin/sleep 0.01; done\n', True)
        self.put("drm/card1-HDMI-A-1/status", "disconnected\n")
        with self.assertRaises(sp.TimeoutExpired):
            self.call("start", timeout=1.5, GAME="hang")
        self.assertTrue((self.root / "playing").exists(), "it had started everything")
        self.assertEqual(left_behind([self.root]), {})

    def test_start_names_the_file_of_runs_on(self):
        self.put(self.app / "bin/pocket-ui", 'echo "cfg $POCKETUI_SYSTEM_CFG" >>"$ROOT/events"\n', True)
        self.call("start", POCKETUI_SYSTEM_CFG="/elsewhere")
        self.assertIn(f"cfg {self.root}/storage/.config/system/configs/system.cfg", self.events.read_text().splitlines())

    def test_start_gives_pocket_ui_the_name_it_knows_the_model_by(self):
        self.put(self.app / "bin/pocket-ui", 'echo "device $POCKETUI_DEVICE" >>"$ROOT/events"\n', True)
        common = self.root / "lib/common.sh"
        text = common.read_text()
        for name, known in (
            ("rg40xxh", "rg40xx-h"),
            ("RG40XXH", "rg40xx-h"),
            ("Rg40xx-H", "rg40xx-h"),
            ("RG40XX-H", "rg40xx-h"),
            ("rg40xxv", "rg40xx-v"),
            ("RG40XXV", "rg40xx-v"),
            ("Rg40xx-V", "rg40xx-v"),
            ("RG40XX-V", "rg40xx-v"),
            ("rg34xx-sp", "rg34xx-sp"),
        ):
            with self.subTest(PP_DEVICE=name):
                common.write_text(text.replace("PP_DEVICE=rg35xx-sp", "PP_DEVICE=" + name))
                self.events.write_text("")
                self.call("start")
                self.assertEqual([line for line in self.events.read_text().splitlines() if line.startswith("device ")],
                                 ["device " + known])

    def test_panel_turn_from_proc_cmdline(self):
        """A rotated portrait panel (pp_rotate=270|90) starts pocket-fb in CPU turn mode without --gl."""
        self.put(self.app / "bin/pocket-ui", 'echo "device $POCKETUI_DEVICE" >>"$ROOT/events"\n', True)
        common = self.root / "lib/common.sh"
        base_common = common.read_text()
        cases = (
            ("rg28xx", "console=ttyS0 pp_screen=480x640 pp_rotate=270 quiet\n", "--turn ccw"),
            ("rg28xx", "pp_rotate=270 quiet\n", "--turn ccw"),
            ("rg28xx", "console=ttyS0 pp_rotate=270", "--turn ccw"),
            ("rg28xx", "console=ttyS0\tpp_rotate=270\tfoo=*\n", "--turn ccw"),
            ("rg28xx", "pp_rotate=0 pp_rotate=270\n", "--turn ccw"),
            ("rg28xx", "console=ttyS0 pp_rotate=90 quiet\n", "--turn cw"),
            ("rg28xx", "pp_rotate=90", "--turn cw"),
            ("rg35xx-plus", "console=ttyS0 pp_screen=640x480 pp_rotate=0 quiet\n", ""),
            ("rg35xx-plus", "console=ttyS0 pp_screen=640x480 quiet\n", ""),
            ("rg35xx-plus", None, ""),
            ("rg35xx-plus", "foo_pp_rotate=270 pp_rotate=2700 pp_rotate=90x\n", ""),
            ("rg35xx-plus", "pp_rotate=270 pp_rotate=0\n", ""),
        )
        for device, cmdline, expected_turn in cases:
            with self.subTest(device=device, cmdline=cmdline):
                common.write_text(base_common.replace("PP_DEVICE=rg35xx-sp", "PP_DEVICE=" + device))
                cmdline_path = self.root / "proc/cmdline-case"
                cmdline_path.unlink(missing_ok=True)
                if cmdline is not None:
                    self.put("proc/cmdline-case", cmdline)
                self.events.write_text("")
                self.call("start", POCKETUI_PROC_CMDLINE=str(cmdline_path))
                lines = self.events.read_text().splitlines()
                displays = [line for line in lines if line.startswith("display ")]
                self.assertEqual(len(displays), 1, lines)
                self.assertEqual([line for line in lines if line.startswith("device ")], ["device " + device])
                if expected_turn:
                    self.assertTrue(displays[0].endswith("--sockets-first " + expected_turn), displays[0])
                    self.assertNotIn("--gl", displays[0])
                    self.assertNotIn("--output", displays[0])
                else:
                    self.assertTrue(displays[0].endswith("--sockets-first --output panel --gl --gl-window gbm --gl-trust --dmabuf"),
                                    displays[0])
                    self.assertNotIn("--turn", displays[0])

    def test_panel_turn_disables_hdmi_watcher(self):
        """With --turn active on the panel, gl is cleared so start_hdmi_watch does not start."""
        cmdline = self.put("proc/cmdline-rg28xx", "console=ttyS0 pp_screen=480x640 pp_rotate=270\n")
        self.put("run/paperplane/menu_first_draw")
        with self.session(awake=False, POCKETUI_PROC_CMDLINE=str(cmdline)):
            self.assertEqual(self.uis(1), ["ui panel=180 sound="])
            displays = [line for line in self.log() if line.startswith("display ")]
            self.assertEqual(len(displays), 1, displays)
            self.assertTrue(displays[0].endswith("--sockets-first --turn ccw"), displays[0])
            self.assertNotIn("--gl", displays[0])
            self.port.write_text("connected\n")
            time.sleep(self.watched)
            self.assertEqual(len([line for line in self.log() if line.startswith("ui ")]), 1, self.log())
            self.assertFalse((self.root / "run/pocket-ui/hdmi-awake").exists())

    def card(self, *volumes, table=True):
        """A card in the second slot. A volume: (filesystem, size, paths on it, flags); a path ending in / is a folder."""
        self.put("dev/mmcblk1")
        trees = []
        for number, (fs, size, paths, *flags) in enumerate(volumes, 1):
            name = f"mmcblk1p{number}" if table else "mmcblk1"
            self.put(f"dev/{name}")
            self.put(f"cards/{name}/fs", fs)
            self.put(f"sys/class/block/{name}/size", f"{size}\n")
            for flag in flags:
                self.put(f"cards/{name}/{flag}")
            tree = self.root / "cards" / name / "tree"
            tree.mkdir()
            for path in paths:
                if path.endswith("/"):
                    (tree / path).mkdir(parents=True, exist_ok=True)
                else:
                    self.put(tree / path, path)
            trees.append(tree)
        return trees

    def on_the_cards(self):
        """Every name and byte on the card's volumes: nothing of it may be moved, renamed, added or changed."""
        top = self.root / "cards"
        return {str(p.relative_to(top)): p.read_bytes() if p.is_file() else None for p in top.rglob("*")}

    def waiting_ui(self, before=":"):
        """pocket-ui as far as the second card goes: it starts, and while the start script still looks at the slot it
        waits for the file it was told."""
        self.put("frontend/app/bin/pocket-ui", """
seen() { echo "$1 $(cat "$XDG_RUNTIME_DIR/games-card-root" 2>/dev/null)|$(cat "$XDG_RUNTIME_DIR/games-card-note" 2>/dev/null)" >>"$ROOT/events"; }
echo "pending $POCKETUI_GAMES_CARD_PENDING" >>"$ROOT/events"
seen before
""" + before + """
n=0
while [ -n "$POCKETUI_GAMES_CARD_PENDING" ] && [ ! -e "$POCKETUI_GAMES_CARD_PENDING" ] && [ "$n" -lt 1000 ]; do
    /bin/sleep 0.01; n=$((n+1))
done
seen card
exit 17
""", True)

    def start_with_card(self):
        """What pocket-ui finds when it starts: the games' folder below the mount ("." is its top) and the word to say."""
        self.waiting_ui()
        before = self.on_the_cards() if (self.root / "cards").exists() else {}
        self.events.write_text("")
        self.call("start", rc=17)
        if before:
            self.assertEqual(self.on_the_cards(), before, "the card was written to")
        seen = [line[5:] for line in self.events.read_text().splitlines() if line.startswith("card ")]
        self.assertEqual(len(seen), 1, self.events.read_text())
        root, note = seen[0].split("|")
        mount = str(self.root / "run/paperplane-gamescard")
        if root:
            self.assertTrue(root == mount or root.startswith(mount + "/"), root)
            root = root[len(mount) + 1:] or "."
        return root, note

    def written_to(self):
        return [line.split()[1] for line in self.log() if line.startswith("card-mount ") and line.split()[3].startswith("rw,")]

    def forget_card(self):
        for folder in ("cards", "sys/class/block", "run/paperplane-gamescard"):
            path = self.root / folder
            if path.is_symlink():
                path.unlink()
            else:
                shutil.rmtree(path, ignore_errors=True)
        for node in (self.root / "dev").glob("mmcblk1*"):
            node.unlink()
        self.mounts.write_text("")

    def test_cards_of_other_systems_join_the_shelf_as_they_are(self):
        boot = ("vfat", 100, ["boot.ini", "Image", "rk3326.dtb", "roms/gba/"])
        rootfs = ("ext4", 800, ["bin/", "etc/fstab", "roms/"])
        easyroms = ["gba/Metroid.gba", "gba/Metroid.srm", "snes/Zelda.sfc", "psx/", "bios/scph1001.bin"]
        cards = {
            "muOS": ([("exfat", 900, ["ROMS/Nintendo Game Boy Advance/Metroid.gba", "MUOS/save/file/mGBA/Metroid.srm"])],
                     "ROMS", "mmcblk1p1"),
            "Knulli": ([("ext4", 900, ["roms/gba/Metroid.gba", "saves/gba/Metroid.srm", "bios/", "system/"])],
                       "roms", "mmcblk1p1"),
            "NextUI": ([("vfat", 900, ["Roms/Game Boy Advance (GBA)/Metroid.gba", "Saves/GBA/Metroid.gba.sav",
                                       "Bios/GBA/", ".system/", "trimui/"])], "Roms", "mmcblk1p1"),
            "ArkOS": ([boot, rootfs, ("exfat", 90000, easyroms)], ".", "mmcblk1p3"),
            "dArkOS with a leftover roms folder": ([boot, rootfs, ("exfat", 90000, [*easyroms, "roms/gba/", "roms/nes/"])],
                                                   ".", "mmcblk1p3"),
            "ROCKNIX system card": ([("vfat", 2000, ["KERNEL", "SYSTEM", "extlinux/"]),
                                     ("ext4", 90000, ["roms/gba/Metroid.gba", "roms/gba/Metroid.srm", ".config/"])],
                                    "roms", "mmcblk1p2"),
            "ROCKNIX games card": ([("ext4", 900, ["roms/gba/Metroid.gba", "roms/savestates/gba/", "lost+found/"])],
                                   "roms", "mmcblk1p1"),
            "BaseOS": ([("vfat", 900, ["Roms/GBA/Metroid.gba", "Saves/savestates/", "System/launch_frontend.sh",
                                       "pocket-ui/start.sh"])], "Roms", "mmcblk1p1"),
        }
        for name, (volumes, games, part) in cards.items():
            with self.subTest(card=name):
                self.forget_card()
                self.card(*volumes)
                self.assertEqual(self.start_with_card(), (games, ""))
                self.assertEqual(self.written_to(), [part], "only the games' volume is mounted for writing")
                # Looked at, then mounted for the saves.
                self.assertEqual(len([line for line in self.log() if line.startswith(f"card-mount {part} ")]), 2)
                # It stays for the system's shutdown to unmount; the first card's folders are GAMES's own.
                self.assertEqual([row.split()[:2] for row in self.mounts.read_text().splitlines()],
                                 [[str(self.root / "dev" / part), str(self.root / "run/paperplane-gamescard")]])
                self.assertIn(f"bind {self.root}/storage/roms", self.log())

    def test_a_card_without_a_partition_table(self):
        self.card(("exfat", 900, ["Roms/GBA/Metroid.gba"]), table=False)
        self.assertEqual(self.start_with_card(), ("Roms", ""))

    def test_an_empty_slot_costs_nothing(self):
        self.assertEqual(self.start_with_card(), ("", ""))
        self.assertNotIn("modprobe exfat", self.log())
        self.assertFalse((self.root / "run/paperplane-gamescard").exists())

    def test_a_card_that_cannot_be_used_is_said_and_left_alone(self):
        games = ["Roms/GBA/Metroid.gba"]
        cards = {
            "NTFS": ([("ntfs", 900, games)], "unreadable"),
            "empty": ([("vfat", 900, [])], "nogames"),
            "empty but for a computer's folders": ([("exfat", 900, ["System Volume Information/", ".Trashes/"])], "nogames"),
            "photos": ([("vfat", 900, ["DCIM/100/photo.jpg"])], "nogames"),
            "an empty Roms folder": ([("vfat", 900, ["Roms/"])], "nogames"),
            "read only": ([("vfat", 900, games, "locked")], "readonly"),
            "a start card": ([("vfat", 900, ["KERNEL", "SYSTEM", "Roms/GBA/Metroid.gba"])], ""),
            "a Linux system": ([("vfat", 100, ["extlinux/"]), ("ext4", 900, ["bin/", "etc/", "roms/"])], ""),
        }
        for name, (volumes, note) in cards.items():
            with self.subTest(card=name):
                self.forget_card()
                self.card(*volumes)
                self.assertEqual(self.start_with_card(), ("", note))
                self.assertEqual(self.mounts.read_text(), "", "nothing of it stays mounted")
                if name != "read only":
                    self.assertEqual(self.written_to(), [])

    def test_a_full_card_needs_no_room_for_the_start(self):
        tree, = self.card(("vfat", 900, ["Roms/GBA/Metroid.gba"]))
        folders = [tree, *(p for p in tree.rglob("*") if p.is_dir())]
        for folder in folders:
            folder.chmod(0o555)
        try:
            self.assertEqual(self.start_with_card(), ("Roms", ""))
        finally:
            for folder in folders:
                folder.chmod(0o755)

    def test_a_card_that_was_not_unmounted_is_mounted_as_it_is(self):
        for fs in ("vfat", "exfat", "ext4"):
            with self.subTest(fs=fs):
                self.forget_card()
                tree = self.card((fs, 900, ["Roms/GBA/Metroid.gba"], "dirty"))[0]
                (tree / "Roms/GBA/Metroid.srm").write_bytes(b"s" * 8192)
                self.assertEqual(self.start_with_card(), ("Roms", ""))
                self.assertEqual((tree / "Roms/GBA/Metroid.srm").stat().st_size, 8192)
                self.assertNotIn("fatrepair SD2 mmcblk1p1", self.log())

    def card_events(self):
        return [line for line in self.log() if line.startswith(("pending ", "before ", "card "))]

    def test_the_shelf_does_not_wait_for_the_card(self):
        self.card(("vfat", 900, ["Roms/GBA/Metroid.gba"], "slow"))
        self.put("bin/sleep", '''
[ "$1" != 0.02 ] || [ ! -e "$ROOT/mounting" ] || echo waited >>"$ROOT/events"
exec /bin/sleep 0.01
''', True)
        self.waiting_ui(before=': >"$ROOT/go"')
        self.call("start", rc=17, timeout=30)
        root = self.root / "run/paperplane-gamescard/Roms"
        done = self.root / "run/pocket-ui/games-card-done"
        self.assertEqual(self.card_events(), [f"pending {done}", "before |", f"card {root}|"])
        # A few looks for the display's sockets, not one wait for the card.
        self.assertLess(self.log().count("waited"), 50)

    def test_a_card_that_appears_after_the_start_still_joins_the_shelf(self):
        self.card(("vfat", 900, ["Roms/GBA/Metroid.gba"]))
        for node in (self.root / "dev").glob("mmcblk1*"):
            node.unlink()
        # The kernel finds it at the third look.
        self.put("bin/sleep", '''
if [ "$1" = 0.2 ]; then
    echo look >>"$ROOT/events"
    if [ "$(grep -c "^look$" "$ROOT/events")" = 3 ]; then : >"$ROOT/dev/mmcblk1p1"; : >"$ROOT/dev/mmcblk1"; fi
fi
exec /bin/sleep 0.01
''', True)
        self.waiting_ui()
        self.call("start", rc=17, timeout=30)
        root = self.root / "run/paperplane-gamescard/Roms"
        self.assertEqual(self.card_events()[-1], f"card {root}|")

    def test_without_a_card_the_look_ends_by_itself(self):
        self.put("bin/sleep", '''
[ "$1" != 0.2 ] || echo look >>"$ROOT/events"
exec /bin/sleep 0.01
''', True)
        self.waiting_ui()
        self.call("start", rc=17, timeout=30)
        done = self.root / "run/pocket-ui/games-card-done"
        self.assertEqual(self.card_events(), [f"pending {done}", "before |", "card |"])
        self.assertTrue(done.exists())
        # A few seconds of looking, then nothing of it is left.
        self.assertEqual(self.log().count("look"), 25)
        self.assertNotIn("modprobe exfat", self.log())

    def test_a_session_that_ends_takes_the_look_with_it(self):
        self.put("bin/sleep", '''
if [ "$1" = 0.2 ]; then echo look >>"$ROOT/events"; exec /bin/sleep 0.1; fi
exec /bin/sleep 0.01
''', True)
        self.put("frontend/app/bin/pocket-ui", "exit 17\n", True)
        self.call("start", rc=17)
        self.assertLess(self.log().count("look"), 25)
        self.assertEqual(end_left_behind([self.root]), {})

    def test_the_next_session_finds_the_card_still_mounted(self):
        self.card(("vfat", 900, ["Roms/GBA/Metroid.gba"]))
        self.assertEqual(self.start_with_card(), ("Roms", ""))
        self.assertEqual(self.start_with_card(), ("Roms", ""))
        self.assertEqual(self.written_to(), [])
        # Taken out in between: the next start names no card.
        (self.root / "dev/mmcblk1").unlink()
        self.assertEqual(self.start_with_card(), ("", ""))

    def test_start(self):
        meta = json.loads((PACKAGE / "frontend.json").read_text())
        self.assertEqual(meta, dict(format=1, name="pocket-ui", build_prefix="pu", overlay="overlay",
                                    logo="on", wifi_sleep_hook=True, game_partition_dirs=["Roms", "Saves", "pocket-ui"]))
        self.assertTrue((PACKAGE / "overlay/storage/.pocket-ui").exists())
        self.call("start", rc=17)
        lines = self.events.read_text().splitlines()
        self.assertIn("modprobe panfrost", lines)
        self.assertIn(f"player ||0|1|1|{self.root}/run/pocket-ui", lines)
        self.assertTrue((Path(self.env["POCKETUI_HW_ROOT"]) / "run/systemd/system").is_dir())
        order = ["start_enter", "games", "bind", "display", "seed-rng", "-q", "ui", "unmount"]
        positions = [next(i for i, line in enumerate(lines) if line.startswith(k)) for k in order]
        self.assertEqual(positions, sorted(positions))
        self.assertEqual(lines[-3:], ["unmount " + str(self.root / d) for d in
                                      ["storage/roms/savestates", "storage/roms", "storage"]])
        self.assertEqual(self.mounts.read_text(), "")
        self.assertTrue(any(line.endswith("--sockets-first --output panel --gl --gl-window gbm --gl-trust --dmabuf") for line in lines))
        self.assertEqual(sum(line.startswith("display") for line in lines), 1)
        self.assertNotIn("sunxi", " ".join(lines))
        self.assertTrue((self.root / "storage" / "home" / ".asoundrc").is_file())
        self.assertTrue((self.root / "storage/.config/emulationstation/es_systems.cfg").is_file())

    def slow_mixer(self, body=""):
        """A mixer that takes its time and says when each call begins and is over."""
        self.put("bin/amixer", f'''
echo "mixer begins ${{5#name=}}" >>"$ROOT/events"
/bin/sleep 0.05
{body}
echo "mixer ends ${{5#name=}} $6" >>"$ROOT/events"
''', True)

    def test_the_display_starts_first_and_the_sound_is_set_before_the_menu(self):
        """The first screen takes long to come up: the rest runs meanwhile, and all of it before pocket-ui."""
        self.slow_mixer()
        self.put(self.app / "bin/pocket-core", "exit 0", True)
        for saved, plugged in (("50", False), ("0", False), ("0", True)):
            with self.subTest(saved=saved, plugged=plugged):
                self.put("games/pocket-ui/storage/.config/pocket-ui/volume", saved + "\n")
                self.put("storage/.config/pocket-ui/volume", saved + "\n")
                self.events.write_text("")
                with self.session(plugged=plugged):
                    self.uis(1)
                    lines = self.log()
                def at(start):
                    return next(i for i, line in enumerate(lines) if line.startswith(start))
                display, ui = at("display "), at("ui ")
                for later in ("seed-rng", "cores ", "jack-get", "mixer begins", "jack-watch", "power-watch"):
                    self.assertLess(display, at(later), (later, lines))
                    self.assertLess(at(later), ui, (later, lines))
                begun = [i for i, line in enumerate(lines) if line.startswith("mixer begins")]
                ended = [i for i, line in enumerate(lines) if line.startswith("mixer ends")]
                self.assertEqual((len(begun), len(ended)), (5, 5), lines)
                self.assertLess(ended[-1], ui, lines)
                if saved == "0":
                    self.assertIn("mixer ends Speaker Switch off", lines[:ui])
                    self.assertIn("mixer ends Line Out Playback Volume 0", lines[:ui])
                # The light is the first start's by then, and dark while the TV has the picture.
                self.assertEqual(lines[ui], "ui panel=0 sound=HDMI" if plugged else "ui panel=180 sound=")
                shutil.rmtree(self.root / "run/pocket-ui/player")
                (self.root / "run/pocket-ui/audio-route").unlink(missing_ok=True)

    def display_that(self, body):
        """The display, after something of the test's own."""
        path = self.app / "bin/pocket-fb"
        path.rename(path.with_suffix(".real"))
        self.put(path, body + '\nexec "$0.real" "$@"\n', True)

    def test_the_paths_are_ready_while_the_display_still_loads(self):
        """The GPU driver takes its time: the folders and links are made meanwhile, not after it."""
        self.display_that("""
case "$*" in *--ipc-send*) exec "$0.real" "$@" ;; esac
n=0
until [ -e "$ROOT/run/pocket-ui/hwroot/sys/class/power_supply" ] && [ -e "$HOME/.asoundrc" ]; do
    [ "$n" -lt 100 ] || break
    n=$((n+1))
    /bin/sleep 0.01
done
[ "$n" -lt 100 ] || echo "paths came late" >>"$ROOT/events"
echo "sockets" >>"$ROOT/events"
""")
        shutil.rmtree(self.root / "run/pocket-ui/hwroot")
        with self.session():
            self.uis(1)
            lines = self.log()
            self.assertNotIn("paths came late", lines)
            # The rest still waits for the display: no sound is set and no menu runs without it.
            for later in ("seed-rng", "ui panel=180 sound="):
                self.assertLess(lines.index("sockets"), lines.index(later), lines)

    def test_a_start_with_the_tv_makes_the_same_paths(self):
        shutil.rmtree(self.root / "run/pocket-ui/hwroot")
        with self.session(plugged=True):
            self.assertEqual(self.uis(1), ["ui panel=0 sound=HDMI"])
            hw = Path(self.env["POCKETUI_HW_ROOT"])
            self.assertEqual(os.readlink(hw / "usr/bin"), str(self.bin))
            self.assertEqual(os.readlink(hw / "sys/class/backlight"), str(self.root / "run/pocket-ui/tv-light"))
            self.assertTrue((self.root / "storage" / "home" / ".asoundrc").is_file())
            self.port.write_text("disconnected\n")
            self.uis(2)
            self.assertEqual(os.readlink(hw / "sys/class/backlight"), "/sys/class/backlight")

    def test_paths_that_cannot_be_made_end_the_start(self):
        shutil.rmtree(self.root / "run/pocket-ui/hwroot")
        self.put("run/pocket-ui/hwroot", "in the way")
        self.call("start", rc=78)
        self.assertIn("Cannot prepare hardware", (self.root / "run/paperplane/frontend_reason").read_text())
        self.assertNotIn("ui ", self.events.read_text())
        self.assertEqual(self.mounts.read_text(), "")

    def test_slow_paths_do_not_lengthen_the_wait_for_the_display(self):
        """The limit counts from the start of the display, or a dead one would hold up the menu for longer."""
        self.start.write_text(self.start.read_text().replace("-lt 600 ]", "-lt 100 ]"))
        self.put(self.app / "bin/pocket-fb", """
echo "display $*" >>"$ROOT/events"
case "$*" in *--gl*) exec /bin/sleep 15 ;; esac
exit 1
""", True)
        waits = {}
        for slow in ("0", "1.5"):
            shutil.rmtree(self.root / "run/pocket-ui/hwroot", ignore_errors=True)
            self.put("bin/busybox", f"""
case "$*" in modprobe*) exit 0 ;; "awk /^N"*) /bin/sleep {slow} ;; esac
exec /bin/busybox "$@"
""", True)
            began = time.monotonic()
            self.call("start", rc=78, timeout=12)
            waits[slow] = time.monotonic() - began
        # BusyBox counts real hundredths, dash the test's short ones: either way the slow part is not added in full.
        self.assertLess(waits["1.5"], waits["0"] + 1.2, waits)

    def test_a_card_that_takes_no_writes_and_a_broken_chip_stay_silent_from_the_start(self):
        """0 % that could not be saved lasts through a new session, whatever the chip refuses."""
        # Every line for the log fails as on a full card, and the settings can't be written.
        logs = self.root / "games/pocket-ui/logs"
        logs.mkdir(parents=True)
        (logs / "boot.log").symlink_to("/dev/full")
        state = self.root / "storage/.config/pocket-ui"
        self.addCleanup(state.chmod, 0o755)
        for broken in ("", "Speaker Switch", "Line Out Playback Volume"):
            with self.subTest(broken=broken):
                # The saved level is loud; the mark of the 0 % says otherwise (`volume`).
                self.put("games/pocket-ui/storage/.config/pocket-ui/volume", "80\n")
                self.put("storage/.config/pocket-ui/volume", "80\n")
                self.put("run/pocket-ui/muted", "unsaved\n")
                state.chmod(0o555)
                self.slow_mixer(f'[ "${{5#name=}}" != "{broken}" ] || exit 1')
                self.events.write_text("")
                with Group([self.start], env=self.env, stdout=sp.DEVNULL, stderr=sp.DEVNULL) as start:
                    self.assertEqual(start.wait(timeout=6), 17, self.log())
                state.chmod(0o755)
                lines = self.log()
                before = lines[:next(i for i, line in enumerate(lines) if line.startswith("ui "))]
                self.assertTrue(any(line.startswith("display ") for line in before), lines)
                chip = {}
                for line in before:
                    if line.startswith("mixer ends "):
                        name, value = line.removeprefix("mixer ends ").rsplit(" ", 1)
                        chip[name] = value
                if broken:
                    self.assertEqual(chip.get("Line Out Playback Switch"), "off", before)
                else:
                    self.assertEqual((chip["Speaker Switch"], chip["Line Out Playback Volume"]), ("off", "0"), before)

    def test_only_the_menu_gets_a_second_arena(self):
        """pocket-ui paints on several threads. The player, started by it, must not inherit that."""
        for name in ("pocket-fb", "pocket-ui"):
            path = self.app / "bin" / name
            path.rename(path.with_suffix(".real"))
            self.put(path, f'echo "{name} arenas $MALLOC_ARENA_MAX" >>"$ROOT/events"\nexec "$0.real" "$@"\n', True)
        self.put(self.app / "bin/pocket-core", 'echo "core arenas $MALLOC_ARENA_MAX" >>"$ROOT/events"\n', True)
        self.put(self.app / "bin/pocket-ui.real", '"$POCKETUI_HOST_BIN" core "a game.z64"\nexit 17\n', True)
        self.call("start", rc=17)
        self.assertEqual([line for line in self.events.read_text().splitlines() if " arenas " in line],
                         ["pocket-fb arenas 1", "pocket-ui arenas 2", "core arenas 1"])

    def test_the_menu_is_told_the_program_behind_the_player_script(self):
        """Pocket Media copies the player's program, not the script games start through (`addons::loader::player_program`)."""
        self.put(self.app / "bin/pocket-core", "exit 0", True)
        self.put(self.app / "bin/pocket-ui", 'echo "behind $PAPERPLANE_PLAYER" >>"$ROOT/events"\nexit 17\n', True)
        self.call("start", rc=17)
        self.assertIn(f"behind {self.app}/bin/pocket-core", self.events.read_text().splitlines())

    def test_the_player_is_written_only_when_it_differs(self):
        self.put(self.app / "bin/pocket-core", "exit 0", True)
        player = self.root / "run/pocket-ui/player/pocket-core"
        self.call("start", rc=17)
        first, body = player.stat(), player.read_text()
        self.call("start", rc=17)
        self.assertEqual((player.stat().st_ino, player.stat().st_mtime_ns), (first.st_ino, first.st_mtime_ns))
        for spoil in (lambda: player.write_text("#!/bin/sh\nexit 1\n"), lambda: player.chmod(0o644), player.unlink):
            spoil()
            self.call("start", rc=17)
            self.assertEqual((player.read_text(), player.stat().st_mode & 0o777), (body, 0o755))

    def test_input_devices(self):
        """The power button and the jack are found whatever their numbers and order; one that is not there stays empty."""
        power = 'N: Name="axp20x-pek"\nP: Phys=m1kbd/input2\nH: Handlers=kbd event%s\n\n'
        jack = 'N: Name="Codec Headphone Jack"\nH: Handlers=event%s\n\n'
        pad = 'N: Name="H700 Gamepad"\nH: Handlers=event0 js0\n\n'
        bare = 'N: Name="A Headset without events"\nH: Handlers=kbd\n\n'
        self.put(self.app / "bin/pocket-ui", 'echo "input $BRICK_POWER_DEV|$BRICK_JACK_DEV" >>"$ROOT/events"\nexit 17\n', True)
        for body, found in ((pad + power % 1 + jack % 2, "/dev/input/event1|/dev/input/event2"),
                            (jack % 12 + pad + power % 3, "/dev/input/event3|/dev/input/event12"),
                            (power % 4 + power % 5 + bare + jack % 6 + jack % 7, "/dev/input/event4|/dev/input/event6"),
                            (pad + power % 1, "/dev/input/event1|"), (jack % 2, "|/dev/input/event2"), (pad, "|"), ("", "|")):
            with self.subTest(body=body):
                self.put("proc/bus/input/devices", body)
                self.events.write_text("")
                self.call("start", rc=17)
                self.assertIn("input " + found, self.events.read_text().splitlines())

    def without_host_curl(self):
        """The host's programs without its curl."""
        tools = self.root / "tools"
        tools.mkdir()
        for folder in ("/usr/bin", "/bin"):
            for tool in os.scandir(folder):
                if tool.name != "curl" and not os.path.lexists(tools / tool.name):
                    (tools / tool.name).symlink_to(tool.path)
        text = self.start.read_text()
        self.assertEqual(text.count(":$ROOT/bin:/usr/bin:/bin"), 1)
        self.start.write_text(text.replace(":$ROOT/bin:/usr/bin:/bin", ":$ROOT/bin:$ROOT/tools"))

    def test_romm_runtime(self):
        """RomM is on the menu, so curl and certificates are there: the system's, else the package's own."""
        self.without_host_curl()
        self.put(self.app / "bin/pocket-ui", """
echo "curl $(command -v curl)" >>"$ROOT/events"
echo "certs $CURL_CA_BUNDLE|$SSL_CERT_FILE|$SSL_CERT_DIR" >>"$ROOT/events"
""", True)
        own, theirs = self.app / "bin/curl", self.root / "bin/curl"
        certs, system = (folder / "etc/ssl/certs/ca-certificates.crt" for folder in (self.app, self.root))

        def runtime(**extra):
            self.events.write_text("")
            self.call("start", **extra)
            return [line.split(" ", 1)[1] for line in self.events.read_text().splitlines() if line.startswith(("curl ", "certs "))]

        self.assertEqual(runtime(), ["", "||"], "nothing bundled, nothing promised")
        self.put(own, "exit 0\n", True)
        self.put(certs, "own")
        self.assertEqual(runtime(), [str(own), f"{certs}|{certs}|"], "a system without curl")
        for have in (None, "", "theirs"):
            if have is not None:
                self.put(system, have)
            for name, left in (("CURL_CA_BUNDLE", "/mine||"), ("SSL_CERT_FILE", "|/mine|"), ("SSL_CERT_DIR", "||/mine")):
                self.assertEqual(runtime(**{name: "/mine"}), [str(own), left], f"{name} was chosen before, the system has {have!r}")
        self.put(system, "")
        self.assertEqual(runtime(), [str(own), f"{certs}|{certs}|"], "an empty file holds no certificates")
        self.put(system, "theirs")
        self.assertEqual(runtime(), [str(own), f"{system}|{system}|"], "the package's curl is told of the system's certificates")
        self.put(theirs, "exit 0\n", True)
        self.assertEqual(runtime(), [str(theirs), "||"], "the system's curl and certificates stay as they are")
        system.unlink()
        self.assertEqual(runtime(), [str(theirs), f"{certs}|{certs}|"], "a system with curl and no certificates")

    def test_romm_certificates(self):
        """Real TLS connections: whose certificates count, by which of four servers curl accepts and which it refuses."""
        openssl, curl = shutil.which("openssl"), shutil.which("curl")
        self.assertTrue(openssl and curl, "this test needs openssl and curl")
        pki, cas, ports = self.root / "pki", {}, {}
        pki.mkdir()

        class Quiet(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(204)
                self.end_headers()

            def log_message(self, *args):
                pass

        for name in ("system", "package", "choice", "built-in"):
            ca, key, cert = (pki / f"{name}{end}" for end in (".ca", ".key", ".crt"))
            new = [openssl, "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "2"]
            sp.run([*new, "-keyout", f"{ca}.key", "-out", ca, "-subj", f"/CN=Test CA {name}"], check=True, capture_output=True)
            sp.run([*new, "-keyout", key, "-out", cert, "-subj", "/CN=127.0.0.1", "-CA", ca, "-CAkey", f"{ca}.key",
                    "-addext", "subjectAltName=IP:127.0.0.1", "-addext", "basicConstraints=CA:FALSE"], check=True, capture_output=True)
            server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Quiet)
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            context.load_cert_chain(cert, key)
            server.socket = context.wrap_socket(server.socket, server_side=True)
            threading.Thread(target=server.serve_forever, daemon=True).start()
            self.addCleanup(server.server_close)
            self.addCleanup(server.shutdown)
            cas[name], ports[name] = ca, server.server_port
        # A folder of certificates is searched by the hash of their names.
        folder = pki / "folder"
        folder.mkdir()
        name_hash = sp.run([openssl, "x509", "-hash", "-noout", "-in", cas["choice"]], check=True, capture_output=True, text=True).stdout.strip()
        (folder / f"{name_hash}.0").symlink_to(cas["choice"])

        self.without_host_curl()
        self.put(self.app / "bin/pocket-ui", """
for server in $SERVERS; do
    curl -sS -o /dev/null --max-time 5 "https://127.0.0.1:${server#*=}/" 2>/dev/null
    echo "tls ${server%%=*} $?" >>"$ROOT/events"
done
""", True)
        own, theirs = self.app / "bin/curl", self.root / "bin/curl"
        certs, system = (folder / "etc/ssl/certs/ca-certificates.crt" for folder in (self.app, self.root))

        def put_curl(path, default):
            # The host's curl, with the certificates this one takes when nobody names any.
            self.put(path, f"""
[ -n "$CURL_CA_BUNDLE$SSL_CERT_FILE$SSL_CERT_DIR" ] || set -- --cacert "{default}" "$@"
exec {curl} -q "$@"
""", True)

        def accepted(**extra):
            self.events.write_text("")
            self.call("start", SERVERS=" ".join(f"{name}={port}" for name, port in ports.items()), **extra)
            codes = dict(line.split()[1:] for line in self.events.read_text().splitlines() if line.startswith("tls "))
            self.assertEqual(set(codes), set(ports))
            # 60: refused for its certificate, and for nothing else.
            self.assertLessEqual(set(codes.values()), {"0", "60"}, codes)
            return [name for name, code in codes.items() if code == "0"]

        choices = dict(CURL_CA_BUNDLE=cas["choice"], SSL_CERT_FILE=cas["choice"], SSL_CERT_DIR=folder)
        put_curl(own, cas["built-in"])
        self.assertEqual(accepted(), ["built-in"], "a package without certificates of its own")
        self.put(certs, cas["package"].read_text())
        self.assertEqual(accepted(), ["package"], "the package's curl in a system without certificates")
        for name, value in choices.items():
            self.assertEqual(accepted(**{name: str(value)}), ["choice"], f"{name}, a system without certificates")
        self.put(system, cas["system"].read_text())
        self.assertEqual(accepted(), ["system"], "the package's curl in a system with certificates")
        for name, value in choices.items():
            self.assertEqual(accepted(**{name: str(value)}), ["choice"], f"{name}, a system with certificates")
        if os.geteuid():
            system.chmod(0)
            self.assertEqual(accepted(), ["package"], "a file nobody can read")
            system.chmod(0o644)
        put_curl(theirs, system)
        self.assertEqual(accepted(), ["system"], "the system's curl and certificates")
        system.unlink()
        self.assertEqual(accepted(), ["package"], "the system's curl in a system without certificates")

    def test_shutdown(self):
        # Even helpers that ignore TERM must be gone when the session returns.
        stubborn = """
trap '' TERM
echo $$ >"$ROOT/$1.pid"
exec /bin/sleep 15
"""
        self.put(self.bin / "wifictl", '[ "$1" = watch ] || exit 0\n' + stubborn, True)
        self.put(self.app / "bin/brick-hw",
                 'case $1 in jack-get) echo 0; exit;; *-watch) ;; *) exit;; esac\n' + stubborn, True)
        for word in ("poweroff", "reboot"):
            self.events.write_text("")
            self.put(self.app / "bin/pocket-ui", f'systemctl {word}\n', True)
            self.call("start", rc=143)
            self.assertEqual(Path(self.env["PAPERPLANE_REQUEST"]).read_text().strip(), word)
            lines = self.events.read_text().splitlines()
            off = "-q -c Codec cset name=Speaker Switch off"
            self.assertIn(off, lines)
            self.assertLess(lines.index(off), lines.index("fb stopped 0"))
            self.assertEqual((Path(self.env["BRICK_STATE"]) / "volume").read_text(), "5\n")
            for child in ("watch", "power-watch", "jack-watch"):
                pid = int((self.root / (child + ".pid")).read_text())
                self.assertFalse(Path(f"/proc/{pid}").exists(), child)

    def test_audio_periods(self):
        self.call("start", rc=17)
        stack = [{}]
        words = iter((self.root / "storage" / "home" / ".asoundrc").read_text().split())
        for key in words:
            if key == "}":
                stack.pop()
                continue
            value = next(words)
            if value == "{":
                value = {}
                stack.append(stack[-1].setdefault(key, value))
            else:
                stack[-1][key] = value
        pcms = stack[0]
        # Without a fixed period dmix picks 125 ms, longer than the player's queue.
        for name, card in (("pocket_mix", "hw:Codec"), ("pocket_loop_mix", "hw:Loopback,0"), ("pocket_hdmi_mix", "hw:HDMI")):
            self.assertEqual(pcms["pcm." + name]["type"], "dmix")
            slave = pcms["pcm." + name]["slave"]
            self.assertEqual([slave.get(k) for k in ("pcm", "rate", "channels", "format", "period_time", "period_size", "buffer_size")],
                             [f'"{card}"', "44100", "2", "S16_LE", "0", "512", "2048"])
        # Two mixers with one key would share their buffer.
        self.assertEqual([pcms[f"pcm.{m}"]["ipc_key"] for m in ("pocket_mix", "pocket_loop_mix", "pocket_hdmi_mix")],
                         ["48122", "48123", "48124"])
        for name, mixer in (("pipewire", "pocket_mix"), ("!default", "pocket_mix"), ("pocket_loop", "pocket_loop_mix"),
                            ("pocket_hdmi", "pocket_hdmi_mix")):
            self.assertEqual(pcms["pcm." + name], {"type": "plug", "slave.pcm": f'"{mixer}"'})

    def test_game_saves_before_the_session_ends(self):
        self.put(self.app / "bin/pocket-core", GAME)
        self.put(self.app / "bin/brick-hw", '''
case $1 in
    jack-get) echo 0 ;;
    power-watch)
        [ "$END" = "power key" ] || exec /bin/sleep 15
        until [ -e "$ROOT/playing" ]; do sleep 0.01; done
        /bin/sh -c "$BRICK_POWER_CMD"
        exec /bin/sleep 15 ;;
    *-watch) exec /bin/sleep 15 ;;
esac
''', True)
        self.put(self.app / "bin/pocket-ui", '''
"$POCKETUI_HOST_BIN" &
until [ -e "$ROOT/playing" ]; do sleep 0.01; done
case $END in
    crash) kill -KILL $$ ;;
    "power key") while :; do sleep 0.01; done ;;
esac
exit 17
''', True)
        state = self.root / "games/Saves/savestates/game.state"
        for end, rc in (("power key", 143), ("crash", 137), ("normal", 17)):
            with self.subTest(end=end):
                self.events.write_text("")
                (self.root / "playing").unlink(missing_ok=True)
                Path(self.env["PAPERPLANE_REQUEST"]).write_text("")
                self.call("start", rc=rc, END=end, GAME="save")
                self.wait_until(lambda: not self.games(), "game end")
                self.assertEqual(list(self.root.rglob("game.state")), [state])
                state.unlink()
                lines = self.events.read_text().splitlines()
                saved = lines.index("saved before any request")
                self.assertLess(saved, lines.index("fb stopped 0"))
                self.assertLess(saved, next(i for i, line in enumerate(lines) if line.startswith("unmount")))
                self.assertEqual(self.mounts.read_text(), "")
                self.assertEqual(Path(self.env["PAPERPLANE_REQUEST"]).read_text(),
                                 "poweroff\n" if end == "power key" else "")

    def test_game_end(self):
        self.call("game-end")
        self.assertEqual(self.events.read_text(), "sync\n")
        short = dict(POCKETUI_GAME_END_WAIT_MS="300")
        for plan, extra, rc, code in (
                ("save", {}, 0, 0),
                ("save", dict(POCKETUI_GAME_END_WAIT_MS="08x"), 0, 0),
                ("hang", short, 1, -signal.SIGKILL),
                # The marked save takes longer than the plain wait.
                ("slow", short, 0, 0),
                ("claim", dict(short, POCKETUI_GAME_END_SAVE_WAIT_MS="800"), 1, -signal.SIGKILL)):
            with self.subTest(plan=plan, extra=extra):
                self.events.write_text("")
                self.mark.unlink(missing_ok=True)
                game = self.play(plan)
                self.call("game-end", rc=rc, **extra)
                self.assertEqual(game.wait(timeout=1), code)
                self.assertEqual(self.events.read_text().splitlines(),
                                 ["sync"] if rc else ["saved before any request", "sync"])

    def test_syncthing_goes_on_after_a_game_that_saved(self):
        def state(pid):
            return Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1][0]

        services = {}
        for folder, name in (("ppsync", "syncthing"), ("ppts", "tailscaled"), ("other", "stranger")):
            # Single-process stub: keeps /proc/<pid>/comm as `name` without multicall /bin/sleep or shell vfork() races.
            self.put(name, "#!/usr/bin/python3\nimport time\ntime.sleep(60)\n")
            services[folder] = group = Group([self.root / name], env=self.env)
            self.addCleanup(group.end)
            (self.root / f"proc/{group.pid}").symlink_to(f"/proc/{group.pid}")
        held, why = self.root / "run/ppnet/held", self.root / "run/pocket-ui/sync-held"
        short = dict(POCKETUI_GAME_END_WAIT_MS="300")
        for case, plan, reason, sync, rc, goes_on in (
                ("saved", "save", "game", "ppsync", 0, True),
                ("no game left", None, "game", "ppsync", 0, True),
                ("killed", "hang", "game", "ppsync", 1, False),
                ("restore cut short", None, "restore", "ppsync", 0, False),
                ("not held by pocket-ui", None, None, "ppsync", 0, False),
                ("number given to another process", None, "game", "other", 0, False)):
            with self.subTest(case=case):
                for folder, group in (("ppsync", services[sync]), ("ppts", services["ppts"])):
                    self.put(f"run/{folder}/pid", f"{group.pid}\n")
                    os.killpg(group.pid, signal.SIGSTOP)
                    self.wait_until(lambda: state(group.pid) == "T", "a stopped service")
                self.put("run/ppnet/held", "1\n")
                self.put("run/pocket-ui/sync-held", f"{reason}\n") if reason else why.unlink(missing_ok=True)
                game = self.play(plan) if plan else None
                self.call("game-end", rc=rc, **(short if rc else {}))
                if game:
                    game.wait(timeout=1)
                if goes_on:
                    self.wait_until(lambda: state(services[sync].pid) != "T", "Syncthing goes on")
                    self.wait_until(lambda: state(services["ppts"].pid) != "T", "Tailscale goes on")
                else:
                    time.sleep(0.05)
                    self.assertEqual(state(services[sync].pid), "T")
                self.assertEqual(held.exists(), not goes_on and sync == "ppsync")

    def test_a_start_the_game_held_back_comes_before_the_power_off(self):
        self.put("lib/ppsync", '''
case $1 in
    follow) echo follow >>"$ROOT/events"; rm -f "$ROOT/run/ppnet/pending/sync"; /bin/sleep 0.3; echo up >"$ROOT/up" ;;
    rest) [ -e "$ROOT/up" ] || exit 1
          [ "$PEER" != away ] || { echo '"connected": false'; exit; }
          grep -q connected "$ROOT/events" || echo connected >>"$ROOT/events"
          echo '      "connected": true,' ;;
esac
''', True)
        own, other = '    <device id="OWN">\n', '    <device id="OTHER">\n'
        nested = '        <folder id="a">\n            <device id="OTHER">\n'
        for case, plan, reason, devices, extra, rc, events in (
                ("sent", "save", "game", own + other, {}, 0, ["follow", "connected", "sync"]),
                ("other device away", None, "game", own + other, dict(PEER="away", POCKETUI_GAME_END_SYNC_WAIT_MS="1000"), 0, ["follow", "sync"]),
                ("no other device", None, "game", own + nested, {}, 0, ["sync"]),
                ("restore cut short", None, "restore", own + other, {}, 0, ["sync"]),
                ("killed", "hang", "game", own + other, dict(POCKETUI_GAME_END_WAIT_MS="300"), 1, ["sync"]),
                ("nothing held back", None, "game", own + other, None, 0, ["sync"])):
            with self.subTest(case=case):
                self.events.write_text("")
                (self.root / "up").unlink(missing_ok=True)
                self.put("run/ppnet/held", "1\n")
                self.put("run/pocket-ui/sync-held", f"{reason}\n")
                pending = self.put("run/ppnet/pending/sync")
                if extra is None:
                    pending.unlink()
                self.put("games/PaperPlane/sync/config.xml", devices)
                game = self.play(plan) if plan else None
                began = time.monotonic()
                self.call("game-end", rc=rc, **(extra or {}))
                self.assertLess(time.monotonic() - began, 4)
                if game:
                    game.wait(timeout=1)
                seen = [e for e in self.events.read_text().splitlines() if e != "saved before any request"]
                self.assertEqual(seen, events)

    def test_marks_that_do_not_count(self):
        def start_time(pid):
            return Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1].split()[19]

        other = Group(["/bin/sleep", "60"], env=self.env)
        self.addCleanup(other.end)
        (self.root / f"proc/{other.pid}").symlink_to(f"/proc/{other.pid}")
        for kind in ("empty", "pid only", "another process", "reused pid", "link", "folder"):
            with self.subTest(kind=kind):
                game = self.play("hang")
                valid = f"{game.pid} {start_time(game.pid)}"
                if kind == "folder":
                    self.mark.mkdir()
                elif kind == "link":
                    self.mark.symlink_to(self.put("elsewhere", valid))
                else:
                    self.mark.write_text({"empty": "", "pid only": f"{game.pid}", "reused pid": f"{game.pid} 1",
                                          "another process": f"{other.pid} {start_time(other.pid)}"}[kind])
                self.call("game-end", rc=1, POCKETUI_GAME_END_WAIT_MS="200")
                self.assertEqual(game.wait(timeout=1), -signal.SIGKILL)
                if kind != "folder":
                    self.mark.unlink()

    def test_mounts_stay_under_a_surviving_game(self):
        # Blocked in the kernel, so not even KILL ends it. No real pid is this high.
        self.put("proc/4194305/comm", "pocket-core\n")
        self.put("proc/4194305/stat", "4194305 (pocket-core) D 1 4194305 1 0\n")
        self.call("start", rc=17, POCKETUI_GAME_END_WAIT_MS="100")
        events = self.events.read_text()
        self.assertIn("fb stopped 0", events)
        self.assertNotIn("unmount", events)
        self.assertEqual([row.split()[1] for row in self.mounts.read_text().splitlines()],
                         [str(self.root / d) for d in ("storage", "storage/roms", "storage/roms/savestates")])
        log = (self.root / "games/pocket-ui/logs/boot.log").read_text()
        self.assertIn("still running: 4194305", log)
        self.assertIn("keeping its folders mounted", log)

    def test_player(self):
        self.put(self.app / "bin/pocket-core", "exit 0", True)
        data = self.root / "games/pocket-ui"
        dev = data / "dev/app"
        shared = data / "app/cores"
        for mode in ("card", "dev shared", "dev own"):
            if mode == "dev shared":
                self.put(data / "dev/enable")
                shutil.copytree(self.app, dev)
            if mode == "dev own":
                (dev / "cores").mkdir()
            app = self.app if mode == "card" else dev
            source = dev / "cores" if mode == "dev own" else shared
            target = self.root / "storage/cores"
            self.events.write_text("")
            self.call("start", rc=17)
            lines = self.events.read_text().splitlines()
            self.assertTrue((self.root / "games/Roms/bios").is_dir())
            self.assertEqual(lines.count(f"bind {target}"), 1)
            self.assertIn(f"cores {source}", lines)
            player = self.root / "run/pocket-ui/player/pocket-core"
            self.assertIn(f"player {player}|{target}|0|1|1|{self.root}/run/pocket-ui", lines)
            self.assertEqual(lines[-4:], ["unmount " + str(self.root / d) for d in
                                          ["storage/cores", "storage/roms/savestates", "storage/roms", "storage"]])
            self.assertEqual(self.mounts.read_text(), "")

    def cores(self, *names):
        """One session. The search path pocket-ui got, the folder seen at /storage/cores, and the file it finds per core."""
        self.events.write_text("")
        self.call("start", rc=17)
        lines = self.log()
        searched = next(line for line in lines if line.startswith("player ")).split("|")[1].split(":")
        target = str(self.root / "storage/cores")
        self.assertEqual(lines.count(f"bind {target}"), 1)
        source = next(line for line in lines if line.startswith("cores "))[len("cores "):]
        # The test's mounts are only a list, so the folder behind this one is read in its place.
        folders = [Path(source if folder == target else folder) for folder in searched]
        files = [next((f for f in (d / f"{name}_libretro.so" for d in folders) if f.is_file()), None) for name in names]
        return searched, Path(source), files

    def test_a_fresh_card_finds_the_cores_in_the_image(self):
        self.put(self.app / "bin/pocket-core", "exit 0", True)
        built_in = [self.put(self.app / f"cores/{name}_libretro.so", "image") for name in ("gambatte", "snes9x")]
        card = self.root / "games/pocket-ui/app/cores"
        target = str(self.root / "storage/cores")
        self.assertFalse(card.exists())
        searched, source, found = self.cores("gambatte", "snes9x")
        self.assertEqual(list(card.iterdir()), [])
        self.assertEqual(found, built_in)
        self.assertEqual((searched, source), ([target, str(self.app / "cores")], card))
        # The player's own core wins over the image's, and one the image lacks is found too.
        own = [self.put(card / f"{name}_libretro.so", "own") for name in ("snes9x", "extra")]
        self.assertEqual(self.cores("gambatte", "snes9x", "extra")[2], [built_in[0], *own])

    def test_an_image_without_cores_names_only_the_card(self):
        self.put(self.app / "bin/pocket-core", "exit 0", True)
        self.assertFalse((self.app / "cores").exists())
        card = self.root / "games/pocket-ui/app/cores"
        own = self.put(card / "snes9x_libretro.so", "own")
        self.assertEqual(self.cores("snes9x", "gambatte"),
                         ([str(self.root / "storage/cores")], card, [own, None]))

    def test_a_development_build_names_its_cores_once(self):
        self.put(self.app / "bin/pocket-core", "exit 0", True)
        data = self.root / "games/pocket-ui"
        self.put(data / "dev/enable")
        shutil.copytree(self.app, data / "dev/app")
        dev = self.put(data / "dev/app/cores/snes9x_libretro.so", "dev")
        self.put(self.app / "cores/snes9x_libretro.so", "image")
        target = str(self.root / "storage/cores")
        self.assertEqual(self.cores("snes9x"), ([target], dev.parent, [dev]))

    def test_only_the_player_keeps_shaders(self):
        self.put(self.app / "bin/pocket-core",
                 'echo "core $MESA_SHADER_CACHE_DISABLE|$MESA_SHADER_CACHE_DIR|$MESA_SHADER_CACHE_MAX_SIZE|$2" >>"$ROOT/events"\nexit 5\n', True)
        for name in ("pocket-fb", "pocket-ui"):
            path = self.app / "bin" / name
            path.rename(path.with_suffix(".real"))
            self.put(path, f'echo "{name} shaders off: $MESA_SHADER_CACHE_DISABLE" >>"$ROOT/events"\nexec "$0.real" "$@"\n', True)
        self.put(self.app / "bin/pocket-ui.real", '"$POCKETUI_HOST_BIN" core "a game.z64"\n', True)
        self.call("start", rc=5)
        lines = self.events.read_text().splitlines()
        self.assertIn(f"core |{self.root}/games/pocket-ui/cache/mesa|64M|a game.z64", lines)
        self.assertEqual({line for line in lines if "shaders" in line},
                         {"pocket-fb shaders off: true", "pocket-ui shaders off: true"})
        self.assertTrue((self.root / "games/pocket-ui/cache/mesa").is_dir())

    AHUB = ["modprobe snd_soc_sunxi_ahub_dam", "modprobe snd_soc_sunxi_ahub", "modprobe snd_soc_sunxi_machine"]
    PANEL, TV = "display panel", "display tv"
    # No level is saved in these sessions: the panel has the first start's 180 of 240.

    @contextlib.contextmanager
    def session(self, plugged=False, awake=True, **extra):
        """A running session with an HDMI port. It ends with a power off."""
        self.port = self.put("drm/card1-HDMI-A-1/status", "connected\n" if plugged else "disconnected\n")
        self.players = self.put("tmp/pocket-core.effective-players.json", "{}")
        self.light = self.root / "sys/class/backlight/backlight/brightness"
        self.route = self.root / "run/pocket-ui/audio-route"
        if awake:
            self.put("run/pocket-ui/hdmi-awake")
        self.put(self.app / "bin/pocket-ui", """
# The real one lights a dark screen when it starts.
[ "$(cat "$POCKETUI_BACKLIGHT/brightness")" != 0 ] || echo 120 >"$POCKETUI_BACKLIGHT/brightness"
[ ! -e "$ROOT/tmp/pocket-core.effective-players.json" ] || echo "old seats" >>"$ROOT/events"
echo "ui panel=$(cat "$ROOT/sys/class/backlight/backlight/brightness") sound=$(cat "$BRICK_RUN/audio-route" 2>/dev/null)" >>"$ROOT/events"
echo "backlight $POCKETUI_BACKLIGHT $(readlink "$POCKETUI_HW_ROOT/sys/class/backlight")" >>"$ROOT/events"
[ -z "$GAME" ] || "$POCKETUI_HOST_BIN" &
while :; do /bin/sleep 0.01; done
""", True)
        with (self.root / "session.log").open("w") as log, \
                Group([self.start], env=dict(self.env, **extra), stdout=log, stderr=log) as start:
            yield
            self.call("systemctl", "poweroff")
            self.assertEqual(start.wait(timeout=6), 143)

    def log(self):
        return self.events.read_text().splitlines()

    def displays(self):
        return ["display " + line.split("--output ")[1].split()[0] for line in self.log() if line.startswith("display")]

    def uis(self, count):
        """The state each pocket-ui found, once that many have started."""
        def found():
            return [line for line in self.log() if line.startswith("ui ")]
        self.wait_until(lambda: len(found()) >= count, f"{count} starts of pocket-ui: {self.log()}")
        time.sleep(0.15)
        self.assertEqual(len(found()), count, self.log())
        return found()

    def test_hdmi_plug_and_pull(self):
        self.put(self.app / "bin/pocket-core", GAME)

        def playing():
            # Only then can game-end find the game of this session.
            self.wait_until((self.root / "playing").exists, "game start")
            (self.root / "playing").unlink()

        with self.session(GAME="save"):
            self.assertEqual(self.uis(1), ["ui panel=180 sound="])
            playing()
            self.players.write_text("{}")
            self.port.write_text("connected\n")
            self.assertEqual(self.uis(2)[1], "ui panel=0 sound=HDMI")
            lines = self.log()
            order = ["saved before any request", "sync", "fb stopped 180",
                     next(line for line in lines if "--output tv" in line), *self.AHUB, "ui panel=0 sound=HDMI"]
            self.assertEqual([line for line in lines if line in order], order)
            self.assertNotIn("old seats", lines)
            stand_in = self.root / "run/pocket-ui/tv-light"
            self.assertIn(f"backlight {stand_in}/backlight {stand_in}", lines)
            # The stand-in takes what pocket-ui sets, the panel stays dark.
            self.assertEqual((stand_in / "backlight/brightness").read_text(), "180\n")
            self.assertEqual((stand_in / "backlight/max_brightness").read_text(), "240\n")
            playing()
            self.players.write_text("{}")
            self.port.write_text("disconnected\n")
            self.assertEqual(self.uis(3)[2], "ui panel=180 sound=")
            self.assertEqual(self.log().count(f"backlight {self.light.parent} /sys/class/backlight"), 2)
            self.assertNotIn("old seats", self.log())
            self.assertEqual(self.displays(), [self.PANEL, self.TV, self.PANEL])
            playing()
        self.assertEqual(self.log().count("saved before any request"), 2)
        self.assertIn("saved before poweroff", self.log())
        self.assertEqual(self.mounts.read_text(), "")

    def test_hdmi_brightness_changed_on_the_tv(self):
        with self.session(plugged=True):
            self.assertEqual(self.uis(1), ["ui panel=0 sound=HDMI"])
            self.assertEqual(self.displays(), [self.TV])
            self.call("brightness", "set", "50")
            self.port.write_text("disconnected\n")
            self.assertEqual(self.uis(2)[1], "ui panel=120 sound=")
            self.port.write_text("connected\n")
            self.uis(3)
        self.assertFalse(self.route.exists())

    def test_hdmi_plug_without_a_picture(self):
        bad = self.put("bad-tv")
        with self.session():
            self.uis(1)
            self.port.write_text("connected\n")
            self.assertEqual(self.uis(2)[1], "ui panel=180 sound=")
            self.assertEqual(self.displays(), [self.PANEL, self.TV, self.PANEL])
            # The same plug is not tried again, whatever the TV could do now.
            bad.unlink()
            time.sleep(self.watched)
            self.assertEqual(self.displays(), [self.PANEL, self.TV, self.PANEL])
            self.assertFalse(set(self.AHUB) & set(self.log()))
            self.port.write_text("disconnected\n")
            self.wait_until(lambda: not (self.root / "run/pocket-ui/hdmi-failed-plug").exists(), "pull noticed")
            self.uis(2)
            self.port.write_text("connected\n")
            self.assertEqual(self.uis(3)[2], "ui panel=0 sound=HDMI")

    def test_hdmi_from_the_start_without_a_picture(self):
        self.put("bad-tv")
        with self.session(plugged=True):
            self.assertEqual(self.uis(1), ["ui panel=180 sound="])
            time.sleep(self.watched)
            self.assertEqual(self.displays(), [self.TV, self.PANEL])

    def test_hdmi_without_its_sound_card(self):
        self.put("run/pocket-ui/audio-route", "HDMI\n")
        with self.session(plugged=True, FAIL="no card"):
            self.assertEqual(self.uis(1), ["ui panel=0 sound="])
            self.assertEqual([line for line in self.log() if "sunxi" in line], self.AHUB)
            self.assertFalse(self.route.exists())
        self.assertIn("the sound stays on the handheld", (self.root / "games/pocket-ui/logs/boot.log").read_text())

    def test_hdmi_wakes_after_the_first_picture(self):
        # A watcher that did not wait would be done long before.
        self.put("bin/sleep", '[ "$1" != 1 ] || exec /bin/sleep 0.1\nexec /bin/sleep 0.01\n', True)
        with self.session(awake=False):
            self.uis(1)
            time.sleep(self.watched)
            self.assertEqual(self.port.read_text(), "disconnected\n")
            self.put("run/paperplane/menu_first_draw")
            self.wait_until(lambda: self.port.read_text() == "detect\n", "wake")
            self.port.write_text("connected\n")
            self.assertEqual(self.uis(2)[1], "ui panel=0 sound=HDMI")
            self.port.write_text("disconnected\n")
            self.uis(3)
            time.sleep(self.watched)
            # Once is enough.
            self.assertEqual(self.port.read_text(), "disconnected\n")

    def test_hdmi_plug_while_sleeping(self):
        with self.session():
            self.uis(1)
            self.put("proc/4194306/comm", "paperplane-susp\n")
            self.port.write_text("connected\n")
            time.sleep(self.watched)
            self.uis(1)
            shutil.rmtree(self.root / "proc/4194306")
            self.assertEqual(self.uis(2)[1], "ui panel=0 sound=HDMI")

    def test_restart(self):
        self.put(self.app / "bin/pocket-core", "exit 0", True)
        self.call("start", rc=17)
        paths = [line[5:] for line in self.events.read_text().splitlines() if line.startswith("bind ")]
        self.assertEqual(len(paths), 4)
        self.mounts.write_text("".join(f"/dev/card {p} vfat rw 0 0\n" for p in paths))
        self.events.write_text("")
        dev = self.put("games/pocket-ui/dev/enable").parent
        shutil.copytree(self.app, dev / "app")
        self.call("start", rc=17, FAIL="gpu")
        log = self.events.read_text()
        self.assertNotIn("bind ", log)
        self.assertIn("ui " + str(dev / "app/bin/pocket-ui"), log)
        displays = [line for line in log.splitlines() if line.startswith("display")]
        self.assertEqual(len(displays), 2)
        self.assertNotIn("--gl", displays[1])

    def test_alarm_after_socket_creation(self):
        self.call("start", rc=17, FAIL="late")
        events = self.events.read_text().splitlines()
        self.assertEqual(sum(row.startswith("ui ") for row in events), 2)
        self.assertEqual(sum("--gl " in row for row in events), 1)

    def test_required_mounts(self):
        self.put(self.app / "bin/pocket-core", "exit 0", True)
        for fail in ("games", "roms", "savestates", "cores"):
            self.call("start", rc=78, FAIL=fail)
            self.assertNotIn("ui ", self.events.read_text())
            self.assertIn("mount", (self.root / "run/paperplane/frontend_reason").read_text())
            self.assertEqual(self.mounts.read_text(), "")

    def test_wifi(self):
        radio = Path(self.env["POCKETUI_HW_ROOT"]) / "sys/class/rfkill/rfkill0"
        self.call("wifictl", "enable")
        self.assertEqual((radio / "soft").read_text(), "0\n")
        self.assertEqual(self.call("nmcli", "radio", "wifi"), "enabled")
        self.put("scan_results", '00:01\t2412\t-60\t[WPA2]\tM\\xc3\\xbcnchen:\\"A\\"\n')
        self.put("list", f"ssid={HEX}\n")
        escaped = SSID.replace(":", "\\:")
        rows = self.call("nmcli", "-t", "-f", "SSID,SIGNAL,SECURITY,IN-USE", "dev", "wifi", "list", "--rescan", "yes")
        self.assertEqual(rows, f"{escaped}:80:WPA:")
        connect = ("nmcli", "-w", "60", "device", "wifi", "connect", SSID, "password", SECRET)
        self.call(*connect, "hidden", "yes", rc=2)
        self.assertEqual(self.events.read_text(), "")
        self.call(*connect, rc=4, FAIL="key")
        self.call(*connect, rc=4, FAIL="key")
        self.call(*connect)
        self.put("run/ppwifi/summary", f"connected=1\nssid_hex={HEX}\n")
        self.assertEqual(self.call("nmcli", "-t", "-f", "ACTIVE,SSID", "device", "wifi", "list"), f"yes:{escaped}")
        saved = self.call("nmcli", "-t", "-f", "NAME,UUID,TYPE,ACTIVE,STATE", "connection", "show")
        self.assertEqual(saved, f"{escaped}:{HEX}:802-11-wireless:yes:activated")
        self.call("nmcli", "connection", "delete", "uuid", HEX)
        self.assertEqual(self.events.read_text().splitlines(), [f"connect_hex {HEX}"]*3+[f"forget_hex {HEX}"])
        self.call("wifictl", "disable")
        self.assertEqual((radio / "type").read_text(), "wlan\n")
        self.assertEqual((radio / "soft").read_text(), "1\n")

    def test_no_wifi_image(self):
        """An image without Wi-Fi starts all the same, asks nothing of the missing service and shows no radio. One with it
        asks only when Wi-Fi has been started before."""
        radio = Path(self.env["POCKETUI_HW_ROOT"]) / "sys/class/rfkill"
        shutil.rmtree(radio)
        self.put("frontend/app/bin/pocket-ui", """
echo "radio $(cat "$POCKETUI_HW_ROOT/sys/class/rfkill/rfkill0/type" 2>/dev/null)" >>"$ROOT/events"
exit 17
""", True)
        self.put("lib/ppwifi", 'echo "asked ppwifi" >>"$ROOT/events"\nexit 1\n', True)
        conf = self.root / "etc/ppwifi/device.conf"
        for wifi, state in ((False, None), (True, None), (True, "off\n"), (True, "on\n")):
            with self.subTest(wifi=wifi, state=state):
                self.events.write_text("")
                if wifi:
                    self.put("etc/ppwifi/device.conf")
                else:
                    conf.unlink()
                if state:
                    self.put("run/ppwifi/state", state)
                self.call("start", rc=17)
                lines = self.events.read_text().splitlines()
                self.assertEqual("asked ppwifi" in lines, state is not None)
                self.assertIn("radio wlan" if wifi else "radio ", lines)

    def test_boot_radio_after_first_frame(self):
        self.call("wifictl", "status")
        soft = Path(self.env["POCKETUI_HW_ROOT"]) / "sys/class/rfkill/rfkill0/soft"
        self.assertEqual(soft.read_text(), "1\n")
        with Group([self.bin / "wifictl", "watch"], env=self.env):
            self.put("radio", "on\n")
            self.put("run/ppwifi/state", "on\n")
            # Its seconds are real in the BusyBox shell.
            self.wait_until(lambda: soft.read_text() == "0\n", "the radio is on")

    def test_the_menu_learns_of_a_radio_that_comes_on_after_it(self):
        soft = Path(self.env["POCKETUI_HW_ROOT"]) / "sys/class/rfkill/rfkill0/soft"
        with self.session():
            self.uis(1)
            self.assertEqual(soft.read_text(), "1\n")
            self.put("radio", "on\n")
            self.put("run/ppwifi/state", "on\n")
            self.put("run/paperplane/menu_first_draw")
            self.wait_until(lambda: soft.read_text() == "0\n", "the radio is on")

    def test_the_radio_before_its_first_start_and_at_any_later_moment(self):
        """The quick answer is the one the service would give, and no change gets lost between it and the watcher."""
        radio = Path(self.env["POCKETUI_HW_ROOT"]) / "sys/class/rfkill/rfkill0"

        def shown():
            return [(radio / name).read_text() for name in ("type", "hard", "soft")]

        def status():
            shutil.rmtree(radio)
            radio.mkdir()
            self.call("wifictl", "status")
            self.assertEqual(sorted(p.name for p in radio.iterdir()), ["hard", "soft", "type"])
            return shown()

        state = self.root / "run/ppwifi/state"
        self.put("radio", "off\n")
        self.assertEqual(status(), ["wlan\n", "0\n", "1\n"])
        quick = status()
        state.write_text("off\n")
        self.assertEqual(status(), quick, "what the service says")
        for now, soft in (("on\n", "0\n"), ("stuck\n", "1\n"), ("starting\n", "0\n"), ("stopping\n", "1\n")):
            self.put("radio", now)
            state.write_text(now)
            self.assertEqual(status()[2], soft, now)
        # Wi-Fi comes on right after the quick answer, before the watcher's first look.
        state.unlink()
        self.assertEqual(status()[2], "1\n")
        self.put("radio", "on\n")
        state.write_text("on\n")
        with Group([self.bin / "wifictl", "watch"], env=self.env):
            self.wait_until(lambda: (radio / "soft").read_text() == "0\n", "the radio is on")

    def test_the_systems_own_ssh_never_starts_and_ours_is_the_shared_one(self):
        """The system's server takes the system's password, so its saved switch goes off before it is read, after the
        first picture. Remote access is the other cards' brick-ssh, as it is."""
        own = self.put("games/PaperPlane/ssh/enabled", "1\n")
        self.call("start", rc=17)
        self.assertEqual(own.read_text(), "0\n")
        written = own.stat().st_mtime_ns
        self.call("start", rc=17)
        self.assertEqual(own.stat().st_mtime_ns, written, "off already: the card is left alone")
        own.unlink()
        self.call("start", rc=17)
        self.assertFalse(own.exists())
        root = Path(__file__).resolve().parents[1]
        self.assertEqual((PACKAGE / "overlay/frontend/pocket-ui/app/hwroot/usr/bin/brick-ssh").read_bytes(),
                         (root / "deploy/baseos/hwroot/usr/bin/brick-ssh").read_bytes())
        self.put(self.bin / "brick-ssh", 'echo "brick-ssh $* $BRICK_APP $BRICK_DATA" >>"$ROOT/events"\n[ "$1" != status ]\n', True)
        self.events.write_text("")
        ours = dict(BRICK_HW=str(self.app / "bin/brick-hw"), PAPERPLANE_GAMES=str(self.root / "games"))
        self.call("systemctl", "start", "sshd", **ours)
        self.call("systemctl", "is-active", "--quiet", "sshd", rc=1, **ours)
        self.call("systemctl", "stop", "sshd", **ours)
        self.call("systemctl", "start", "smbd", rc=1, **ours)
        where = f"{self.app} {self.root}/games/pocket-ui"
        self.assertEqual(self.events.read_text().splitlines(), [f"brick-ssh {verb} {where}" for verb in ("start", "status", "stop")])

    def test_the_number_of_a_helper_that_ended_may_belong_to_another_process(self):
        """At the end of the session nothing is sent to it. The kernel gives no test a number of its choice, so here
        the shell takes the stranger for the owner of the old one: "given" holds both."""
        self.put(self.app / "bin/brick-hw", """
case $1 in
    jack-get) echo 0 ;;
    jack-watch)
        echo $$ >"$ROOT/jack-watch.pid"
        until [ -e "$ROOT/end" ]; do /bin/sleep 0.01; done ;;
    *-watch) exec /bin/sleep 15 ;;
esac
""", True)
        with (self.root / "lib/common.sh").open("a") as common:
            common.write("""
owner() { ({ read -r old new <"$ROOT/given"; } 2>/dev/null; [ "$1" != "$old" ] || set -- "$new"; echo "$1"); }
kill() {
    case $1 in -*) command kill "$1" "$(owner "$2")" ;; *) command kill "$(owner "$1")" ;; esac
}
""")
        self.start.write_text(self.start.read_text().replace('"/proc/$1/stat"', '"/proc/$(owner "$1")/stat"'))
        self.put("run/paperplane/menu_first_draw")
        for name in ("jack-watch",):
            with self.subTest(helper=name), Group(["/bin/sleep", "60"], env=self.env) as stranger:
                number = self.root / f"{name}.pid"
                number.unlink(missing_ok=True)
                (self.root / "given").unlink(missing_ok=True)
                (self.root / "end").unlink(missing_ok=True)
                self.events.write_text("")
                with self.session():
                    self.uis(1)
                    self.wait_until(lambda: number.exists() and number.read_text().strip(), "the helper")
                    old = number.read_text().strip()
                    self.put("end")
                    self.wait_until(lambda: not Path(f"/proc/{old}").exists(), "its end")
                    self.put("given", f"{old} {stranger.pid}\n")
                self.assertIsNone(stranger.poll(), "a process of somebody else was ended")

    def test_a_development_app_on_the_card_runs_in_place_of_the_images(self):
        dev = self.put("games/pocket-ui/dev/enable").parent
        shutil.copytree(self.app, dev / "app")
        self.call("start", rc=17)
        self.assertIn(f"ui {dev}/app/bin/pocket-ui", self.log())

    def test_pads(self):
        self.put("run/ppbt/devices", "id=d0 kind=other paired=1 connected=1 input=0 name_hex=42756473\n"
                 "id=d10 kind=pad paired=1 connected=1 input=1 name_hex=506164\n")
        self.call("systemctl", "start", "bluetooth")
        self.assertEqual(self.call("systemctl", "is-active", "bluetooth"), "active")
        def address(number):
            return f"02:50:50:00:00:{number:02X}"

        addr = address(10)
        ctl = "brick-bluetoothctl"
        for query in ([], ["Connected"], ["Paired"], ["Trusted"]):
            self.assertEqual(self.call(ctl, "devices", *query), "Device " + addr + " Pad")
        self.assertIn("Connected: yes", self.call(ctl, "info", addr))
        self.call(ctl, "pair", address(0), rc=1)
        for op in ("pair", "trust", "connect", "disconnect", "remove"):
            self.call(ctl, op, addr)
        self.assertEqual(self.events.read_text().splitlines(),
                         [f"ppbt {op} d10" for op in ("pair", "connect", "disconnect", "forget")])
        self.call("systemctl", "stop", "bluetooth")
        self.assertEqual(self.call("systemctl", "is-active", "bluetooth", rc=3), "inactive")

    def test_headphones_pair(self):
        # Connected to Bluetooth, but the sound stream of d2 is not there.
        self.put("run/ppbt/devices", "id=d1 kind=audio paired=1 connected=1 input=0 audio=1 name_hex=42756473\n"
                 "id=d2 kind=audio paired=1 connected=1 input=0 audio=0 name_hex=\n"
                 "id=d3 kind=audio paired=0 connected=0 input=0 audio=0 name_hex=426f78\n"
                 "id=d4 kind=pad paired=1 connected=1 input=1 audio=0 name_hex=506164\n"
                 "id=d5 kind=other paired=0 connected=0 input=0 audio=0 name_hex=50686f6e65\n")
        ctl = "brick-bluetoothctl"
        def address(number):
            return f"02:50:50:00:00:{number:02X}"

        rows = {1: "Buds", 2: "Headphones", 3: "Box", 4: "Pad"}
        for query, ids in (([], (1, 2, 3, 4)), (["Paired"], (1, 2, 4)), (["Connected"], (1, 4))):
            self.assertEqual(self.call(ctl, "devices", *query).splitlines(),
                             [f"Device {address(i)} {rows[i]}" for i in ids])
        info = self.call(ctl, "info", address(1)).splitlines()
        self.assertEqual(info[1:], ["Name: Buds", "Icon: audio-headphones", "Paired: yes", "Trusted: yes", "Connected: yes"])
        self.assertIn("Connected: no", self.call(ctl, "info", address(2)))
        self.assertIn("Icon: input-gaming", self.call(ctl, "info", address(4)))
        self.call(ctl, "pair", address(3))
        self.call(ctl, "pair", address(5), rc=1)
        self.assertEqual(self.events.read_text().splitlines(), ["ppbt pair d3"])

    def headphones(self, on=True):
        """The system's state with playing headphones, or after they disconnected: only the count changes."""
        self.put("proc/asound/card2/id", "Loopback\n")
        self.put("run/ppbt/summary", f"gen=1\nbt=on\nop_reason=\naudio={int(on)}\naudio_card=2\n")

    def level(self):
        path = self.root / "run/ppbt-audio/volume"
        return path.read_text() if path.exists() else None

    def shown(self):
        return self.call("pactl", "get-sink-volume", "@DEFAULT_SINK@").split("/")[1].strip()

    def speaker_level(self):
        return int(re.findall(r"name=Line Out Playback Volume (\d+)$", self.events.read_text(), re.M)[-1])

    def test_headphone_volume(self):
        (self.root / "run/ppbt-audio").mkdir()
        self.call("volume", "50")
        self.assertIsNone(self.level())
        self.headphones()
        self.call("volume", "jack")
        # A first connection is quiet, whatever the speaker was set to.
        self.assertEqual((self.level(), self.shown()), ("4\n", "20%"))
        for pct, level in ((0, 0), (1, 1), (5, 1), (6, 2), (57, 12), (100, 20)):
            self.call("volume", str(pct))
            self.assertEqual((self.level(), self.shown()), (f"{level}\n", f"{pct}%"))
            self.assertEqual(self.speaker_level(), 16)
        self.call("volume", "mute")
        self.assertEqual((self.level(), self.speaker_level()), ("0\n", 0))
        self.call("volume", "unmute")
        self.assertEqual((self.level(), self.speaker_level()), ("20\n", 16))
        self.headphones(False)
        self.call("volume", "jack")
        self.assertEqual((self.shown(), self.speaker_level()), ("50%", 16))
        self.call("volume", "30")
        self.assertEqual(self.level(), "20\n")
        self.headphones()
        self.call("volume", "jack")
        self.assertEqual((self.level(), self.shown()), ("20\n", "100%"))
        self.assertEqual(self.speaker_level(), 10)

    def test_speaker_volume_after_a_cut_session(self):
        # Power went away while headphones played. The next start has none.
        (self.root / "run/ppbt-audio").mkdir()
        self.call("volume", "10")
        self.headphones()
        self.call("volume", "95")
        shutil.rmtree(self.root / "run/ppbt")
        self.call("volume", "restore")
        self.assertEqual((self.shown(), self.speaker_level()), ("10%", 5))
        self.headphones()
        self.call("volume", "restore")
        self.assertEqual(self.shown(), "95%")

    def test_headphone_buttons(self):
        (self.root / "run/ppbt-audio").mkdir()
        self.headphones()
        self.call("volume", "57")
        for _ in range(3):
            self.call("volume", "jack")
        self.assertEqual((self.level(), self.shown()), ("12\n", "57%"))
        self.put("run/ppbt-audio/volume", "14\n")
        self.call("volume", "jack")
        self.assertEqual((self.level(), self.shown()), ("14\n", "70%"))
        self.call("volume", "mute")
        self.put("run/ppbt-audio/volume", "1\n")
        self.call("volume", "jack")
        self.assertEqual((self.shown(), self.call("pactl", "get-sink-mute")), ("5%", "Mute: no"))
        self.put("run/ppbt-audio/volume", "99\n")
        self.call("volume", "jack")
        self.assertEqual((self.level(), self.shown()), ("1\n", "5%"))

    def test_states_without_headphones(self):
        (self.root / "run/ppbt-audio").mkdir()
        self.headphones()
        good = (self.root / "run/ppbt/summary").read_text()
        self.put("proc/asound/card3/id", "Codec\n")
        self.put("proc/asound/card4/id", "Loopback2\n")
        # Even a folder of that name must not make up for a bad number.
        cards = ("", "3x", "-1", "+2", "1 2", "2 ", "002")
        for card in cards:
            self.put(f"proc/asound/card{card}/id", "Loopback\n")
        bad = [None, "", "\n", good.replace("audio=1", "audio=0"), good.replace("audio=1", "audio=00"),
               good.replace("audio=1", "audio=-1"), good.replace("audio=1", "audio="), good.replace("audio=1", "audio= 1"),
               good.replace("audio=1", "audio=1x"), good.replace("audio=1\n", ""), good.replace("card=2\n", "card=2\r\n"),
               good + "audio=1\n", good + "bt=on\n", good + "x" * 4096 + "\n",
               *(good.replace("card=2", "card=" + c) for c in (*cards, "3", "4", "7", "/../card2"))]
        for text in bad:
            with self.subTest(text=text and text[-60:]):
                summary = self.root / "run/ppbt/summary"
                summary.unlink(missing_ok=True)
                if text is not None:
                    summary.write_bytes(text.encode())
                self.call("volume", "80")
                self.assertIsNone(self.level())
        (self.root / "run/ppbt/summary").unlink()
        (self.root / "run/ppbt/summary").symlink_to(self.put("elsewhere", good))
        self.call("volume", "80")
        self.assertIsNone(self.level())
        (self.root / "run/ppbt/summary").unlink()
        self.put("run/ppbt/summary", good.replace("audio=1", "audio=12"))
        self.call("volume", "80")
        self.assertEqual(self.level(), "16\n")

    def test_volume_calls_take_turns(self):
        (self.root / "run/ppbt-audio").mkdir()
        self.headphones()
        lock = self.root / "run/pocket-ui/volume.lock"
        # Somebody else is at work: nothing may change until they are done.
        self.put("run/pocket-ui/volume.lock/pid", f"{os.getpid()}\n")
        with Group([self.bin / "volume", "40"], env=self.env) as call:
            time.sleep(0.2)
            self.assertIsNone(call.poll())
            self.assertEqual((self.level(), self.events.read_text()), (None, ""))
            shutil.rmtree(lock)
            self.assertEqual(call.wait(timeout=6), 0)
        self.assertEqual(self.level(), "8\n")
        # A caller was killed while it held the lock, and several wait for it.
        with Group(["/bin/true"]) as gone:
            gone.wait()
        self.put("bin/amixer", 'echo "$PPID" >>"$ROOT/events"\n', True)
        for _ in range(3):
            self.events.write_text("")
            self.put("run/pocket-ui/volume.lock/pid", f"{gone.pid}\n")
            calls = []
            for arg in ("40", "jack", "60", "jack"):
                calls.append(Group([self.bin / "volume", arg], env=self.env))
                self.addCleanup(calls[-1].end)
            self.assertEqual([c.wait(timeout=6) for c in calls], [0] * 4)
            self.assertIn((self.level(), self.shown()), (("8\n", "40%"), ("12\n", "60%")))
            # Each call sets its five controls without another one in between.
            pids = self.events.read_text().split()
            self.assertEqual(len(pids), 20)
            self.assertEqual([len(set(pids[i:i + 5])) for i in range(0, 20, 5)], [1] * 4)
            self.assertEqual(list(lock.parent.glob("volume.lock*")), [])

    def test_volume_without_the_relay(self):
        self.headphones()
        self.call("volume", "restore")
        self.assertEqual(len(self.events.read_text().splitlines()), 5)

    # The level goes down before the amplifier, and Line Out stays on for the chip's clock.
    SILENT = ["Line Out Playback Volume 0", "Speaker Switch off", "DAC Playback Volume 63", "DAC Playback Switch on",
              "Line Out Playback Switch on"]

    def chip(self, **state):
        """A mixer that keeps its state: what each control is after every single write, from `state` on. A control in
        $BROKEN refuses its writes."""
        self.put("bin/amixer", '''
line=${5#name=}=$6
case ",$BROKEN," in *",${5#name=},"*) echo "refused $line" >>"$ROOT/events"; exit 1 ;; esac
echo "$line" >>"$ROOT/events"
''', True)
        names = {"line_out": "Line Out Playback Switch", "speaker": "Speaker Switch", "level": "Line Out Playback Volume"}
        now = {names[key]: value for key, value in state.items()}

        def after(*args, **extra):
            self.events.write_text("")
            self.call("volume", *args, **extra)
            steps = []
            for line in self.events.read_text().splitlines():
                if not line.startswith("refused "):
                    name, value = line.split("=")
                    now[name] = value
                steps.append(tuple(now[names[key]] for key in ("line_out", "speaker", "level")))
            return steps
        return after

    def test_silence_turns_the_amplifier_off_and_keeps_the_clock(self):
        """0 %, mute and a restore at 0 %, with and without a jack: the amplifier ends off, and it never runs into a level
        that is on its way down or up."""
        for jack in ("0", "1"):
            with self.subTest(jack=jack):
                self.put("run/pocket-ui/headphones", jack)
                volume = self.chip(line_out="on", speaker="on", level="31")
                loud = "off" if jack == "1" else "on"
                for silent, back in ((("0",), ("50",)), (("mute",), ("unmute",)), (("0",), ("60",))):
                    steps = volume(*silent)
                    self.assertEqual(steps[-1], ("on", "off", "0"), silent)
                    self.assertTrue(all(line_out == "on" for line_out, _, _ in steps), steps)
                    self.assertTrue(all(level == "0" for _, speaker, level in steps if speaker == "off"), steps)
                    steps = volume(*back)
                    self.assertEqual(steps[-1][:2], ("on", loud), back)
                    self.assertGreater(int(steps[-1][2]), 0)
                    self.assertEqual([level for _, speaker, level in steps if speaker == "off" and jack == "0" and level != "0"], [])
                volume("0")
                # What the codec comes up with after a cold start.
                volume = self.chip(line_out="off", speaker="on", level="31")
                self.assertEqual(volume("restore")[-1], ("on", "off", "0"))

    def test_the_mark_of_a_silent_codec_is_never_out_of_date(self):
        """It is there with the amplifier off for silence and gone before the amplifier starts, whatever was left behind."""
        mark = self.root / "run/pocket-ui/codec-silent"
        self.chip()
        self.put("bin/amixer", '[ -e "$XDG_RUNTIME_DIR/codec-silent" ] && now=silent || now=\necho "$5=$6 $now" >>"$ROOT/events"\n', True)
        for jack in ("0", "1"):
            self.put("run/pocket-ui/headphones", jack)
            for args, silent in ((("50",), False), (("0",), True), (("restore",), True), (("jack",), True), (("1",), False),
                                 (("mute",), True), (("restore",), False), (("mute",), True), (("unmute",), False)):
                with self.subTest(jack=jack, args=args):
                    # As after a crash: the opposite of what is right.
                    mark.unlink(missing_ok=True) if silent else mark.touch()
                    self.events.write_text("")
                    self.call("volume", *args)
                    self.assertEqual(mark.exists(), silent)
                    lines = [line for line in self.events.read_text().splitlines() if "Speaker Switch" in line or "Playback Volume" in line]
                    self.assertTrue(lines and all(line.endswith(" silent") == silent for line in lines), lines)

    def test_silence_comes_before_the_clock(self):
        """A control that doesn't answer must not leave the speaker on: then Line Out goes off, and the call goes on."""
        for broken in ("Speaker Switch", "Line Out Playback Volume"):
            with self.subTest(broken=broken):
                volume = self.chip(line_out="on", speaker="on", level="31")
                self.assertEqual(volume("0", BROKEN=broken)[-1][0], "off")
                # The sound comes back as soon as the chip answers again.
                self.assertEqual(volume("50")[-1], ("on", "on", "16"))
        volume = self.chip(line_out="on", speaker="on", level="31")
        # The DAC and the clock make no noise: their failure is reported, and the rest is still set.
        for broken in ("DAC Playback Volume", "DAC Playback Switch"):
            volume = self.chip(line_out="off", speaker="on", level="31")
            self.assertEqual(volume("0", BROKEN=broken, rc=1)[-1], ("on", "off", "0"), broken)
        volume = self.chip(line_out="off", speaker="on", level="31")
        self.assertEqual(volume("0", BROKEN="Line Out Playback Switch", rc=1)[-1], ("off", "off", "0"))
        # Neither the speaker nor Line Out answers: the DAC is what is left.
        volume("0", BROKEN="Speaker Switch,Line Out Playback Switch", rc=1)
        self.assertIn("DAC Playback Switch=off", self.events.read_text().splitlines())

    def test_silence_on_a_card_that_takes_no_writes(self):
        """0 % is silent on a full and on a read-only card, and stays it until somebody turns the sound up."""
        state = Path(self.env["BRICK_STATE"])
        saved = state / "volume"
        # The script keeps this process number, so its new file is /dev/full: every write says "No space left".
        # Its messages go to a log on the same card.
        self.put(self.bin / "full-card", 'ln -s /dev/full "$BRICK_STATE/volume.$$"\nexec volume "$@" 2>/dev/full\n', True)
        # Permissions don't stop root.
        for card in ("full", "read-only") if os.geteuid() else ("full",):
            with self.subTest(card=card):
                saved.write_text("50\n")
                self.chip()

                def volume(*args):
                    self.events.write_text("")
                    if card == "read-only":
                        state.chmod(0o555)
                    try:
                        self.call("full-card" if card == "full" and args[0].isdigit() else "volume", *args)
                    finally:
                        state.chmod(0o755)
                    self.assertEqual(saved.read_text(), "50\n")
                    self.assertEqual([path.name for path in state.iterdir()], ["volume"], "nothing half written stays")
                    now = dict(line.split("=") for line in self.events.read_text().splitlines())
                    return now.get("Line Out Playback Switch"), now.get("Speaker Switch"), now.get("Line Out Playback Volume")

                self.assertEqual(volume("0"), ("on", "off", "0"))
                self.assertEqual(self.call("pactl", "get-sink-mute"), "Mute: yes")
                for later in ("jack", "restore"):
                    self.assertEqual(volume(later), ("on", "off", "0"), f"{later} reads the old level")
                self.assertEqual(volume("20"), ("on", "on", "8"), "the sound comes back")
                self.assertEqual(self.call("pactl", "get-sink-mute"), "Mute: no")
                self.assertEqual(volume("90"), ("on", "on", "16"), "never louder than the level the card has")
        # With room on the card again, the level is saved and the mark is gone.
        self.call("full-card", "0")
        self.call("volume", "30")
        self.assertEqual((self.shown(), self.call("pactl", "get-sink-mute")), ("30%", "Mute: no"))

    def test_silence_lasts_through_a_sleep(self):
        """What src/sleep.rs asks and sets around a deep sleep, as real calls: no single write to the chip turns a silent
        speaker on. 0 % the card can't take, 0 % it has, and mute; the card may get room again during the sleep."""
        state = Path(self.env["BRICK_STATE"])
        saved, mark = state / "volume", self.root / "run/pocket-ui/muted"
        self.put("bin/volume-full", 'ln -s /dev/full "$BRICK_STATE/volume.$$"\nexec "$REAL_VOLUME" "$@" 2>/dev/full\n', True)
        # Every call goes through here, also those from pactl and paperplane-suspend: a full card takes no new level.
        real = (self.bin / "volume").rename(self.bin / "volume-real")
        self.put(self.bin / "volume", 'case $1:$CARD in [0-9]*:full) exec volume-full "$@";; esac\nexec "$REAL_VOLUME" "$@"\n', True)
        # Permissions don't stop root.
        cards = ["full", "room", "room again", "full again"] + (["read-only"] if os.geteuid() else [])
        for card, silent in [(card, silent) for card in cards for silent in ("0", "mute")]:
            with self.subTest(card=card, silent=silent):
                mark.unlink(missing_ok=True)
                saved.write_text("50\n")
                self.chip()
                now = {}

                def step(*args, asleep=False):
                    kind = {"room again": "room" if asleep else "full", "full again": "full" if asleep else "room"}.get(card, card)
                    self.events.write_text("")
                    if kind == "read-only":
                        state.chmod(0o555)
                    try:
                        out = self.call(*args, CARD=kind, REAL_VOLUME=str(real))
                    finally:
                        state.chmod(0o755)
                    for line in self.events.read_text().splitlines():
                        name, _, value = line.partition("=")
                        now[name] = value
                        # The first call is what makes it silent.
                        if args != ("volume", silent):
                            self.assertEqual((now["Speaker Switch"], now["Line Out Playback Volume"]), ("off", "0"), (args, line))
                    self.assertEqual((now["Speaker Switch"], now["Line Out Playback Volume"]), ("off", "0"), args)
                    return out

                def sink(**when):
                    volume = step("pactl", "get-sink-volume", "@DEFAULT_SINK@", **when)
                    return int(volume.split("%")[0].split()[-1]), step("pactl", "get-sink-mute", "@DEFAULT_SINK@", **when) == "Mute: yes"

                def set_volume(percent, muted, kick, **when):
                    # sleep::set_volume with sleep::kick_to: 1 % is the step off 0 %.
                    if kick:
                        step("pactl", "set-sink-volume", "@DEFAULT_SINK@", f"{percent - 1 if percent else 1}%", **when)
                        # Headphones unplugged or a restart between the kick and the real level.
                        step("volume", "jack", **when)
                        if silent == "0":
                            step("volume", "restore", **when)
                    step("pactl", "set-sink-volume", "@DEFAULT_SINK@", f"{percent}%", **when)
                    step("pactl", "set-sink-mute", "@DEFAULT_SINK@", "1" if muted else "0", **when)

                step("volume", silent)
                before = sink()
                unsaved = silent == "0" and card not in ("room", "full again")
                self.assertEqual(before, (50 if silent == "mute" else 0, silent == "mute" or unsaved))
                set_volume(*before, kick=False)
                step("systemctl", "suspend", asleep=True)
                for _ in range(2):
                    set_volume(*before, kick=True, asleep=True)
                self.assertEqual(sink(asleep=True)[0], before[0])
                step("volume", "jack", asleep=True)
                if silent == "0":
                    # The player or its frontend starts again: a 0 % is a level, only a mute ends there.
                    step("volume", "restore", asleep=True)
                    step("volume", "unmute", asleep=True)
                    self.assertEqual(sink(asleep=True)[0], 0)
                # A volume key brings the sound back.
                self.events.write_text("")
                self.call("volume", "20", CARD="room", REAL_VOLUME=str(real))
                self.assertIn("Speaker Switch=on", self.events.read_text().splitlines())
                self.assertFalse(mark.exists())

    def test_start_with_a_broken_audio_chip(self):
        """Whatever the chip refuses, the menu comes up, and the speaker is silent by then."""
        dac = ["DAC Playback Volume", "DAC Playback Switch"]
        everything = [*dac, "Line Out Playback Switch", "Speaker Switch", "Line Out Playback Volume"]
        for saved, broken in [("0", [name]) for name in everything] + [("0", everything), ("50", dac), ("50", ["Speaker Switch"]), ("50", everything)]:
            with self.subTest(saved=saved, broken=broken):
                self.put("games/pocket-ui/storage/.config/pocket-ui/volume", saved + "\n")
                self.put("storage/.config/pocket-ui/volume", saved + "\n")
                self.chip()
                self.events.write_text("")
                self.call("start", rc=17, BROKEN=",".join(broken))
                self.assertFalse((self.root / "run/paperplane/frontend_reason").exists())
                lines = self.events.read_text().splitlines()
                before = lines[:next(i for i, line in enumerate(lines) if line.startswith("ui "))]
                now = dict(line.split("=") for line in before if line.startswith(("Line Out", "Speaker")))
                if broken != everything:
                    self.assertTrue(now.get("Line Out Playback Switch") == "off" or
                                    (now.get("Speaker Switch"), now.get("Line Out Playback Volume")) == ("off", "0"), before)

    def test_mixer(self):
        for pct, level in [(0, 0), (1, 2), (50, 16), (100, 31)]:
            for jack in (0, 1):
                self.events.write_text("")
                self.put("run/pocket-ui/headphones", str(jack))
                self.call("volume", str(pct))
                expected = ["DAC Playback Volume 63", "DAC Playback Switch on", "Line Out Playback Switch on",
                            "Speaker Switch " + ("off" if jack else "on"), f"Line Out Playback Volume {level}"] if pct else self.SILENT
                self.assertEqual(self.events.read_text().splitlines(), ["-q -c Codec cset name="+s for s in expected])
        self.call("pactl", "set-sink-volume", "@DEFAULT_SINK@", "30%")
        self.assertIn("30%", self.call("pactl", "get-sink-volume", "@DEFAULT_SINK@"))
        self.call("pactl", "set-sink-mute", "@DEFAULT_SINK@", "1")
        self.assertEqual(self.call("pactl", "get-sink-mute"), "Mute: yes")
        self.call("brightness", "set", "25")
        path = Path(self.env["POCKETUI_BACKLIGHT"]) / "brightness"
        self.assertEqual(path.read_text(), "10\n")
        self.call("brightness", "restore")
        self.assertEqual(path.read_text(), "60\n")

    def test_values_without_a_newline(self):
        """Another program or a hand edit can leave the newline out; read then fails with the value set."""
        light = Path(self.env["POCKETUI_BACKLIGHT"])
        saved = Path(self.env["BRICK_STATE"]) / "brightness"
        for end in ("\n", ""):
            with self.subTest(end=end):
                saved.write_text("50" + end)
                (light / "max_brightness").write_text("200" + end)
                (light / "brightness").write_text("10\n")
                self.call("brightness", "restore")
                self.assertEqual((light / "brightness").read_text(), "100\n")
                with Group(["/bin/sleep", "5"], env=self.env) as child:
                    self.put("run/pocket-ui/pocket-ui.pid", f"{child.pid}{end}")
                    self.call("systemctl", "poweroff")
                    self.assertEqual(child.wait(timeout=1), -signal.SIGTERM)
        # Nothing to restore, or nothing to go by.
        (light / "brightness").write_text("10\n")
        saved.write_text("")
        self.call("brightness", "restore")
        saved.unlink()
        self.call("brightness", "restore")
        saved.write_text("50\n")
        (light / "max_brightness").write_text("")
        self.call("brightness", "restore", rc=1)
        self.assertEqual((light / "brightness").read_text(), "10\n")
        for pid in ("", "1", "x"):
            self.put("run/pocket-ui/pocket-ui.pid", pid)
            self.call("systemctl", "poweroff", rc=1)
        # The time goes to the hardware clock that is there, only when it is one worth keeping, and nothing waits for it.
        self.put("dev/rtc1")
        for now, kept in (("1793019900", [f"hwclock -w -u -f {self.root}/dev/rtc1"]), ("60", [])):
            self.put("bin/date", f"echo {now}\n", True)
            self.events.write_text("")
            with Group(["/bin/sleep", "5"], env=self.env) as child:
                self.put("run/pocket-ui/pocket-ui.pid", f"{child.pid}\n")
                self.call("systemctl", "poweroff")
            self.assertEqual([line for line in self.log() if line.startswith("hwclock")], kept)
        (self.root / "run/pocket-ui/pocket-ui.pid").unlink()
        self.call("systemctl", "poweroff", rc=1)

    def test_sleep(self):
        resume = ["ppwifi resume", "ppbt resume"]
        self.put("storage/.config/pocket-ui/volume", "50\n")
        restored = ["-q -c Codec cset name=" + s for s in (
            "DAC Playback Volume 63", "DAC Playback Switch on", "Line Out Playback Switch on",
            "Speaker Switch on", "Line Out Playback Volume 16")]
        for fail, rc in [("", 0), ("ppwifi", 1), ("ppbt", 1), ("lid", 90)]:
            self.events.write_text("")
            if fail == "lid":
                self.put("run/pocket-ui/lid-opened")
            self.call("systemctl", "suspend", FAIL=fail, POCKETUI_LID_SLEEP="1", rc=rc)
            lines = self.events.read_text().splitlines()
            self.assertCountEqual(lines[:2], ["ppwifi suspend", "ppbt suspend"])
            self.assertEqual(lines[2:], resume if fail else ["mem"] + resume + restored)
        self.events.write_text("")
        self.call("paperplane-suspend", "--recover")
        self.assertEqual(self.events.read_text().splitlines(), resume)

    def test_the_clock_goes_on_by_the_time_asleep(self):
        """The kernel's clock stands still in a sleep here. It is set before the Wi-Fi is back, and only with both readings."""
        rtc = self.put("sys/class/rtc/rtc1/since_epoch", "5000\n")
        self.put("bin/date", """case $1 in
    -s) echo "date $*" >>"$ROOT/events" ;;
    *) ! grep -q mem "$ROOT/events" || echo "$RTC_AFTER" >"$ROOT/sys/class/rtc/rtc1/since_epoch"; echo 1793019900 ;;
esac
""", True)
        for after, steps in (("33800", ["date -s @1793048700"]), ("5001", []), ("", []), ("x", [])):
            with self.subTest(after=after):
                rtc.write_text("5000\n")
                self.events.write_text("")
                self.call("systemctl", "suspend", RTC_AFTER=after)
                lines = self.log()
                self.assertEqual(lines[lines.index("mem") + 1:lines.index("ppwifi resume")], steps)
        rtc.unlink()
        rtc.parent.rmdir()
        self.events.write_text("")
        self.call("systemctl", "suspend", RTC_AFTER="33800")
        self.assertNotIn("date", " ".join(self.log()))

    def test_lid_opened_on_the_way_to_sleep(self):
        """Every clamshell stays awake; a lid file left on any other handheld, or with lid sleep off, stops nothing."""
        self.put("storage/.config/pocket-ui/volume", "50\n")
        lids = ["rg35xx-sp", "rg34xx-sp", "rg-sp"]
        flat = ["rg35xx-plus", "rg35xx-h", "rg34xx", "rg40xx-h", "rg40xx-v", "rg28xx", "rgcubexx", ""]
        for device, lid_sleep, opened in [(d, "1", True) for d in lids + flat] + [(d, "0", True) for d in lids] + [(d, "1", False) for d in lids]:
            with self.subTest(device=device, lid_sleep=lid_sleep, opened=opened):
                mark = self.put("run/pocket-ui/lid-opened")
                if not opened:
                    mark.unlink()
                self.events.write_text("")
                awake = opened and lid_sleep == "1" and device in lids
                self.call("systemctl", "suspend", POCKETUI_DEVICE=device, POCKETUI_LID_SLEEP=lid_sleep, rc=90 if awake else 0)
                lines = self.events.read_text().splitlines()
                self.assertEqual("mem" in lines, not awake)
                # The radios come back either way.
                self.assertEqual([line for line in lines if line.endswith(" resume")], ["ppwifi resume", "ppbt resume"])

    def test_wake_with_unavailable_mixer(self):
        self.put("bin/amixer", 'echo failed >>"$ROOT/events"; exit 1\n', True)
        self.call("systemctl", "suspend")
        self.assertEqual(self.events.read_text().splitlines()[-4:], ["mem", "ppwifi resume", "ppbt resume", "failed"])

    def test_clock(self):
        self.put("lib/pptime", 'echo "$*" >>"$ROOT/events"; cat "$ROOT/status"', True)
        # As pptime prints them. A failed query after a good one leaves the clock set; an answer as the device falls
        # asleep does not set it, though pptime counts it as its last good one.
        ok = "available=1\nauto=1\nbusy=0\nlast=result=ok at_ms=5 why=now server=a offset_ms=+9 step=1 rtc=ok ms=40\nlast_ok_ms=5\n"
        for status, ntp, synced in (
            (ok, "yes", "yes"),
            (ok.replace("step=1", "step=0"), "yes", "yes"),
            (ok.replace("step=1 rtc=ok", "step=skipped rtc=none"), "yes", "no"),
            (ok.replace("result=ok", "result=failed"), "yes", "yes"),
            ("available=1\nauto=1\nbusy=0\nlast=result=failed at_ms=5 why=lease\n", "yes", "no"),
            ("available=1\nauto=0\nbusy=0\n", "no", "no"),
            ("available=0\nauto=1\nbusy=0\n", "no", "no"),
        ):
            with self.subTest(status=status):
                self.put("status", status)
                self.assertEqual(self.call("timedatectl", "show"), f"NTP={ntp}\nNTPSynchronized={synced}")
        self.events.write_text("")
        self.call("timedatectl", "set-ntp", "false")
        self.call("systemctl", "restart", "systemd-timesyncd")
        self.assertEqual(self.events.read_text().splitlines(), ["auto off", "sync now"])

    def test_the_chosen_zone_is_there_again_after_a_start(self):
        """pocket-ui keeps the name on GAMES; the start makes the links it reads and TZ from it, and no stored name
        can leave it without a zone. No clock is set and no time of a file moves."""
        self.put(self.app / "bin/pocket-ui", '''
echo "zone $TZ|$(readlink "$POCKETUI_HW_ROOT/etc/localtime")|$(date -d @1798761600 +%H:%M)" >>"$ROOT/events"
''', True)
        save = self.put("storage/roms/gba/game.srm", "save")
        os.utime(save, (1700000000, 1700000000))
        zones = self.app / "zoneinfo"
        chosen = self.root / "storage/.config/pocket-ui/timezone"
        for stored, zone, hour in ((None, "UTC", "00:00"), ("Europe/Berlin\n", "Europe/Berlin", "01:00"),
                                   ("Asia/Kolkata\n", "Asia/Kolkata", "05:30"), ("Europe/Nowhere\n", "UTC", "00:00"),
                                   ("../../../etc/passwd\n", "UTC", "00:00"), ("", "UTC", "00:00")):
            with self.subTest(stored=stored):
                if stored is not None:
                    chosen.write_text(stored)
                self.events.write_text("")
                self.call("start")
                self.assertEqual([line for line in self.events.read_text().splitlines() if line.startswith("zone ")],
                                 [f"zone {zones}/{zone}|../usr/share/zoneinfo/{zone}|{hour}"])
                self.assertEqual(os.readlink(Path(self.env["POCKETUI_HW_ROOT"]) / "usr/share/zoneinfo"), str(zones))
        self.assertEqual(save.stat().st_mtime, 1700000000)

    def test_only_a_short_plain_file_names_the_zone(self):
        self.put(self.app / "bin/pocket-ui", 'echo "zone $TZ" >>"$ROOT/events"\n', True)
        chosen = self.root / "storage/.config/pocket-ui/timezone"
        chosen.parent.mkdir(parents=True, exist_ok=True)
        utc = f"zone {self.app}/zoneinfo/UTC"
        for name, make in (
            ("an endless line", lambda: chosen.write_text("Europe/Berlin" + "x" * 1_000_000)),
            ("more lines", lambda: chosen.write_text("Europe/Berlin\n" + "x" * 1_000_000)),
            ("a pipe", lambda: os.mkfifo(chosen)),
            ("a device", lambda: chosen.symlink_to("/dev/zero")),
        ):
            with self.subTest(name):
                chosen.unlink(missing_ok=True)
                make()
                self.events.write_text("")
                self.call("start")
                self.assertEqual([line for line in self.events.read_text().splitlines() if line.startswith("zone ")], [utc])

    def test_a_development_app_without_zone_data_uses_the_images(self):
        dev = self.put("games/pocket-ui/dev/enable").parent
        shutil.copytree(self.app, dev / "app", ignore=shutil.ignore_patterns("zoneinfo"))
        self.put(dev / "app/bin/pocket-ui", 'echo "zone $TZ" >>"$ROOT/events"\n', True)
        self.call("start")
        self.assertIn(f"zone {self.app}/zoneinfo/UTC", self.events.read_text().splitlines())

    STAMP = r"at uptime [0-9]+\.[0-9]+ s, pid [0-9]+"

    def boot_log(self):
        return (self.root / "games/pocket-ui/logs/boot.log").read_text()

    def test_boot_marks_come_once_with_what_the_card_read(self):
        self.put("sys/block/mmcblk0/stat", "    1204      310    48210      912       17        9      208       31        0      640      943\n")
        names = ["start_enter", "pu_fb_launch", "pu_ui_launch"]
        with self.session():
            self.uis(1)
            lines = self.log()
            order = [line for line in lines if line in names or line.startswith(("display ", "ui panel"))]
            self.assertEqual([line.split()[0] for line in order], ["start_enter", "pu_fb_launch", "display", "pu_ui_launch", "ui"])
            # Another screen starts both programs again, but the boot is over.
            self.port.write_text("connected\n")
            self.uis(2)
            self.assertEqual([line for line in self.log() if line in names], names)
        for name in names:
            self.assertEqual(len(re.findall(rf"^{name} {self.STAMP}, card 1204 reads 48210 sectors 912 ms$", self.boot_log(), re.M)), 1, self.boot_log())

    def test_boot_marks_without_the_card_counters(self):
        for body in (None, "", "12 3\n"):
            with self.subTest(stat=body):
                shutil.rmtree(self.root / "run/pocket-ui", ignore_errors=True)
                stat = self.put("sys/block/mmcblk0/stat", body or "")
                if body is None:
                    stat.unlink()
                (self.root / "games/pocket-ui/logs/boot.log").unlink(missing_ok=True)
                with self.session():
                    self.events.write_text("")
                    self.uis(1)
                self.assertEqual(len(re.findall(rf"^\w+ {self.STAMP}$", self.boot_log(), re.M)), 3, self.boot_log())
                self.assertNotIn("cannot open", self.boot_log())

    def small_reads(self):
        """The kernel's read size. Each pocket-fb notes what it was when it started."""
        # The wait for the picture has a limit, and the test's seconds are short.
        self.put("bin/sleep", '[ "$1" != 1 ] || exec /bin/sleep 0.1\nexec /bin/sleep 0.01\n', True)
        size = self.put("sys/block/mmcblk0/queue/read_ahead_kb", "128\n")
        path = self.app / "bin/pocket-fb"
        first, rest = path.read_text().split("\n", 1)
        path.write_text(f"""{first}
import sys
if sys.argv[1] != "--ipc-send":
    try:
        note = open({str(size)!r}).read()
    except FileNotFoundError:
        note = "none\\n"
    open({str(self.events)!r}, "a").write("reads " + note)
{rest}""")
        return size

    def reads(self):
        return [line.removeprefix("reads ") for line in self.log() if line.startswith("reads ")]

    def test_the_card_reads_small_pieces_until_the_first_picture(self):
        size = self.small_reads()
        with self.session():
            self.uis(1)
            time.sleep(self.watched)
            self.assertEqual(size.read_text(), "32\n", "until the picture")
            self.put("run/paperplane/menu_first_draw")
            self.wait_until(lambda: size.read_text() == "128\n", "the kernel's own size")
            # Another screen starts both programs again, but the boot is over.
            self.port.write_text("connected\n")
            self.uis(2)
            self.assertEqual(size.read_text(), "128\n")
        self.assertEqual(self.reads(), ["32", "128"])
        self.assertEqual(size.read_text(), "128\n")

    def test_small_reads_end_without_a_picture(self):
        size = self.small_reads()
        # BusyBox has a sleep of its own and passes by the quick one in PATH.
        text, limits = re.subn(r"-ge 400\b", "-ge 20", self.start.read_text())
        self.assertEqual(limits, 1)
        self.start.write_text(text)
        with self.session():
            self.uis(1)
            self.wait_until(lambda: size.read_text() == "128\n", "the limit")
        self.assertEqual(self.reads(), ["32"])

    def test_small_reads_end_with_the_session(self):
        size = self.small_reads()
        with self.session():
            self.uis(1)
            self.assertEqual(size.read_text(), "32\n")
        self.assertEqual(size.read_text(), "128\n")
        # The programs start once more in the same boot: they are in memory now.
        with self.session():
            self.uis(2)
            self.assertEqual(size.read_text(), "128\n")

    def test_a_picture_is_on_the_screen_before_the_shelf(self):
        """Only at the first start, on the panel, turned or not. The screens have room for twice its size."""
        picture = self.app / "boot-picture.png"
        head = picture.read_bytes()[:24]
        self.assertEqual(head[:8], b"\x89PNG\r\n\x1a\n")
        width, height = struct.unpack(">II", head[16:])
        self.assertTrue(width <= 320 and height <= 240, (width, height))
        for cmdline in ("quiet pp_screen=640x480", "pp_screen=480x640 pp_rotate=270"):
            with self.subTest(cmdline=cmdline):
                self.put("proc/cmdline", cmdline + "\n")
                (self.root / "run/pocket-ui/pu_fb_launch").unlink(missing_ok=True)
                for asked in (True, False):
                    self.events.write_text("")
                    self.call("start", rc=17)
                    displays = [line for line in self.log() if line.startswith("display ")]
                    self.assertEqual([f" --first-picture {picture} --sockets-first " in line + " " for line in displays], [asked])

    def test_small_reads_end_with_a_start_that_fails_early(self):
        size = self.small_reads()
        library = self.root / "lib/common.sh"
        usual = library.read_text()
        program, logs, roms = self.app / "bin/brick-hw", self.root / "games/pocket-ui/logs", self.root / "games/Roms"

        def fails(why, rc=78, mounting="", **extra):
            with self.subTest(why):
                size.write_text("128\n")
                self.events.write_text("")
                library.write_text(usual + f"""
mount_games() {{ echo "reads $(cat "{size}")" >>"$ROOT/events"; {mounting or '[ "$FAIL" != games ]'}; }}
""")
                self.call("start", rc=rc, **extra)
                self.assertEqual(self.reads(), ["32"], "while it starts")
                self.assertEqual(size.read_text(), "128\n")
                if rc == 78:
                    self.assertIn(why, (self.root / "run/paperplane/frontend_reason").read_text())

        fails("Cannot mount GAMES", FAIL="games")
        fails("asked to stop", rc=143, mounting="kill -TERM $$")
        program.chmod(0o644)
        fails("Missing brick-hw")
        program.chmod(0o755)
        self.put(logs)
        fails("Cannot create log folder")
        logs.unlink()
        self.put(roms)
        fails("Cannot create storage folders")

    def test_a_kernel_without_the_read_size_starts_as_ever(self):
        self.small_reads().unlink()
        with self.session():
            self.uis(1)
        self.assertEqual(self.reads(), ["none"])
        self.assertNotIn("read_ahead_kb", self.boot_log())

    def test_first_start_brightness(self):
        """A default is only for a card without a saved level: that one always wins."""
        light = Path(self.env["POCKETUI_BACKLIGHT"])
        saved = Path(self.env["BRICK_STATE"]) / "brightness"
        (light / "max_brightness").write_text("2499\n")
        now = light / "brightness"

        def restore(*args, rc=0):
            now.write_text("1250\n")
            self.call("brightness", "restore", *args, rc=rc)
            return now.read_text()

        for body in (None, "", "\n"):
            with self.subTest(saved=body):
                saved.unlink(missing_ok=True)
                if body is not None:
                    saved.write_text(body)
                self.assertEqual(restore("75"), "1874\n")
                self.assertEqual(restore(), "1250\n")
                for level, light_now in (("5", "124\n"), ("100", "2499\n")):
                    self.assertEqual(restore(level), light_now)
                for bad in ("0", "4", "101", "abc", "-5", "7.5"):
                    self.assertEqual(restore(bad, rc=2), "1250\n", bad)
                # Nobody chose the default, so it is not saved as a choice.
                self.assertEqual(saved.read_text() if saved.exists() else None, body)
        saved.write_text("50\n")
        for args in ((), ("75",), ("abc",)):
            self.assertEqual(restore(*args), "1249\n", args)

    def test_start_uses_the_first_start_brightness(self):
        saved = Path(self.env["BRICK_STATE"]) / "brightness"
        with self.session():
            self.assertEqual(self.uis(1), ["ui panel=180 sound="])
            self.assertFalse(saved.exists())
        saved.write_text("50\n")
        self.events.write_text("")
        with self.session():
            self.assertEqual(self.uis(1), ["ui panel=120 sound="])

    def test_the_panel_gets_its_own_light_back_after_the_tv(self):
        """Without a saved level the panel returns to what it showed before the TV, not to the first start's default."""
        with self.session():
            self.uis(1)
            self.light.write_text("77\n")
            self.port.write_text("connected\n")
            self.assertEqual(self.uis(2)[1], "ui panel=0 sound=HDMI")
            self.port.write_text("disconnected\n")
            self.assertEqual(self.uis(3)[2], "ui panel=77 sound=")

    def test_power(self):
        for word in ("poweroff", "reboot"):
            self.put("bin/"+word, "echo forbidden >>\"$ROOT/events\"\n", True)
            with Group(["/bin/sleep", "5"], env=self.env) as child:
                self.put("run/pocket-ui/pocket-ui.pid", f"{child.pid}\n")
                self.call("systemctl", word)
                self.assertEqual(child.wait(timeout=1), -signal.SIGTERM)
                self.assertEqual(Path(self.env["PAPERPLANE_REQUEST"]).read_text(), word+"\n")
        self.assertEqual(self.events.read_text(), "")


class BusyBox(Frontend):
    shell = "ash"
    # BusyBox has a sleep of its own, so here its seconds are real.
    watched = 3


if __name__ == "__main__":
    # A time limit's TERM ends the run as Ctrl+C does, with what the tests started.
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    try:
        unittest.main(verbosity=2)
    finally:
        end_left_behind(ROOTS)
