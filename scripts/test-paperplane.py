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
import subprocess as sp
import tempfile
import threading
import time
import unittest

PACKAGE = Path(__file__).resolve().parents[1] / "deploy/paperplane/frontend"
SSID = 'München:"A"'
HEX = SSID.encode().hex()
SECRET = 'secret:"$()!'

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
                         "/run/ppwifi", "/etc/ppwifi/device.conf", "/sys/class/backlight/backlight", "/sys/class/power_supply/battery", "/sys/block/mmcblk0/stat", "storage=/storage", "/bin/busybox",
                         "proc=/proc", "system_certs=/etc/ssl/certs/ca-certificates.crt", "mark=/tmp/pocket-core.saving", "/tmp/pocket-core.effective-players.json"]:
                value = path.split("=")[-1]
                text = text.replace(path, path.replace(value, str(r) + value))
            text = text.replace(":/usr/sbin:/usr/bin:/sbin:/bin", ':$ROOT/bin:/usr/bin:/bin')
            text = text.replace("|| mount -o", '|| "$ROOT/bin/mount" -o').replace("then umount ", 'then "$ROOT/bin/umount" ')
            text = text.replace("/sys/power/state", str(r / "power-state"))
            # BusyBox sh prefers its own sync over the one in PATH.
            text = text.replace("\nsync ||", '\n"$ROOT/bin/sync" ||')
            script.write_text(text)
        # Never look for games among the processes of the host.
        self.assertIn(f"\nproc={r}/proc\nmark={r}/tmp/", (self.bin / "game-end").read_text())
        self.env = dict(ROOT=str(r), PATH=f"{self.bin}:{r}/bin:/usr/bin:/bin",
                        PAPERPLANE_GAMES=str(r / "games"), PAPERPLANE_RUN=str(r / "run/paperplane"),
                        PAPERPLANE_LIB=str(r / "lib"), PAPERPLANE_FRONTEND_FOLDER=str(self.front),
                        PAPERPLANE_REQUEST=str(r / "run/paperplane/request"), POCKETUI_DRM_ROOT=str(r / "drm"),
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
exec /bin/busybox "$@"
''', True)
        self.put("bin/mount", '''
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
awk -v path="$1" '$2!=path' "$ROOT/proc/mounts" >"$ROOT/m"
mv "$ROOT/m" "$ROOT/proc/mounts"
''', True)
        self.put("bin/sleep", 'exec /bin/sleep 0.01\n', True)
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
echo "player $POCKETUI_HOST_BIN|$POCKETUI_CORES|$POCKET_CORE_BRICK_DIRECT|$POCKET_CORE_SOFTWARE|$BRICK_RUN" >>"$ROOT/events"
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
    on|off) echo "$1" >"$file.next"; echo starting >"$file" ;;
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

    def test_start(self):
        meta = json.loads((PACKAGE / "frontend.json").read_text())
        self.assertEqual(meta, dict(format=1, name="pocket-ui", build_prefix="pu", overlay="overlay",
                                    logo="on", wifi_sleep_hook=True, game_partition_dirs=["Roms", "Saves", "pocket-ui"]))
        self.assertTrue((PACKAGE / "overlay/storage/.pocket-ui").exists())
        self.call("start", rc=17)
        lines = self.events.read_text().splitlines()
        self.assertIn("modprobe panfrost", lines)
        self.assertIn(f"player ||0|1|{self.root}/run/pocket-ui", lines)
        self.assertTrue((Path(self.env["POCKETUI_HW_ROOT"]) / "run/systemd/system").is_dir())
        order = ["start_enter", "games", "seed-rng", "bind", "-q", "display", "ui", "unmount"]
        positions = [next(i for i, line in enumerate(lines) if line.startswith(k)) for k in order]
        self.assertEqual(positions, sorted(positions))
        self.assertEqual(lines[-3:], ["unmount " + str(self.root / d) for d in
                                      ["storage/roms/savestates", "storage/roms", "storage"]])
        self.assertEqual(self.mounts.read_text(), "")
        self.assertTrue(any(line.endswith("--sockets-first --output panel --gl --gl-window gbm --gl-trust") for line in lines))
        self.assertEqual(sum(line.startswith("display") for line in lines), 1)
        self.assertNotIn("sunxi", " ".join(lines))
        self.assertTrue((self.root / "storage" / "home" / ".asoundrc").is_file())
        self.assertTrue((self.root / "storage/.config/emulationstation/es_systems.cfg").is_file())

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
            self.assertIn(f"player {player}|{target}|0|1|{self.root}/run/pocket-ui", lines)
            self.assertEqual(lines[-4:], ["unmount " + str(self.root / d) for d in
                                          ["storage/cores", "storage/roms/savestates", "storage/roms", "storage"]])
            self.assertEqual(self.mounts.read_text(), "")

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
        """An image without Wi-Fi starts all the same, asks nothing of the missing service and shows no radio."""
        radio = Path(self.env["POCKETUI_HW_ROOT"]) / "sys/class/rfkill"
        shutil.rmtree(radio)
        self.put("frontend/app/bin/pocket-ui", """
echo "radio $(cat "$POCKETUI_HW_ROOT/sys/class/rfkill/rfkill0/type" 2>/dev/null)" >>"$ROOT/events"
exit 17
""", True)
        self.put("lib/ppwifi", 'echo "asked ppwifi" >>"$ROOT/events"\nexit 1\n', True)
        conf = self.root / "etc/ppwifi/device.conf"
        for wifi in (False, True):
            with self.subTest(wifi=wifi):
                self.events.write_text("")
                if wifi:
                    self.put("etc/ppwifi/device.conf")
                else:
                    conf.unlink()
                self.call("start", rc=17)
                lines = self.events.read_text().splitlines()
                self.assertEqual("asked ppwifi" in lines, wifi)
                self.assertIn("radio wlan" if wifi else "radio ", lines)

    def test_boot_radio_after_first_frame(self):
        self.call("wifictl", "status")
        soft = Path(self.env["POCKETUI_HW_ROOT"]) / "sys/class/rfkill/rfkill0/soft"
        self.assertEqual(soft.read_text(), "1\n")
        with Group([self.bin / "wifictl", "watch"], env=self.env):
            self.put("radio", "on\n")
            self.put("run/ppwifi/state", "on\n")
            for _ in range(100):
                if soft.read_text() == "0\n":
                    break
                time.sleep(0.01)
            self.assertEqual(soft.read_text(), "0\n")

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
        self.put("lib/pptime", 'echo "$*" >>"$ROOT/events"; echo auto=1; echo last=ok', True)
        self.assertEqual(self.call("timedatectl", "show"), "NTP=yes\nNTPSynchronized=yes")
        self.call("timedatectl", "set-ntp", "false")
        self.call("systemctl", "restart", "systemd-timesyncd")
        self.assertEqual(self.events.read_text().splitlines(), ["status", "auto off", "sync now"])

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
