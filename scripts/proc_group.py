"""Programs a test starts, ended together with everything they started, however the test ends.

A process group alone is not enough: a program may give its helpers a session of their own, and a leader that has ended
leaves its children behind. So `spawn_group` also marks the environment of what it starts. Children inherit the mark,
and at the end every process that carries it is stopped, in whatever group it runs. Linux only (/proc).
"""
import contextlib
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import threading
import time
import uuid

MARK = "POCKETUI_TEST_SPAWN"
# Serializes executable script writes against fork() so a child process cannot inherit an open
# writable descriptor and trigger ETXTBSY when execve() runs right after close() and rename().
SPAWN_LOCK = threading.Lock()


def write_script(path, text: str) -> Path:
    """Write an executable script to a temp file, close it, mark it executable, and rename it into place."""
    target = Path(path)
    with SPAWN_LOCK:
        fd, tmp = tempfile.mkstemp(dir=target.parent, prefix=".script.")
        f = None
        try:
            f = os.fdopen(fd, "w")
            f.write(text)
            f.close()
            os.chmod(tmp, 0o755)
            os.replace(tmp, target)
        except BaseException:
            if f is None:
                with contextlib.suppress(OSError):
                    os.close(fd)
            else:
                with contextlib.suppress(OSError):
                    f.close()
            with contextlib.suppress(OSError):
                os.unlink(tmp)
            raise
    return target


def stat_fields(pid) -> list:
    """What /proc/<pid>/stat says behind the program's name, the state first; [] when the process is gone. The name may
    hold anything, also ") Z ", so the fields count from the last ")"."""
    try:
        with open(f"/proc/{int(pid)}/stat", "rb") as f:
            return f.read().rpartition(b") ")[2].decode("ascii").split()
    except (FileNotFoundError, ProcessLookupError):
        return []


def is_running(pid) -> bool:
    """Whether the process still runs; one that has ended and waits for its parent does not."""
    fields = stat_fields(pid)
    return bool(fields) and fields[0] not in ("Z", "X", "x")


def marked(mark: str) -> list:
    """The running processes that carry this mark (a zombie shows no environment any more)."""
    want, found = f"{MARK}={mark}".encode(), []
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            with open(f"/proc/{pid}/environ", "rb") as f:
                if want in f.read().split(b"\0"):
                    found.append(int(pid))
        except OSError:
            continue
    return found


def end_all(find, secs: float = 5.0) -> None:
    """SIGKILL for every pid `find()` names, asked again until it names none: one may start another meanwhile."""
    end = time.monotonic() + secs
    while pids := find():
        if time.monotonic() > end:
            raise AssertionError(f"still running after SIGKILL: {pids}")
        for pid in pids:
            with contextlib.suppress(ProcessLookupError):
                os.kill(pid, signal.SIGKILL)
        time.sleep(0.01)


def _signal_group(proc: subprocess.Popen, sig: int) -> None:
    with contextlib.suppress(ProcessLookupError):
        os.killpg(proc.pid, sig)


@contextlib.contextmanager
def spawn_group(cmd, *, env=None, grace: float = 1.5, **kwargs):
    """`subprocess.Popen` in a group of its own. At the end of the block, also after an exception, whatever still runs
    gets SIGTERM and `grace` seconds, then SIGKILL, helpers in sessions of their own included."""
    mark = uuid.uuid4().hex
    with SPAWN_LOCK:
        proc = subprocess.Popen(cmd, env=dict(os.environ if env is None else env, **{MARK: mark}), start_new_session=True, **kwargs)
    try:
        yield proc
    finally:
        try:
            if proc.poll() is None:
                _signal_group(proc, signal.SIGTERM)
                with contextlib.suppress(subprocess.TimeoutExpired):
                    proc.wait(timeout=grace)
            _signal_group(proc, signal.SIGKILL)
        finally:
            try:
                end_all(lambda: marked(mark))
            finally:
                for pipe in (proc.stdin, proc.stdout, proc.stderr):
                    if pipe is not None:
                        with contextlib.suppress(OSError):
                            pipe.close()
                proc.wait(timeout=5)
