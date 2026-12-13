#!/usr/bin/env python3
"""Host behavioral tests for TrimUI Brick stock-SSH detection, shutdown, handover, and boot guard."""
import os
from pathlib import Path
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
HWBIN = ROOT / 'deploy/brick/hwroot/usr/bin'
BRICK_SSH = HWBIN / 'brick-ssh'
SYSTEMCTL = HWBIN / 'systemctl'
START_SH = ROOT / 'deploy/brick/start.sh'
SHELLS = (['dash'], ['busybox', 'ash'])

CORE_NAMES = (
    'gambatte', 'mgba', 'nestopia', 'snes9x', 'pcsx_rearmed', 'gpsp', 'fceumm',
    'picodrive', 'beetle_ngp', 'beetle_wswan', 'beetle_pce_fast', 'handy',
    'stella', 'prosystem', 'fbneo', 'mupen64plus_next', 'ppsspp', 'flycast',
    'gearsystem', 'beetle_supergrafx', 'pokemini', 'beetle_vb', 'fake08',
    'tic80', 'melondsds', 'dsperate', 'dosbox_pure', 'scummvm', 'yabause',
)


def free_port():
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]


def wait_for(predicate, timeout=5.0, step=0.05):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(step)
    return predicate()


def tcp_open(port):
    try:
        with socket.create_connection(('127.0.0.1', port), timeout=0.2):
            return True
    except OSError:
        return False


