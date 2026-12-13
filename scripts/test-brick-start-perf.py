#!/usr/bin/env python3
"""Host-only TrimUI Brick start.sh startup and unmount regression tests; synthetic roots, no hardware."""
import os
from pathlib import Path
import signal
import socket
import subprocess
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parent.parent


class BrickStartPerf(unittest.TestCase):
    def test_undo_mounts_unmounts_every_mounted_cover_system(self):
        text = (ROOT / "deploy/brick/start.sh").read_text()
        start = text.index("COVER_SYSTEMS=")
        end = text.index("\nmkdir -p", start)
        header = text[start:end]

        for shell in (["dash"], ["busybox", "ash"]):
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root = Path(d)
                log = root / "umount.log"
                script = (
                    header
                    + f'\nSTORAGE="{root}/storage"\n'
                    + f'umount() {{ echo "$2" >>"{log}"; }}\n'
                    + "undo_mounts\n"
                    + 'echo "LIST:$COVER_SYSTEMS"\n'
                )
                out = subprocess.check_output(shell + ["-c", script], text=True)
                systems = [s for s in out.strip().split("LIST:", 1)[1].split() if s]
                self.assertGreaterEqual(len(systems), 40, "expected all 40 Brick cover systems")
                unmounted = [line.strip() for line in log.read_text().splitlines() if line.strip()]
                for sys_id in systems:
                    target = f"{root}/storage/.config/pocket-ui/covers/{sys_id}"
                    self.assertIn(target, unmounted, f"{shell}: undo_mounts leaked bind mount for {sys_id}")
                for tail in ["cores", "roms/savestates", "roms"]:
                    self.assertIn(f"{root}/storage/{tail}", unmounted)
                self.assertIn(f"{root}/storage", unmounted)

    def test_wait_for_bridge_aborts_immediately_when_bridge_exits(self):
        text = (ROOT / "deploy/brick/start.sh").read_text()
        start = text.index("wait_for_bridge() {")
        end = text.index("\nfast=0;", start)
        fn_def = text[start:end]

        for shell in (["dash"], ["busybox", "ash"]):
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                wl = Path(d) / "wayland-0"
                ipc = Path(d) / "sway.sock"
                # Bridge process dies right away: wait_for_bridge must return promptly instead of waiting 5 s.
                script = (
                    fn_def
                    + f'\nWL="{wl}"\nIPC="{ipc}"\n'
                    + "sh -c 'exit 1' &\n"
                    + "FBPID=$!\n"
                    + "wait_for_bridge\n"
                )
                t0 = time.monotonic()
                subprocess.run(shell + ["-c", script], check=True, timeout=5)
                elapsed = time.monotonic() - t0
                self.assertLess(elapsed, 0.5, f"{shell}: dead bridge stalled startup for {elapsed:.2f} s")

                # Live bridge that creates both sockets: wait_for_bridge returns quickly once ready.
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s1, socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s2:
                    s1.bind(str(wl))
                    s2.bind(str(ipc))
                    script_ok = (
                        fn_def
                        + f'\nWL="{wl}"\nIPC="{ipc}"\n'
                        + "sleep 2 &\n"
                        + "FBPID=$!\n"
                        + "wait_for_bridge\n"
                        + "kill $FBPID 2>/dev/null || true\n"
                    )
                    t1 = time.monotonic()
                    subprocess.run(shell + ["-c", script_ok], check=True, timeout=5)
                    self.assertLess(time.monotonic() - t1, 0.5)

    def test_board_skips_mainui_scan_when_small_identity_file_matches_pro(self):
        text = (ROOT / "deploy/brick/start.sh").read_text()
        start = text.index("board() {")
        functions = text[start:text.index("\nBOARD=", start)]

        for shell in (["dash"], ["busybox", "ash"]):
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root = Path(d)
                (root / "bin").mkdir()
                (root / "virtual_size").write_text("1024,16384")
                (root / "model").write_text("TG4040\n")
                (root / "compatible").write_text("")
                # Make MainUI a named FIFO with no writer: if board() tried to read it before checking
                # /etc/model, it would hang and hit the timeout!
                fifo = root / "bin/MainUI"
                os.mkfifo(fifo)
                env = dict(
                    os.environ,
                    FBSYS=d,
                    FW=d,
                    BRICK_MODEL_FILE=str(root / "model"),
                    BRICK_DT=d,
                    BRICK_CPUINFO=str(root / "missing"),
                    BRICK_I2C3=str(root / "i2c-3"),
                )
                proc = subprocess.Popen(
                    shell + ["-c", functions + "\nboard"],
                    env=env,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    text=True,
                    start_new_session=True,
                )
                try:
                    out, err = proc.communicate(timeout=1.0)
                except subprocess.TimeoutExpired:
                    os.killpg(proc.pid, signal.SIGKILL)
                    proc.communicate()
                    self.fail(f"{shell}: board() blocked opening MainUI instead of short-circuiting on /etc/model")
                self.assertEqual(proc.returncode, 0, err)
                self.assertEqual(out.strip(), "brickpro")


if __name__ == "__main__":
    unittest.main()
