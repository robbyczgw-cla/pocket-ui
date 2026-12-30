#!/usr/bin/env python3
"""SSH on PaperPlaneOS opens only for a session somebody opened on the device. The real server, the real helper, the
system's own ppssh and OpenSSH's client, in a container without a network. Nothing here touches a real device.

    build.sh BUILD x86_64-linux-musl
    SSH_BUILD=BUILD PAPERPLANE_SYSTEM=<PaperPlaneOS>/system python3 -I test-session.py

SSH_BUILD_ARM=<build for aarch64-linux-musl> QEMU=<qemu-aarch64-static> run the image's own programs instead.
Needs docker, openssl and a static busybox. What is missing is an error, never a pass.
"""
import contextlib
import os
from pathlib import Path
import shlex
import shutil
import string
import subprocess as sp
import tempfile
import time
import unittest

HERE = Path(__file__).resolve().parent
GATE = "/run/pocket-ui/gate/ssh"
SERVER = "/usr/lib/pocket-ui/gate/dropbear"
TOOL = "/usr/lib/pocket-ui/gate/ssh-session"
PPSSH = "/lib/paperplane/ppssh"
WANTED = "/mnt/games/PaperPlane/ssh/enabled"
# Both made up for this test: the one on the screen, and one that the account itself has.
PASSWORD = string.ascii_lowercase[:-1] + "2"
ACCOUNT_PASSWORD = "-".join(("account", "for", "the", "test"))
NONCE = "0123456789abcdef" * 2
IMAGE = None


def setUpModule():
    """A system folder with the server where the image has it, as a container image of its own."""
    global IMAGE
    build = os.environ.get("SSH_BUILD_ARM") or os.environ.get("SSH_BUILD")
    system = os.environ.get("PAPERPLANE_SYSTEM")
    if not build or not system:
        raise SystemExit(__doc__)
    build, system = Path(build), Path(system)
    qemu = os.environ.get("QEMU") if os.environ.get("SSH_BUILD_ARM") else None
    if os.environ.get("SSH_BUILD_ARM") and not qemu:
        raise SystemExit("SSH_BUILD_ARM needs QEMU")
    tmp = tempfile.TemporaryDirectory(prefix="pp-ssh-root-")
    unittest.addModuleCleanup(tmp.cleanup)
    root = Path(tmp.name)
    gate = root / "usr/lib/pocket-ui/gate"
    for folder in ("bin", "usr/sbin", "lib", "etc", "dev", "proc", "sys", "run", "tmp", "mnt/games", "client"):
        (root / folder).mkdir(parents=True)
    gate.mkdir(parents=True)
    shutil.copy("/usr/bin/busybox", root / "bin/busybox")
    for applet in sp.run(["/usr/bin/busybox", "--list"], capture_output=True, text=True, check=True).stdout.split():
        if applet != "busybox":
            (root / "bin" / applet).symlink_to("busybox")
    (root / "sbin").symlink_to("bin")
    shutil.copytree(system / "lib/paperplane", root / "lib/paperplane")
    shutil.copy(system / "etc/passwd", root / "etc/passwd")
    # The image locks the account. Here it has a password, which must not help.
    account = sp.run(["openssl", "passwd", "-6", "-stdin"], input=ACCOUNT_PASSWORD, capture_output=True, text=True, check=True)
    (root / "etc/shadow").write_text(f"root:{account.stdout.strip()}:20000:0:99999:7:::\n")
    (root / "etc/shadow").chmod(0o600)
    shutil.copy(HERE / "dropbear", root / "usr/sbin/dropbear")
    if qemu:
        # The process keeps the name the system looks for: qemu is called "dropbear" here.
        (root / "arm").mkdir()
        shutil.copy(qemu, root / "arm/qemu")
        (root / "arm/q").mkdir()
        shutil.copy(qemu, root / "arm/q/dropbear")
        for name, runner in (("dropbear", "/arm/q/dropbear"), ("ssh-session", "/arm/qemu")):
            shutil.copy(build / name, root / "arm" / name)
            (gate / name).write_text(f'#!/bin/sh\nexec {runner} -0 "$0" /arm/{name} "$@"\n')
    else:
        for name in ("dropbear", "ssh-session"):
            shutil.copy(build / name, gate / name)
    for name in ("dropbear", "ssh-session"):
        (gate / name).chmod(0o755)
    for name in ("dropbearkey", "scp"):
        (root / "usr/sbin" / name).symlink_to("/usr/lib/pocket-ui/gate/dropbear")
    # The client is this computer's, with its own libraries.
    linked = sp.run(["ldd", "/usr/bin/ssh", "/usr/bin/scp", "/usr/bin/flock"], capture_output=True, text=True, check=True).stdout
    for word in {word for word in linked.split() if word.startswith("/") and not word.endswith(":")}:
        shutil.copy(word, root / "client" / Path(word).name)
    for name in ("ssh", "scp", "flock"):
        shutil.copy(f"/usr/bin/{name}", root / "client" / f"{name}.real")
        (root / "client" / name).write_text(
            f'#!/bin/sh\nexec /client/ld-linux-x86-64.so.2 --library-path /client /client/{name}.real "$@"\n')
        (root / "client" / name).chmod(0o755)
    sp.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "test", "-f", root / "client/key"], check=True)
    (root / "client/ask").write_text('#!/bin/sh\nprintf "%s\\n" "$GIVEN"\n')
    (root / "client/ask").chmod(0o755)
    tar = sp.Popen(["tar", "-C", root, "--owner=0", "--group=0", "--numeric-owner", "-c", "."], stdout=sp.PIPE)
    made = sp.run(["docker", "import", "-"], stdin=tar.stdout, capture_output=True, text=True, check=True)
    tar.stdout.close()
    if tar.wait():
        raise SystemExit("tar failed")
    IMAGE = made.stdout.strip()
    unittest.addModuleCleanup(sp.run, ["docker", "image", "rm", IMAGE], stdout=sp.DEVNULL)


