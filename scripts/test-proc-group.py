#!/usr/bin/env python3
"""scripts/proc_group.py: nothing a test started runs on after it, whichever way the test ends."""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from proc_group import end_all, is_running, spawn_group, stat_fields, write_script


class Stop(Exception):
    pass


class ProcGroup(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="proc-group-")
        self.addCleanup(tmp.cleanup)
        self.d = Path(tmp.name)
        self.left = []
        self.addCleanup(lambda: end_all(lambda: [p for p in self.left if is_running(p)]))

    def pid(self, name):
        """The pid a stand-in wrote to this file; ended after the test in any case."""
        until = time.monotonic() + 10
        while not ((self.d / name).exists() and (self.d / name).read_text().endswith("\n")):
            self.assertLess(time.monotonic(), until, f"{name} never came")
            time.sleep(0.01)
        self.left.append(int((self.d / name).read_text()))
        return self.left[-1]

    def sh(self, body, **kwargs):
        return spawn_group(["/bin/sh", "-c", body], cwd=self.d, **kwargs)

    def test_a_child_does_not_outlive_a_leader_that_ended_by_itself(self):
        with self.sh("sleep 60 & echo $! >child") as p:
            child = self.pid("child")
            self.assertEqual(p.wait(timeout=5), 0)
            self.assertTrue(is_running(child))
        self.assertFalse(is_running(child))

    def test_an_exception_ends_the_whole_group_and_stays_the_one_reported(self):
        with self.assertRaises(Stop):
            with self.sh("sleep 60 & echo $! >child; wait", stdout=subprocess.PIPE) as p:
                child = self.pid("child")
                raise Stop
        self.assertIsNotNone(p.returncode)
        self.assertTrue(p.stdout.closed)
        self.assertFalse(is_running(child))

    def test_a_group_that_ignores_term_is_killed(self):
        with self.assertRaises(Stop):
            with self.sh("trap '' TERM; sleep 60 & echo $! >child; wait", grace=0.2) as p:
                child = self.pid("child")
                raise Stop
        self.assertEqual(p.returncode, -signal.SIGKILL)
        self.assertFalse(is_running(child))

    def test_a_helper_in_its_own_session_that_ignores_term_is_killed(self):
        with self.assertRaises(Stop):
            with self.sh("setsid sh -c 'trap \"\" TERM; echo $$ >helper; while :; do sleep 0.05; done' & wait", grace=0.2) as p:
                helper = self.pid("helper")
                self.assertNotEqual(os.getpgid(helper), p.pid)
                raise Stop
        self.assertFalse(is_running(helper))

    def test_a_zombie_is_not_running_and_a_name_that_looks_like_one_is(self):
        for name in ("a) Z b", "a) X b", "a\n) Z b", "(a) b"):
            with self.subTest(name=name):
                program = write_script(self.d / name, "#!/bin/sh\nread _\n")
                with spawn_group([str(program)], stdin=subprocess.PIPE) as p:
                    until = time.monotonic() + 5
                    while Path(f"/proc/{p.pid}/comm").read_text() != name + "\n" and time.monotonic() < until:
                        time.sleep(0.01)
                    self.assertEqual(Path(f"/proc/{p.pid}/comm").read_text(), name + "\n")
                    self.assertTrue(is_running(p.pid))
                    p.stdin.close()
                    until = time.monotonic() + 5
                    while stat_fields(p.pid)[0] != "Z" and time.monotonic() < until:
                        time.sleep(0.01)
                    self.assertEqual(stat_fields(p.pid)[0], "Z")
                    self.assertFalse(is_running(p.pid))
                self.assertFalse(is_running(p.pid))

    def test_concurrent_script_writes_and_spawns_never_hit_text_file_busy(self):
        body = "#!/bin/sh\n" + ("# " + "x" * 100 + "\n") * 4000 + "exit 0\n"

        def run_one(index):
            program = write_script(self.d / f"script-{index}", body)
            with spawn_group([str(program)], grace=0.2) as p:
                self.assertEqual(p.wait(timeout=10), 0)

        with ThreadPoolExecutor(8) as pool:
            for future in [pool.submit(run_one, i) for i in range(60)]:
                future.result()


if __name__ == "__main__":
    unittest.main()