class BrickSshHarness(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix='brick-ssh-test-')
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.proc_dir = self.root / 'proc'
        self.proc_dir.mkdir()
        self.bins = self.root / 'bins'
        self.bins.mkdir()
        self.app = self.root / 'app'
        self.data = self.root / 'data'
        self.run_dir = self.root / 'run'
        self.state = self.data / 'storage/.config/pocket-ui'
        for p in (self.app / 'bin', self.state / 'remote', self.run_dir):
            p.mkdir(parents=True, exist_ok=True)
        self.dropbear = self._make_fake_dropbear(self.app / 'bin/dropbearmulti')
        self.port = free_port()
        self.procs = []
        self.addCleanup(self._cleanup_procs)

    def _cleanup_procs(self):
        # Stop any own dropbear started during a test first.
        pidf = self.run_dir / 'ssh/dropbear.pid'
        if pidf.exists():
            try:
                os.kill(int(pidf.read_text().strip()), signal.SIGKILL)
            except (OSError, ValueError):
                pass
        keyspidf = self.run_dir / 'ssh/keys.pid'
        if keyspidf.exists():
            try:
                os.kill(int(keyspidf.read_text().strip()), signal.SIGKILL)
            except (OSError, ValueError):
                pass
        for proc in self.procs:
            if proc.poll() is None:
                try:
                    proc.kill()
                except OSError:
                    pass
            try:
                proc.wait(timeout=2)
            except subprocess.SubprocessError:
                pass

    def _make_fake_dropbear(self, path):
        path.write_text(
            '#!/usr/bin/env python3\n'
            'import os, signal, socket, sys, time\n'
            'args = sys.argv[1:]\n'
            'if not args:\n'
            '    sys.exit(2)\n'
            'mode = args[0]\n'
            'if mode == "dropbearkey":\n'
            '    key = args[args.index("-f") + 1]\n'
            '    with open(key, "w") as fh:\n'
            '        fh.write("fake-ed25519-host-key\\n")\n'
            '    sys.exit(0)\n'
            'if mode == "dropbear":\n'
            '    port = int(args[args.index("-p") + 1])\n'
            '    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)\n'
            '    srv.bind(("127.0.0.1", port))\n'
            '    srv.listen(4)\n'
            '    def stop(*_):\n'
            '        srv.close()\n'
            '        sys.exit(0)\n'
            '    signal.signal(signal.SIGTERM, stop)\n'
            '    if os.environ.get("FAKE_DROPBEAR_SPAWN_SESSION") == "1":\n'
            '        child_pid = os.fork()\n'
            '        if child_pid == 0:\n'
            '            srv.close()\n'
            '            marker = os.environ.get("FAKE_DROPBEAR_SESSION_PIDFILE")\n'
            '            if marker:\n'
            '                with open(marker, "w") as fh:\n'
            '                    fh.write(f"{os.getpid()}\\n")\n'
            '            while True:\n'
            '                time.sleep(1)\n'
            '    while True:\n'
            '        time.sleep(1)\n'
            'sys.exit(2)\n'
        )
        path.chmod(0o755)
        return path

    def base_env(self, extra=None):
        env = dict(
            os.environ,
            BRICK_APP=str(self.app),
            BRICK_DATA=str(self.data),
            BRICK_RUN=str(self.run_dir),
            BRICK_STATE=str(self.state),
            BRICK_DROPBEAR=str(self.dropbear),
            BRICK_SSH_PORT=str(self.port),
            BRICK_SSH_PROC=str(self.proc_dir),
            BRICK_SSH_STOP_WAIT='1',
            BRICK_SSH_KEYS_EVERY='60',
        )
        if extra:
            env.update(extra)
        return env

    def _symlink_python(self, name):
        link = self.bins / name
        if not link.exists():
            os.symlink(sys.executable, link)
        return link

    def spawn_real(self, exe_name, argv=None, code=None, ready_file=None):
        """Spawn a real OS process with kernel comm=exe_name and expose /proc/<pid> inside self.proc_dir."""
        link = self._symlink_python(exe_name)
        if code is None:
            code = 'import time\nwhile True: time.sleep(1)\n'
        if argv is None:
            argv = [str(link), '-c', code]
        proc = subprocess.Popen(argv, executable=str(link))
        self.procs.append(proc)
        os.symlink(f'/proc/{proc.pid}', self.proc_dir / str(proc.pid))
        if ready_file is not None:
            self.assertTrue(wait_for(ready_file.exists, timeout=5.0), f'{exe_name} did not become ready')
        else:
            time.sleep(0.05)
        return proc

    def spawn_dropbearmulti(self, subcmd):
        """Spawn a real process with comm=dropbearmulti and argv=[.../dropbearmulti, subcmd]."""
        link = self._symlink_python('dropbearmulti')
        subcmds = self.root / 'subcmds'
        subcmds.mkdir(exist_ok=True)
        script = subcmds / subcmd
        script.write_text('import time\nwhile True: time.sleep(1)\n')
        proc = subprocess.Popen([str(link), subcmd], executable=str(link), cwd=str(subcmds))
        self.procs.append(proc)
        os.symlink(f'/proc/{proc.pid}', self.proc_dir / str(proc.pid))
        time.sleep(0.05)
        return proc

    def run_ssh(self, shell, *args, extra_env=None):
        return subprocess.run(
            [*shell, str(BRICK_SSH), *args],
            env=self.base_env(extra_env),
            capture_output=True,
            text=True,
            timeout=15,
        )

    def run_systemctl(self, shell, *args, extra_env=None):
        return subprocess.run(
            [*shell, str(SYSTEMCTL), *args],
            env=self.base_env(extra_env),
            capture_output=True,
            text=True,
            timeout=15,
        )

    def test_status_detects_foreign_daemons(self):
        cases = [
            ('dropbear', lambda: self.spawn_real('dropbear')),
            ('dropbearmulti dropbear', lambda: self.spawn_dropbearmulti('dropbear')),
            ('sshd', lambda: self.spawn_real('sshd')),
            (
                'sshd setproctitle',
                lambda: self.spawn_real(
                    'sshd',
                    argv=[
                        'sshd: /usr/sbin/sshd -D [listener] 0 of 10-100 startups',
                        '-c',
                        'import time\nwhile True: time.sleep(1)\n',
                    ],
                ),
            ),
        ]
        for shell in SHELLS:
            for label, start_fn in cases:
                with self.subTest(shell=shell, daemon=label):
                    for entry in self.proc_dir.iterdir():
                        entry.unlink()
                    proc = start_fn()
                    try:
                        st = self.run_ssh(shell, 'status')
                        self.assertEqual(st.returncode, 0, f'{label} should be active: {st.stderr}')
                        for alias in ('ssh', 'ssh.service', 'sshd', 'sshd.service', 'dropbear'):
                            sc = self.run_systemctl(shell, 'is-active', alias)
                            self.assertEqual(sc.returncode, 0, (alias, sc.stderr))
                            self.assertEqual(sc.stdout.strip(), 'active')
                    finally:
                        proc.kill()
                        proc.wait(timeout=2)

    def test_decoys_are_ignored_by_status_and_stop(self):
        for shell in SHELLS:
            with self.subTest(shell=shell):
                for entry in self.proc_dir.iterdir():
                    entry.unlink()
                decoys = [
                    self.spawn_real('ssh', argv=[str(self._symlink_python('ssh')), '-c', 'import time; time.sleep(60)', 'root@192.0.2.1']),
                    self.spawn_dropbearmulti('scp'),
                    self.spawn_dropbearmulti('dropbearkey'),
                    self.spawn_real('pocket-ui', argv=[str(self._symlink_python('pocket-ui')), '-c', 'import time; time.sleep(60)', 'dropbear', 'sshd']),
                    self.spawn_real('sh', argv=[str(self._symlink_python('sh')), '-c', 'import time; time.sleep(60)', 'brick-ssh', 'dropbear', 'sshd']),
                ]
                try:
                    st = self.run_ssh(shell, 'status')
                    self.assertNotEqual(st.returncode, 0, 'decoys must not look like an active SSH daemon')
                    sc = self.run_systemctl(shell, 'is-active', 'sshd')
                    self.assertEqual(sc.returncode, 3)
                    self.assertEqual(sc.stdout.strip(), 'inactive')
                    stop = self.run_ssh(shell, 'stop')
                    self.assertEqual(stop.returncode, 0, stop.stderr)
                    for decoy in decoys:
                        self.assertIsNone(decoy.poll(), f'decoy pid {decoy.pid} must stay alive')
                finally:
                    for decoy in decoys:
                        decoy.kill()
                        decoy.wait(timeout=2)

    def test_stop_terminates_foreign_daemons_and_sigkill_fallback(self):
        for shell in SHELLS:
            with self.subTest(shell=shell, mode='graceful'):
                for entry in self.proc_dir.iterdir():
                    entry.unlink()
                p_db = self.spawn_real('dropbear')
                p_sshd = self.spawn_real('sshd')
                stop = self.run_systemctl(shell, 'stop', 'sshd')
                self.assertEqual(stop.returncode, 0, stop.stderr)
                # Even before the parent reaps the exited children (zombies in /proc), status must report inactive.
                self.assertNotEqual(self.run_ssh(shell, 'status').returncode, 0)
                self.assertEqual(p_db.wait(timeout=2), -signal.SIGTERM)
                self.assertEqual(p_sshd.wait(timeout=2), -signal.SIGTERM)

            with self.subTest(shell=shell, mode='sigkill-fallback'):
                for entry in self.proc_dir.iterdir():
                    entry.unlink()
                ready = self.root / f'stubborn-{shell[0]}.ready'
                code = (
                    'import pathlib, signal, time\n'
                    'signal.signal(signal.SIGTERM, signal.SIG_IGN)\n'
                    f'pathlib.Path({str(ready)!r}).write_text("ready")\n'
                    'while True: time.sleep(1)\n'
                )
                stubborn = self.spawn_real('dropbear', code=code, ready_file=ready)
                stop = self.run_ssh(shell, 'stop')
                self.assertEqual(stop.returncode, 0, stop.stderr)
                self.assertEqual(stubborn.wait(timeout=2), -signal.SIGKILL)
                self.assertNotEqual(self.run_ssh(shell, 'status').returncode, 0)

    def test_start_clears_foreign_daemon_holding_port_and_manages_own_lifecycle(self):
        for shell in SHELLS:
            with self.subTest(shell=shell):
                for entry in self.proc_dir.iterdir():
                    entry.unlink()
                shutil.rmtree(self.run_dir / 'ssh', ignore_errors=True)
                self.port = free_port()
                ready = self.root / f'foreign-port-{shell[0]}.ready'
                code = (
                    'import pathlib, socket, time\n'
                    's = socket.socket(socket.AF_INET, socket.SOCK_STREAM)\n'
                    f's.bind(("127.0.0.1", {self.port}))\n'
                    's.listen(2)\n'
                    f'pathlib.Path({str(ready)!r}).write_text("listening")\n'
                    'while True: time.sleep(1)\n'
                )
                foreign = self.spawn_real('dropbear', code=code, ready_file=ready)
                self.assertTrue(tcp_open(self.port), 'foreign dropbear must hold the test port first')

                session_pidfile = self.root / f'session-{shell[0]}.pid'
                extra = {
                    'FAKE_DROPBEAR_SPAWN_SESSION': '1',
                    'FAKE_DROPBEAR_SESSION_PIDFILE': str(session_pidfile),
                }
                start = self.run_ssh(shell, 'start', extra_env=extra)
                self.assertEqual(start.returncode, 0, f'start failed: {start.stderr}')
                self.assertEqual(foreign.wait(timeout=2), -signal.SIGTERM, 'foreign dropbear must be stopped before own start')
                self.assertTrue(tcp_open(self.port), 'own dropbear must now own the test port')

                own_pid = int((self.run_dir / 'ssh/dropbear.pid').read_text().strip())
                self.assertTrue(wait_for(session_pidfile.exists, timeout=3.0))
                session_pid = int(session_pidfile.read_text().strip())
                os.symlink(f'/proc/{own_pid}', self.proc_dir / str(own_pid))
                os.symlink(f'/proc/{session_pid}', self.proc_dir / str(session_pid))

                # Starting again while already alive must keep our own listener untouched.
                start2 = self.run_ssh(shell, 'start', extra_env=extra)
                self.assertEqual(start2.returncode, 0, start2.stderr)
                self.assertEqual(int((self.run_dir / 'ssh/dropbear.pid').read_text().strip()), own_pid)
                self.assertEqual(self.run_ssh(shell, 'status').returncode, 0)

                stop = self.run_ssh(shell, 'stop')
                self.assertEqual(stop.returncode, 0, stop.stderr)
                self.assertNotEqual(self.run_ssh(shell, 'status').returncode, 0)
                self.assertFalse((self.run_dir / 'ssh/dropbear.pid').exists())
                self.assertFalse((self.run_dir / 'ssh/keys.pid').exists())
                self.assertTrue(wait_for(lambda: not tcp_open(self.port), timeout=3.0))
                self.assertTrue(wait_for(lambda: not self._pid_running(session_pid), timeout=3.0))

    @staticmethod
    def _pid_running(pid):
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return False
        except PermissionError:
            return True
        stat = Path(f'/proc/{pid}/stat')
        if stat.exists():
            rest = stat.read_text().rsplit(') ', 1)[-1]
            if rest.startswith(('Z', 'X', 'x')):
                return False
        return True

    def _build_fake_card(self, card_dir):
        app = card_dir / 'pocket-ui/app'
        for sub in ('bin', 'lib', 'cores', 'msg', 'hwroot/usr/bin'):
            (app / sub).mkdir(parents=True, exist_ok=True)
        (card_dir / 'pocket-ui/logs').mkdir(parents=True, exist_ok=True)
        (card_dir / 'pocket-ui/storage/.config/pocket-ui/remote').mkdir(parents=True, exist_ok=True)
        shutil.copy2(START_SH, app / 'start.sh')
        (app / 'start.sh').chmod(0o755)
        for helper in HWBIN.iterdir():
            dst = app / 'hwroot/usr/bin' / helper.name
            shutil.copy2(helper, dst)
            dst.chmod(0o755)
        for core in CORE_NAMES:
            (app / f'cores/{core}_libretro.so').write_bytes(b'')
        for lib in ('libwayland-client.so.0', 'libffi.so.8'):
            (app / 'lib' / lib).write_bytes(b'')
        (app / 'msg/starting.png').write_bytes(b'png')
        (app / 'es_systems.cfg').write_text('<systemList/>\n')
        (app / 'asoundrc').write_text('')
        (app / 'VERSION').write_text('test\n')
        (app / 'RELEASE').write_text('1\n')
        self._make_fake_dropbear(app / 'bin/dropbearmulti')
        (app / 'bin/pocket-core').write_text('#!/bin/sh\nexit 0\n')
        (app / 'bin/brick-hw').write_text('#!/bin/sh\n[ "$1" = watch ] && exec sleep 60\nexit 0\n')
        (app / 'bin/pocket-fb').write_text(
            '#!/usr/bin/env python3\n'
            'import socket, sys, time\n'
            'if sys.argv[1] in ("--picture", "--message"):\n'
            '    sys.exit(0)\n'
            'wl = sys.argv[sys.argv.index("--wayland") + 1]\n'
            'ipc = sys.argv[sys.argv.index("--ipc") + 1]\n'
            'socks = []\n'
            'for p in (wl, ipc):\n'
            '    s = socket.socket(socket.AF_UNIX); s.bind(p); s.listen(1); socks.append(s)\n'
            'time.sleep(60)\n'
        )
        # Exit 75 triggers start.sh's clean update-restart exit after section 5 ran and pocket-ui started.
        (app / 'bin/pocket-ui').write_text(
            '#!/bin/sh\n'
            '[ "$1" = --version ] && { echo "pocket-ui test"; exit 0; }\n'
            '[ -n "${POCKETUI_FRAME_FILE:-}" ] && : >"$POCKETUI_FRAME_FILE"\n'
            'exit 75\n'
        )
        for tool in ('pocket-core', 'brick-hw', 'pocket-fb', 'pocket-ui'):
            (app / 'bin' / tool).chmod(0o755)
        return app

    def _run_start_sh(self, shell, card_dir, run_dir, proc_dir, port):
        fw = self.root / 'fw'
        bat = self.root / 'bat'
        rfk = self.root / 'rfk'
        fbsys = self.root / 'fbsys'
        dt = self.root / 'dt'
        storage = self.root / 'storage'
        for d in (fw / 'lib', bat, rfk, fbsys, dt, storage):
            d.mkdir(parents=True, exist_ok=True)
        (bat / 'capacity').write_text('80\n')
        (bat / 'status').write_text('Discharging\n')
        (fbsys / 'virtual_size').write_text('1024,1536\n')
        no_pidof = self.root / 'no-pidof'
        no_pidof.write_text('#!/bin/sh\nexit 1\n')
        no_pidof.chmod(0o755)
        amixer = self.root / 'amixer'
        amixer.write_text('#!/bin/sh\nexit 0\n')
        amixer.chmod(0o755)
        env = dict(
            os.environ,
            BRICK_CARD=str(card_dir),
            BRICK_RUN=str(run_dir),
            BRICK_FIRMWARE=str(fw),
            BRICK_STORAGE=str(storage),
            BRICK_BATTERY=str(bat),
            BRICK_RFKILL=str(rfk),
            BRICK_FB=str(self.root / 'fb'),
            BRICK_FBSYS=str(fbsys),
            BRICK_MODEL_FILE=str(self.root / 'no-model'),
            BRICK_DT=str(dt),
            BRICK_CPUINFO=str(self.root / 'no-cpuinfo'),
            BRICK_I2C3=str(self.root / 'no-i2c3'),
            BRICK_AMIXER=str(amixer),
            BRICK_SPEAKER=str(self.root / 'no-speaker'),
            BRICK_PRINTK=str(self.root / 'no-printk'),
            BRICK_PIDOF=str(no_pidof),
            BRICK_KILLALL='true',
            BRICK_NTPD='/bin/false',
            BRICK_NTP_DELAY='0',
            BRICK_NO_MOUNT='1',
            BRICK_NO_POWEROFF='1',
            BRICK_SHOW_FOR='1',
            POCKET_BRICK_GL='0',
            BRICK_SSH_PROC=str(proc_dir),
            BRICK_SSH_PORT=str(port),
            BRICK_SSH_STOP_WAIT='1',
            BRICK_SSH_KEYS_EVERY='60',
        )
        out_path = run_dir / 'start-sh.out'
        with open(out_path, 'w') as out_fh:
            res = subprocess.run(
                [*shell, str(card_dir / 'pocket-ui/app/start.sh'), 'stock-firmware'],
                env=env,
                stdout=out_fh,
                stderr=subprocess.STDOUT,
                timeout=15,
            )
        res.stderr = out_path.read_text() + '\n' + ((card_dir / 'pocket-ui/logs/boot.log').read_text() if (card_dir / 'pocket-ui/logs/boot.log').exists() else '')
        return res

    def test_start_sh_boot_guard_respects_dev_and_active_session(self):
        for shell in SHELLS:
            # 1. Regular user card: stock dropbear running at boot is stopped cleanly.
            with self.subTest(shell=shell, case='regular-card-stops-stock-ssh'):
                for entry in self.proc_dir.iterdir():
                    entry.unlink()
                card = self.root / f'card-reg-{shell[0]}'
                run_dir = self.root / f'run-reg-{shell[0]}'
                run_dir.mkdir(parents=True, exist_ok=True)
                self._build_fake_card(card)
                stock = self.spawn_real('dropbear')
                res = self._run_start_sh(shell, card, run_dir, self.proc_dir, free_port())
                self.assertEqual(res.returncode, 75, res.stderr)
                self.assertEqual(stock.wait(timeout=2), -signal.SIGTERM, 'regular boot must stop stock dropbear')

            # 2. Regular card with active pocket-ui SSH session across an OTA restart: untouched.
            with self.subTest(shell=shell, case='active-session-marker-untouched'):
                for entry in self.proc_dir.iterdir():
                    entry.unlink()
                card = self.root / f'card-ota-{shell[0]}'
                run_dir = self.root / f'run-ota-{shell[0]}'
                run_dir.mkdir(parents=True, exist_ok=True)
                self._build_fake_card(card)
                port = free_port()
                env = dict(
                    os.environ,
                    BRICK_APP=str(card / 'pocket-ui/app'),
                    BRICK_DATA=str(card / 'pocket-ui'),
                    BRICK_RUN=str(run_dir),
                    BRICK_STATE=str(card / 'pocket-ui/storage/.config/pocket-ui'),
                    BRICK_SSH_PORT=str(port),
                    BRICK_SSH_PROC=str(self.proc_dir),
                    BRICK_SSH_KEYS_EVERY='60',
                )
                subprocess.run([*shell, str(card / 'pocket-ui/app/hwroot/usr/bin/brick-ssh'), 'start'], env=env, check=True, timeout=10)
                own_pid = int((run_dir / 'ssh/dropbear.pid').read_text().strip())
                (run_dir / 'pocket-ui-ssh-on').write_text('')
                try:
                    res = self._run_start_sh(shell, card, run_dir, self.proc_dir, port)
                    self.assertEqual(res.returncode, 75, res.stderr)
                    self.assertTrue(self._pid_running(own_pid), 'active pocket-ui SSH session must stay alive across restart')
                finally:
                    subprocess.run([*shell, str(card / 'pocket-ui/app/hwroot/usr/bin/brick-ssh'), 'stop'], env=env, timeout=10)

            # 3. Developer card (dev-ssh): replaces stock dropbear with our hardened dropbear and keeps existing own session.
            with self.subTest(shell=shell, case='dev-ssh-handover-and-preserve'):
                for entry in self.proc_dir.iterdir():
                    entry.unlink()
                card = self.root / f'card-dev-{shell[0]}'
                run_dir = self.root / f'run-dev-{shell[0]}'
                run_dir.mkdir(parents=True, exist_ok=True)
                self._build_fake_card(card)
                state = card / 'pocket-ui/storage/.config/pocket-ui'
                (state / 'dev-ssh').write_text('')
                port = free_port()
                ready = self.root / f'dev-stock-{shell[0]}.ready'
                code = (
                    'import pathlib, socket, time\n'
                    's = socket.socket(socket.AF_INET, socket.SOCK_STREAM)\n'
                    f's.bind(("127.0.0.1", {port}))\n'
                    's.listen(2)\n'
                    f'pathlib.Path({str(ready)!r}).write_text("listening")\n'
                    'while True: time.sleep(1)\n'
                )
                stock = self.spawn_real('dropbear', code=code, ready_file=ready)
                env = dict(
                    os.environ,
                    BRICK_APP=str(card / 'pocket-ui/app'),
                    BRICK_DATA=str(card / 'pocket-ui'),
                    BRICK_RUN=str(run_dir),
                    BRICK_STATE=str(state),
                    BRICK_SSH_PORT=str(port),
                    BRICK_SSH_PROC=str(self.proc_dir),
                    BRICK_SSH_KEYS_EVERY='60',
                )
                try:
                    res = self._run_start_sh(shell, card, run_dir, self.proc_dir, port)
                    self.assertEqual(res.returncode, 75, res.stderr)
                    self.assertTrue(wait_for(lambda: stock.poll() is not None, timeout=5.0), 'dev-ssh boot must replace stock dropbear')
                    self.assertTrue(wait_for(lambda: (run_dir / 'ssh/dropbear.pid').exists(), timeout=5.0), 'dev-ssh boot must start own dropbear')
                    own_pid = int((run_dir / 'ssh/dropbear.pid').read_text().strip())
                    self.assertTrue(wait_for(lambda: tcp_open(port), timeout=5.0))
                    # Second boot (e.g. OTA restart) with dev-ssh keeps the same own dropbear PID alive.
                    res2 = self._run_start_sh(shell, card, run_dir, self.proc_dir, port)
                    self.assertEqual(res2.returncode, 75, res2.stderr)
                    self.assertTrue(self._pid_running(own_pid), 'dev-ssh restart must keep own dropbear PID untouched')
                    self.assertEqual(int((run_dir / 'ssh/dropbear.pid').read_text().strip()), own_pid)
                finally:
                    subprocess.run([*shell, str(card / 'pocket-ui/app/hwroot/usr/bin/brick-ssh'), 'stop'], env=env, timeout=10)


if __name__ == '__main__':
    unittest.main()