class Box:
    """One device from power-on to power-off. Its shell plays start.sh: the session is its process."""

    def __init__(self):
        self.proc = sp.Popen(
            ["docker", "run", "--rm", "-i", "--init", "--network", "none", "--read-only", "--memory", "256m", "--cpus", "2",
             "--tmpfs", "/run:mode=0755", "--tmpfs", "/tmp", "--tmpfs", "/mnt/games:size=256k",
             "--env", "PATH=/usr/sbin:/usr/bin:/sbin:/bin", IMAGE, "/bin/sh"],
            stdin=sp.PIPE, stdout=sp.PIPE, stderr=sp.STDOUT, text=True)
        # One stream: docker hands on two in any order.
        self.run("exec 2>&1; mkdir -p /run/paperplane /run/user/0 /run/ppwifi /run/pocket-ui; echo on >/run/ppwifi/state")

    def run(self, script, timeout=20):
        """Output and status of a script in the box's own shell."""
        self.proc.stdin.write(f"{script}\necho \"@@ $?\"\n")
        self.proc.stdin.flush()
        lines, limit = [], time.monotonic() + timeout
        for line in self.proc.stdout:
            if line.startswith("@@ "):
                return "".join(lines).strip(), int(line.split()[1])
            lines.append(line)
            if time.monotonic() > limit:
                break
        raise AssertionError((script, lines))

    def end(self):
        with contextlib.suppress(OSError):
            self.proc.stdin.close()
        self.proc.wait(timeout=60)
        self.proc.stdout.close()


