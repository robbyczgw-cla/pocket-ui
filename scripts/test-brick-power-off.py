#!/usr/bin/env python3
"""brick-power-off with real processes, under dash and BusyBox ash: a game that still runs gets its time to save, whatever its
process is called, and only a mark the game itself wrote earns it more than that."""
from pathlib import Path
import contextlib
from concurrent.futures import ThreadPoolExecutor
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from proc_group import SPAWN_LOCK, is_running, spawn_group, stat_fields, write_script

SCRIPT = Path(__file__).resolve().parents[1] / "deploy/brick/hwroot/usr/bin/brick-power-off"
SHELLS = [[s] for s in ("dash",) if shutil.which(s)] or [["sh"]]
if shutil.which("busybox"):
    SHELLS.append(["busybox", "ash"])
# The kernel shows a script under its file name. Each of these holds something a careless look at /proc/<pid>/stat trips over.
NAMES = ("pocket-core", "a) Z b", "a) X b", "a b) (c", "a\n) Z b")

SAVES = "trap 'sleep 0.3; echo saved >>\"$LOG\"; exit 0' TERM\n"
# Writes its mark and needs longer than the plain wait for its save.
SAVES_SLOWLY = "trap 'cat mark.want >mark; sleep 2.5; echo saved >>\"$LOG\"; exit 0' TERM\n"
# Never ends. It says so 2.5 s after TERM (the plain wait here is 1 s, the save limit 5 s) and again long after the limit.
HANGS = "trap 'n=0; while :; do sleep 0.1; n=$((n + 1)); [ $n != 25 ] || echo late >>\"$LOG\"; [ $n != 200 ] || echo endless >>\"$LOG\"; done' TERM\n"


class Case:
    """One game and one power off in a folder of their own."""

    def __init__(self, top, shell):
        self.d, self.shell = Path(tempfile.mkdtemp(dir=top)), shell
        self.log = self.d / "log"
        write_script(self.d / "systemctl", '#!/bin/sh\necho "$*" >>"$LOG"\n')
        self.env = dict(os.environ, LOG=str(self.log), BRICK_GAME_PIDFILE=str(self.d / "pid"), BRICK_QUIT_WAIT="1",
                        BRICK_SAVE_LIMIT="5", BRICK_SAVING_FILE=str(self.d / "mark"), BRICK_POWER_LOG=str(self.log),
                        BRICK_SYSTEMCTL=str(self.d / "systemctl"))

    @contextlib.contextmanager
    def game(self, body, name="pocket-core"):
        program = write_script(self.d / name, "#!/bin/sh\n" + body + "echo up >up\nwhile :; do sleep 0.1; done\n")
        with spawn_group([str(program)], cwd=self.d, env=self.env, grace=0.1) as p:
            until = time.monotonic() + 10
            while not (self.d / "up").exists():
                assert time.monotonic() < until, "the game never came up"
                time.sleep(0.01)
            assert Path(f"/proc/{p.pid}/comm").read_text() == name + "\n"
            (self.d / "pid").write_text(f"{p.pid}\n")
            yield p

    def power_off(self):
        """What the game and the stand-in systemctl said, in order, and the script's own lines."""
        cmd = [*self.shell, str(SCRIPT)]
        with SPAWN_LOCK:
            proc = subprocess.Popen(cmd, env=self.env)
        try:
            rc = proc.wait(timeout=60)
        except BaseException:
            proc.kill()
            proc.wait()
            raise
        if rc != 0:
            raise subprocess.CalledProcessError(rc, cmd)
        lines = self.log.read_text().splitlines()
        return [x for x in lines if "power-off:" not in x], "\n".join(x for x in lines if "power-off:" in x)


class PowerOff(unittest.TestCase):
    def each(self, check, *values):
        """`check(case, value)` for every shell and value. Side by side, as they mostly wait."""
        with tempfile.TemporaryDirectory(prefix="brick-off-") as top, ThreadPoolExecutor(8) as pool:
            cases = [(shell, value, Case(top, shell)) for shell in SHELLS for value in values]
            runs = [(shell, value, pool.submit(check, case, value)) for shell, value, case in cases]
            for shell, value, run in runs:
                with self.subTest(shell=shell[-1], case=getattr(value, "__name__", value)):
                    run.result()

    def test_a_running_game_saves_first_whatever_its_name(self):
        def check(case, name):
            with case.game(SAVES, name) as p:
                said, log = case.power_off()
                self.assertEqual(said, ["saved", "poweroff"], log)
                self.assertNotIn("SIGKILL", log)
                self.assertFalse(is_running(p.pid))
        self.each(check, *NAMES)

    def test_a_marked_save_gets_its_time_whatever_the_name(self):
        def check(case, name):
            with case.game(SAVES_SLOWLY, name) as p:
                (case.d / "mark.want").write_text(f"{p.pid} {stat_fields(p.pid)[19]}")
                said, log = case.power_off()
                self.assertEqual(said, ["saved", "poweroff"], log)
                self.assertNotIn("SIGKILL", log)
        self.each(check, *NAMES)

    def test_a_game_that_has_ended_is_not_waited_for(self):
        def check(case, name):
            # Ended and never collected by its parent, which hangs.
            with case.game("trap 'exit 0' TERM\n", name) as p:
                (case.d / "mark").write_text(f"{p.pid} {stat_fields(p.pid)[19]}\n")
                os.kill(p.pid, signal.SIGTERM)
                until = time.monotonic() + 5
                while stat_fields(p.pid)[0] != "Z" and time.monotonic() < until:
                    time.sleep(0.01)
                self.assertEqual(stat_fields(p.pid)[0], "Z")
                said, log = case.power_off()
                self.assertEqual(said, ["poweroff"], log)
                self.assertIn("no game running", log)
        self.each(check, "pocket-core", "a) S b")

    def test_only_the_games_own_mark_earns_more_time(self):
        """The hanging game speaks up between the plain wait and the save limit: heard with a valid mark, never without."""
        def valid(mark, pid, start):
            mark.write_text(f"{pid} {start}\n")

        def no_newline(mark, pid, start):
            mark.write_text(f"{pid} {start}")

        def no_mark(mark, pid, start):
            pass

        def other_start(mark, pid, start):
            mark.write_text(f"{pid} {start + 1}\n")

        def no_start(mark, pid, start):
            mark.write_text(f"{pid}\n")

        def other_process(mark, pid, start):
            mark.write_text(f"{os.getpid()} {stat_fields(os.getpid())[19]}\n")

        def ended_process(mark, pid, start):
            mark.write_text(f"999999999 {start}\n")

        def symlink(mark, pid, start):
            (mark.parent / "elsewhere").write_text(f"{pid} {start}\n")
            mark.symlink_to("elsewhere")

        def check(case, mark):
            with case.game(HANGS) as p:
                mark(case.d / "mark", p.pid, int(stat_fields(p.pid)[19]))
                said, log = case.power_off()
                self.assertEqual(said, ["late", "poweroff"] if mark in (valid, no_newline) else ["poweroff"], log)
                self.assertIn("SIGKILL", log)
                self.assertFalse(is_running(p.pid))
        self.each(check, valid, no_newline, no_mark, other_start, no_start, other_process, ended_process, symlink)


if __name__ == "__main__":
    unittest.main()