class Session(unittest.TestCase):
    def setUp(self):
        self.box = Box()
        self.addCleanup(self.box.end)

    def ok(self, script):
        out, status = self.box.run(script)
        self.assertEqual(status, 0, (script, out))
        return out

    def named(self):
        self.ok(f"{TOOL} reconcile $$ </dev/null")

    def opening(self, session=None, nonce=NONCE, until=0, password=PASSWORD):
        """Opens it the way pocket-ui does: the password, then the line that names it."""
        session = session or self.ok(f"cat {GATE}/session")
        self.ok(f"umask 077; cd {GATE} && printf '%s\\n' {password} >password.new && mv password.new password; cd /")
        ids = self.ok(f"stat -c '%d %i' {GATE}/password")
        self.line(f"{session} {nonce} {ids} {until}")

    def line(self, text, end="\\n"):
        self.ok(f"cd {GATE} && (umask 077; printf '%s{end}' {shlex.quote(text)} >open.new) && mv open.new open; cd /")

    def uptime(self):
        return int(float(self.ok("cat /proc/uptime").split()[0]))

    def listening(self):
        """Whether port 22 is bound, on either protocol."""
        rows = self.ok("cat /proc/net/tcp /proc/net/tcp6").splitlines()
        return any(row.split()[1].endswith(":0016") and row.split()[3] == "0A" for row in rows if ":" in row.split()[0] and row.split()[0] != "sl")

    def servers(self):
        return int(self.ok("ps -o comm | grep -c '^dropbear$' || true"))

    def wait(self, done, what, seconds=5):
        limit = time.monotonic() + seconds
        while not done():
            self.assertLess(time.monotonic(), limit, what)
            time.sleep(0.05)

    def login(self, command="echo in as $(id -u)", password=PASSWORD, user="root", options="", program="ssh"):
        """What the client prints, and how it ended."""
        auth = "-o PubkeyAuthentication=no" if "-i " not in options else ""
        return self.box.run(
            f"GIVEN={shlex.quote(password)} SSH_ASKPASS=/client/ask SSH_ASKPASS_REQUIRE=force DISPLAY=: /client/{program} -F /dev/null "
            f"-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o NumberOfPasswordPrompts=1 {auth} "
            f"{options} {user}@127.0.0.1 {shlex.quote(command)} </dev/null 2>/dev/null")

    def on(self):
        self.named()
        self.opening()
        self.ok(f"{PPSSH} on")
        self.assertIn("state=on", self.ok(f"{PPSSH} status"))
        self.assertTrue(self.listening())

    def nothing_starts(self, why):
        for start in (f"{PPSSH} follow", f"{PPSSH} on",
                      "dropbear -F -p 22 -r /run/key -P /run/x.pid </dev/null",
                      f"{SERVER} -F -p 22 -r /run/key -P /run/x.pid </dev/null"):
            _, status = self.box.run(f"timeout 5 {start}")
            if not start.startswith(PPSSH):
                self.assertNotIn(status, (0, 124, 143), (why, start))
            self.assertFalse(self.listening(), (why, start))
            self.assertEqual(self.servers(), 0, (why, start))

    def key(self):
        self.ok("dropbearkey -t ed25519 -f /run/key >/dev/null 2>&1")

    def test_a_restart_leaves_it_closed(self):
        """Whatever the card says, and before pocket-ui runs at all."""
        self.key()
        for saved in ("1", "0", None):
            with self.subTest(saved=saved):
                self.ok(f"mkdir -p {Path(WANTED).parent}; " + (f"echo {saved} >{WANTED}" if saved else f"rm -f {WANTED}"))
                self.nothing_starts(saved)

    def test_the_password_on_the_screen_is_the_only_way_in(self):
        self.on()
        self.assertEqual(self.login(), ("in as 0", 0))
        for wrong in (ACCOUNT_PASSWORD, PASSWORD[:-1], PASSWORD + "a", PASSWORD.upper(), ""):
            self.assertNotEqual(self.login(password=wrong)[1], 0, "a wrong password")
        self.assertNotEqual(self.login(user="nobody")[1], 0)
        # A key on the card: ppssh copies it to root's home, and it opens nothing.
        self.ok(f"cp /client/key.pub {Path(WANTED).parent}/authorized_keys; {PPSSH} stop; {PPSSH} follow; test -s /run/user/0/.ssh/authorized_keys")
        self.assertNotEqual(self.login(options="-i /client/key -o PasswordAuthentication=no")[1], 0)
        offered, _ = self.box.run("/client/ssh -v -F /dev/null -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null "
                                  "-o PreferredAuthentications=none root@127.0.0.1 true </dev/null 2>&1 | grep 'can continue'")
        self.assertTrue(offered.endswith(": password"), offered)
        self.assertEqual(self.login(), ("in as 0", 0))

    def test_files_go_both_ways(self):
        self.on()
        self.ok("echo payload >/tmp/here; chmod 755 /tmp/here")
        ask = f"GIVEN={PASSWORD} SSH_ASKPASS=/client/ask SSH_ASKPASS_REQUIRE=force DISPLAY=:"
        copy = (f"{ask} /client/scp -O -S /client/ssh -F /dev/null -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null "
                "-o LogLevel=ERROR -o PubkeyAuthentication=no")
        self.ok(f"{copy} /tmp/here root@127.0.0.1:/tmp/there </dev/null && {copy} root@127.0.0.1:/tmp/there /tmp/back </dev/null")
        self.assertEqual(self.ok("cat /tmp/back"), "payload")

    def test_a_login_with_a_terminal(self):
        self.on()
        self.background("tty >/tmp/terminal; id -u >>/tmp/terminal", terminal=True)
        self.wait(lambda: self.box.run("test -s /tmp/terminal")[1] == 0, "the shell")
        time.sleep(0.2)
        self.assertEqual(self.ok("cat /tmp/terminal").split(), ["/dev/pts/0", "0"])

    def test_the_server_names_itself(self):
        self.on()
        version, nonce, pid, start = self.ok(f"cat {GATE}/server").split()
        self.assertEqual((version, nonce), ("1", NONCE))
        self.assertIn(f"pid={pid}\n", self.ok(f"{PPSSH} status") + "\n")
        seen = int(self.ok(f"cat /proc/{pid}/stat").rsplit(")", 1)[1].split()[19])
        # QEMU gives a program its own idea of when it started, which is a little later than the kernel's.
        self.assertIn(int(start) - seen, range(100) if os.environ.get("SSH_BUILD_ARM") else (0,))
        self.assertEqual(self.ok(f"stat -c %a {GATE} {GATE}/server {GATE}/lock").split(), ["700", "600", "600"])

    def test_a_shell_does_not_hold_the_lock(self):
        """What somebody leaves running must not look like a server that will not end."""
        self.on()
        out, status = self.login("ls -l /proc/self/fd; setsid sleep 300 </dev/null >/dev/null 2>&1 &")
        self.assertEqual(status, 0)
        self.assertNotIn("gate", out)
        self.ok(f"{TOOL} close")

    def commands(self):
        return self.ok("ps -o args | grep -c '^sh -c sleep 30[01]' || true")

    def test_closing_ends_the_open_connections(self):
        self.on()
        self.background("sleep 300")
        self.background("sleep 301", terminal=True)
        self.wait(lambda: self.commands() == "2", "two connections")
        began = time.monotonic()
        self.ok(f"{TOOL} close")
        self.assertLess(time.monotonic() - began, 1.7)
        self.assertFalse(self.listening())
        self.assertEqual(self.servers(), 0)
        self.wait(lambda: self.commands() == "0", "the commands end too")
        self.assertEqual(self.ok(f"cat {WANTED}; ls {GATE}").split(), ["0", "control.lock", "keys", "lock"])
        self.key()
        self.nothing_starts("closed")

    def background(self, command, terminal=False):
        # A client with a terminal goes away with its input.
        self.box.run(
            ("sleep 60 </dev/null | " if terminal else "") +
            f"GIVEN={PASSWORD} SSH_ASKPASS=/client/ask SSH_ASKPASS_REQUIRE=force DISPLAY=: /client/ssh {'-tt' if terminal else '-n'} -F /dev/null "
            "-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o PubkeyAuthentication=no "
            f"root@127.0.0.1 {shlex.quote(command)} >/dev/null 2>&1 &")

    def closes_without_the_system(self):
        """Server and connections notice by themselves, within a second. "Closed" is said only when they are gone."""
        self.ok("rm /run/ppssh/pid")
        if self.box.run(f"{TOOL} close")[1] == 0:
            self.assertEqual(self.servers(), 0)
        self.wait(lambda: self.servers() == 0 and not self.listening(), "they end", 2)

    def test_closing_ends_a_server_the_system_lost(self):
        self.on()
        self.background("sleep 300")
        self.wait(lambda: self.servers() == 2, "a connection")
        self.closes_without_the_system()

    def test_a_silent_client_does_not_hold_it_open(self):
        self.on()
        self.box.run("sleep 60 </dev/null | nc 127.0.0.1 22 >/dev/null 2>&1 &")
        self.wait(lambda: self.servers() == 2, "a connection")
        self.closes_without_the_system()

    def test_a_late_starter_finds_it_closed(self):
        """Past the first look, but not listening yet, when it is switched off."""
        self.key()
        self.named()
        self.opening()
        self.box.run(f"sh -c 'kill -STOP $$; exec {SERVER} -F -p 22 -r /run/key -P /run/x.pid' </dev/null >/run/late 2>&1 & late=$!")
        self.wait(lambda: " T" in self.ok("grep State /proc/$late/status").replace("\t", " "), "the starter waits")
        self.ok(f"{TOOL} close")
        self.assertNotEqual(self.box.run("kill -CONT $late; wait $late")[1], 0)
        self.assertFalse(self.listening())

    def test_a_crashed_session_takes_its_opening_along(self):
        self.box.run(f"sh -c '{TOOL} reconcile $$ && : >/run/ready; while :; do sleep 1; done' </dev/null >/dev/null 2>&1 & front=$!")
        self.wait(lambda: self.box.run("test -e /run/ready")[1] == 0, "the session")
        self.opening()
        self.ok(f"{PPSSH} on")
        self.background("sleep 300")
        self.wait(lambda: self.servers() == 2, "a connection")
        self.box.run("kill -KILL $front; wait $front")
        self.wait(lambda: not self.listening() and self.servers() == 0, "everything ends", 4)
        # The system tries again by itself when Wi-Fi comes back, with the choice still saved.
        self.assertEqual(self.ok(f"cat {WANTED}"), "1")
        self.key()
        self.nothing_starts("the session is gone")
        # The next session cleans up and can open it again.
        self.ok(f"echo 1 >{WANTED}")
        self.named()
        self.assertEqual(self.ok(f"cat {WANTED}; ls {GATE}").split(), ["0", "control.lock", "keys", "lock", "session"])
        self.opening()
        self.ok(f"{PPSSH} on")
        self.assertEqual(self.login(), ("in as 0", 0))

    def test_cleaning_up_leaves_a_new_opening_alone(self):
        self.on()
        self.named()
        self.assertEqual(self.login(), ("in as 0", 0))
        # A process that is no part of the session's can neither take it over nor close it.
        self.box.run(f"sh -c 'sleep 60 & exec sleep 60' </dev/null >/dev/null 2>&1 & other=$!")
        self.assertEqual(self.box.run(f"{TOOL} reconcile $other")[1], 1)
        self.assertEqual(self.login(), ("in as 0", 0))

    def test_only_an_exact_opening_counts(self):
        self.key()
        self.named()
        session = self.ok(f"cat {GATE}/session")
        _, boot, pid, start = session.split()
        other = "0" * 8 + boot[8:]
        now = self.uptime()
        cases = {
            "another boot": lambda: self.opening(session=f"1 {other} {pid} {start}"),
            "another process": lambda: self.opening(session=f"1 {boot} 1 {start}"),
            "another start time": lambda: self.opening(session=f"1 {boot} {pid} {int(start) + 1}"),
            "another version": lambda: self.opening(session=f"2 {boot} {pid} {start}"),
            "a leading zero": lambda: self.opening(session=f"1 {boot} 0{pid} {start}"),
            "a short number": lambda: self.opening(nonce=NONCE[1:]),
            "too late": lambda: self.opening(until=max(now - 5, 1)),
            "too far ahead": lambda: self.opening(until=now + 600),
            "a short password": lambda: self.opening(password=PASSWORD[1:]),
            "a long password": lambda: self.opening(password=PASSWORD + "a"),
            "other characters": lambda: self.opening(password=PASSWORD[:-1] + "A"),
            "no line end": lambda: (self.opening(), self.line(self.ok(f"cat {GATE}/open"), end="")),
            "more after it": lambda: (self.opening(), self.line(self.ok(f"cat {GATE}/open") + " 0")),
            "an exchanged password": lambda: (self.opening(), self.ok(
                f"cd {GATE}; (umask 077; echo {PASSWORD} >x) && mv x password; cd /")),
            "a readable password": lambda: (self.opening(), self.ok(f"chmod 644 {GATE}/password")),
            "a second name": lambda: (self.opening(), self.ok(f"ln {GATE}/password {GATE}/x")),
            "a link": lambda: (self.opening(), self.ok(f"cd {GATE}; mv open x; ln -s x open; cd /")),
            "another owner": lambda: (self.opening(), self.ok(f"chown 1 {GATE}/open")),
            "no password": lambda: (self.opening(), self.ok(f"rm {GATE}/password")),
            "no opening": lambda: (self.opening(), self.ok(f"rm {GATE}/open")),
            "no session": lambda: (self.opening(), self.ok(f"rm {GATE}/session")),
            "no lock": lambda: (self.opening(), self.ok(f"rm {GATE}/lock")),
            "an open folder": lambda: (self.opening(), self.ok(f"chmod 755 {GATE}")),
            "a folder others write": lambda: (self.opening(), self.ok("chmod 777 /run/pocket-ui")),
        }
        for why, spoil in cases.items():
            with self.subTest(why):
                spoil()
                self.nothing_starts(why)
                self.ok(f"chmod 755 /run/pocket-ui; chmod 700 {GATE}; rm -f {GATE}/x {GATE}/open; {PPSSH} off; {TOOL} close; true")
                self.named()
                self.opening()
                self.ok(f"{PPSSH} on")
                self.assertTrue(self.listening(), f"after {why}")
                self.ok(f"{PPSSH} off")

    def test_an_opening_nobody_confirmed_runs_out(self):
        self.named()
        self.opening(until=self.uptime() + 3)
        self.ok(f"{PPSSH} on")
        self.assertTrue(self.listening())
        self.wait(lambda: not self.listening() and self.servers() == 0, "it runs out", 6)
        # Confirmed in time it stays, for the same server.
        self.opening(until=self.uptime() + 4)
        self.ok(f"{PPSSH} on")
        pid = self.ok(f"cut -d' ' -f3 {GATE}/server")
        self.line(self.ok(f"cat {GATE}/open").rsplit(" ", 1)[0] + " 0")
        time.sleep(6)
        self.assertEqual(self.login(), ("in as 0", 0))
        self.assertIn(f"pid={pid}\n", self.ok(f"{PPSSH} status") + "\n")

    def test_an_old_server_does_not_serve_a_new_opening(self):
        self.on()
        self.opening(nonce=NONCE[::-1])
        self.assertNotEqual(self.login()[1], 0)
        self.wait(lambda: not self.listening(), "the old one ends", 3)
        self.ok(f"{PPSSH} follow")
        self.assertEqual(self.login(), ("in as 0", 0))

    def test_only_one_server_and_only_port_22(self):
        self.on()
        self.key()
        for options in ("-p 22", "-p 2222", "-p 22 -p 2222", "-p 127.0.0.2:22", "-p 22 -B", ""):
            _, status = self.box.run(f"timeout 5 {SERVER} -F {options} -r /run/key -P /run/x.pid </dev/null 2>/dev/null")
            self.assertNotIn(status, (0, 124, 143), options)
            self.assertEqual(self.servers(), 1, options)
        self.ok(f"{PPSSH} off")
        for options in ("-p 2222", "-p 22 -p 2222", "-p 127.0.0.2:22", "-p 22 -B"):
            _, status = self.box.run(f"timeout 5 {SERVER} -F {options} -r /run/key -P /run/x.pid </dev/null 2>/dev/null")
            self.assertNotIn(status, (0, 124, 143), options)

    def test_it_comes_back_after_sleep_and_a_change_of_network(self):
        self.on()
        for gone, back in (("touch /run/ppwifi/asleep", "rm /run/ppwifi/asleep"),
                           ("echo off >/run/ppwifi/state", "echo on >/run/ppwifi/state")):
            self.ok(f"{gone}; {PPSSH} stop gone")
            self.assertFalse(self.listening())
            self.ok(f"{back}; {PPSSH} follow wifi_on")
            self.assertEqual(self.login(), ("in as 0", 0))

    def test_a_full_card_does_not_keep_it_open(self):
        self.on()
        self.box.run("cat /dev/zero >/mnt/games/full 2>/dev/null")
        out, status = self.box.run(f"{TOOL} close 2>&1")
        self.assertEqual(status, 0, out)
        self.assertIn("could not be saved", out)
        self.assertEqual(self.ok(f"cat {WANTED}"), "1")
        self.assertFalse(self.listening())
        self.assertEqual(self.servers(), 0)
        self.key()
        self.nothing_starts("the choice is still saved")

    def test_closing_waits_for_nobody(self):
        """Somebody holds the other lock, or the service hangs: it is closed all the same, and in time."""
        self.on()
        self.box.run(f"/client/flock {GATE}/control.lock sleep 30 </dev/null >/dev/null 2>&1 & sleep 0.2")
        began = time.monotonic()
        out, status = self.box.run(f"{TOOL} close 2>&1")
        self.assertEqual(status, 1, out)
        self.assertLess(time.monotonic() - began, 2)
        self.wait(lambda: not self.listening() and self.servers() == 0, "it ends", 3)

    def test_closing_comes_before_any_waiting(self):
        """Nobody gets in while it waits 0.4 s for the other side."""
        for _ in range(3):  # a busy computer is no failure
            self.named()
            self.opening()
            self.box.run(f"/client/flock {GATE}/control.lock sleep 2 </dev/null >/dev/null 2>&1 & sleep 0.2")
            took = self.ok("read -r a b </proc/uptime; "
                           f"{TOOL} close 2>/dev/null & while [ -e {GATE}/open ]; do :; done; read -r c d </proc/uptime; echo $a $c; wait $!; sleep 2")
            began, closed = map(float, took.split())
            if closed - began < 0.3:
                return
        self.fail(f"open for {closed - began:.2f} s more")

    def test_closing_what_was_never_open_does_nothing(self):
        self.ok(f"{TOOL} close")
        self.named()
        self.ok(f"{TOOL} close")
        self.assertEqual(self.ok("ls /mnt/games /run/ppssh 2>/dev/null; true"), "/mnt/games:")

    def test_wrong_use(self):
        for args in ("", "open", "reconcile", "reconcile x", "reconcile 0", "close now"):
            self.assertNotEqual(self.box.run(f"{TOOL} {args} 2>/dev/null")[1], 0, args)
        self.assertEqual(self.ok("ls /run/pocket-ui"), "")


if __name__ == "__main__":
    unittest.main(verbosity=2)
