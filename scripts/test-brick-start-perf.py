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
    def test_boot_overlaps_helpers_but_joins_before_slider_and_ui(self):
        text = (ROOT / "deploy/brick/start.sh").read_text()
        services = text[text.index("export BRICK_STATE="):text.index("# --- 6.")]
        join = text[text.index("RUNS=0;"):text.index("# Ends the bridge")]
        for shell in (["dash"], ["busybox", "ash"]):
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root = Path(d)
                helpers = root / "hwroot/usr/bin"
                helpers.mkdir(parents=True)
                (root / "bin").mkdir()
                # A rendezvous rather than a boot-time budget. Neither helper
                # may finish before the other starts, even on a busy machine.
                for name, peer in [("volume", "brick-ssh"), ("brick-ssh", "volume")]:
                    helper = helpers / name
                    helper.write_text(f"""#!/bin/sh
echo "$1" >"$BRICK_STATE/{name}.started"
i=0
while [ ! -f "$BRICK_STATE/{peer}.started" ]; do
  i=$((i + 1)); [ "$i" -lt 100 ] || exit 1
  sleep 0.01
done
sleep 0.1
: >"$BRICK_STATE/{name}.done"
""")
                    helper.chmod(0o755)
                slider = root / "bin/brick-hw"
                slider.write_text('#!/bin/sh\n[ "$1" = slider-watch ] && [ -f "$BRICK_STATE/volume.done" ] && : >"$BRICK_STATE/slider"\n')
                slider.chmod(0o755)
                script = f'P="{root}"; HW=$P/hwroot; RUN=$P; D=$P; STATE=$P; LOG=$P/log; BOARD=brick\n'
                script += services + join + """
[ -e "$STATE/volume.done" ] && [ -e "$STATE/brick-ssh.done" ] && : >"$STATE/ui"
wait
"""
                subprocess.run(shell + ["-c", script], env=dict(os.environ, BRICK_NTP_DELAY="0"), check=True, timeout=5)
                for name, action in [("volume", "restore"), ("brick-ssh", "stop")]:
                    self.assertEqual((root / (name + ".started")).read_text().strip(), action)
                self.assertTrue((root / "ui").exists(), "both helpers must overlap and finish before UI")
                self.assertTrue((root / "slider").exists(), "only watch after restore")

    def test_frame_starts_wifi_once_without_touching_live_or_disabled_networks(self):
        text = (ROOT / "deploy/brick/start.sh").read_text()
        watch = text[text.index("watch_ui() {"):text.index("run_ui() {")]
        for shell in (["dash"], ["busybox", "ash"]):
            for case in ("cold", "off", "live", "black"):
                with self.subTest(shell=shell, case=case), tempfile.TemporaryDirectory() as d:
                    root = Path(d)
                    route = root / "route"
                    route.write_text("wlan0 00000000\n" if case == "live" else "")
                    mock = root / "probe"
                    mock.write_text('#!/bin/sh\necho "$*" >>"$BRICK_STATE/calls"\n')
                    mock.chmod(0o755)
                    env = dict(os.environ, BRICK_STATE=d, BRICK_PROC_ROUTE=str(route),
                               BRICK_RFKILL=d, BRICK_PIDOF="false", BRICK_NTPD=str(root / "no-ntpd"), BRICK_IFCONFIG=str(mock),
                               BRICK_WPA_INIT=str(mock), BRICK_UDHCPC=str(mock))
                    script = f"""STATE="{root}"; HW="{ROOT}/deploy/brick/hwroot"; LOG=$STATE/log
UI_PID_FILE=$STATE/pid; FRAME_FILE=$STATE/frame; echo $$ >"$UI_PID_FILE"
FIRST_FRAME_SECS=10; STABLE_SECS=3
""" + watch + """
sleep() {
  if [ "$i" = 1 ]; then
    [ ! -e "$STATE/calls" ] || exit 9
    [ "$0" != black ] || exit 0
    [ "$0" != off ] || : >"$STATE/wifi-off"
    : >"$FRAME_FILE"
  fi
}
watch_ui safe "$$"
wait
"""
                    subprocess.run(shell + ["-c", script, case], check=True, env=env, timeout=5)
                    calls = root / "calls"
                    if case == "cold":
                        self.assertTrue(calls.exists(), "first frame should start Wi-Fi")
                        self.assertEqual(calls.read_text().splitlines(), ["wlan0 up", "start", "-i wlan0 -b"])
                    else:
                        self.assertFalse(calls.exists(), case)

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

    def test_glibc_check_cache_hit_invalidation_and_failure(self):
        text = (ROOT / "deploy/brick/start.sh").read_text()
        start = text.index("file_stamp() {")
        end = text.index("\n# Our programs need", start)
        fn_def = text[start:end]

        for shell in (["dash"], ["busybox", "ash"]):
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root = Path(d)
                app = root / "app"
                (app / "bin").mkdir(parents=True)
                (app / "lib").mkdir()
                (root / "logs").mkdir()
                state = root / "state"
                state.mkdir()
                libc = root / "libc.so.6"
                libc.write_text("libc-2.33")
                (app / "RELEASE").write_text("0.12.1\n")
                calls = root / "version.calls"
                bin_ui = app / "bin/pocket-ui"
                bin_ui.write_text(
                    "#!/bin/sh\n"
                    f'echo called >>"{calls}"\n'
                    'echo "${FAKE_VERSION:-pocket-ui 0.12.1}"\n'
                    'exit "${FAKE_RC:-0}"\n'
                )
                bin_ui.chmod(0o755)

                def run_check(board="brick", fake_version=None, fake_rc=0):
                    env = dict(
                        os.environ,
                        D=str(root),
                        P=str(app),
                        FW=str(root / "fw"),
                        STATE=str(state),
                        LOG=str(root / "logs/boot.log"),
                        BOARD=board,
                        BRICK_LIBC=str(libc),
                        FAKE_RC=str(fake_rc),
                    )
                    if fake_version is not None:
                        env["FAKE_VERSION"] = fake_version
                    script = 'say() { echo "$*" >>"$LOG"; }\n' + fn_def + "\ncheck_glibc\n"
                    return subprocess.run(shell + ["-c", script], env=env, capture_output=True, text=True)

                # First boot: misses cache and executes pocket-ui --version.
                r1 = run_check()
                self.assertEqual(r1.returncode, 0, r1.stderr)
                self.assertEqual(len(calls.read_text().splitlines()), 1)
                self.assertTrue((state / "glibc-ok").is_file())

                # Second boot: identical stamp hits cache and skips pocket-ui --version.
                r2 = run_check()
                self.assertEqual(r2.returncode, 0, r2.stderr)
                self.assertEqual(len(calls.read_text().splitlines()), 1, f"{shell}: expected cache hit to skip --version")

                # New RELEASE invalidates cache.
                (app / "RELEASE").write_text("0.12.2\n")
                r3 = run_check()
                self.assertEqual(r3.returncode, 0, r3.stderr)
                self.assertEqual(len(calls.read_text().splitlines()), 2)

                # Binary size change invalidates cache.
                bin_ui.write_text(bin_ui.read_text() + "# extra\n")
                r4 = run_check()
                self.assertEqual(r4.returncode, 0, r4.stderr)
                self.assertEqual(len(calls.read_text().splitlines()), 3)

                # Board change invalidates cache.
                r5 = run_check(board="smartpro")
                self.assertEqual(r5.returncode, 0, r5.stderr)
                self.assertEqual(len(calls.read_text().splitlines()), 4)

                # Older firmware libc triggers GLIBC failure, clears cache and writes FIRMWARE-TOO-OLD.txt.
                libc.write_text("libc-2.29-old")
                r6 = run_check(board="smartpro", fake_version="pocket-ui: /lib/libc.so.6: version `GLIBC_2.33' not found")
                self.assertNotEqual(r6.returncode, 0)
                self.assertFalse((state / "glibc-ok").exists())
                self.assertTrue((root / "logs/FIRMWARE-TOO-OLD.txt").is_file())

    def test_cover_dirs_and_mounts_avoid_redundant_forks(self):
        text = (ROOT / "deploy/brick/start.sh").read_text()
        sys_start = text.index("COVER_SYSTEMS=")
        sys_end = text.index("\nundo_mounts() {", sys_start)
        fn_start = text.index("ensure_rom_dirs() {")
        fn_end = text.index('\nmkdir -p "$D/storage/roms"', fn_start)
        snippet = text[sys_start:sys_end] + "\n" + text[fn_start:fn_end]

        for shell in (["dash"], ["busybox", "ash"]):
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root = Path(d)
                card = root / "card"
                storage = root / "storage"
                (card / "Roms").mkdir(parents=True)
                (storage / ".config/pocket-ui/covers").mkdir(parents=True)
                mkdir_log = root / "mkdir.log"
                mount_log = root / "mount.log"
                mounts_file = root / "mounts"
                mounts_file.write_text("")

                # Wrap mkdir and mount as shell functions to count exact invocations.
                wrapper = (
                    snippet
                    + f'\nCARD="{card}"\nSTORAGE="{storage}"\nLOG="{root}/boot.log"\nBRICK_MOUNTS="{mounts_file}"\n'
                    + 'say() { echo "$*" >>"$LOG"; }\n'
                    + f'mkdir() {{ echo "mkdir $#" >>"{mkdir_log}"; command mkdir "$@"; }}\n'
                    + f'mount() {{ echo "$*" >>"{mount_log}"; }}\n'
                )

                # Fresh card: ensure_rom_dirs batches all 43 systems into 1 mkdir call.
                subprocess.run(shell + ["-c", wrapper + "\nensure_rom_dirs\n"], check=True)
                self.assertEqual(len(mkdir_log.read_text().splitlines()), 1)
                self.assertTrue((card / "Roms/gba").is_dir())
                self.assertTrue((card / "Roms/snes").is_dir())

                # Second boot: all Roms/<sys> already exist -> 0 mkdir calls.
                mkdir_log.write_text("")
                subprocess.run(shell + ["-c", wrapper + "\nensure_rom_dirs\n"], check=True)
                self.assertEqual(mkdir_log.read_text(), "")

                # Populate README.txt in every folder (like a shipped card zip), plus games in gba & snes,
                # a cover uploaded to an empty system (nes), and an already-mounted psx cover folder.
                for p in (card / "Roms").iterdir():
                    (p / "README.txt").write_text("drop games here\n")
                (card / "Roms/gba/Minish.gba").write_text("rom")
                (card / "Roms/snes/.media").mkdir()
                (card / "Roms/snes/.media/Zelda.png").write_text("png")
                (storage / ".config/pocket-ui/covers/nes").mkdir(parents=True)
                (storage / ".config/pocket-ui/covers/nes/Mario.png").write_text("uploaded")
                (card / "Roms/psx/FF7.chd").write_text("rom")
                mounts_file.write_text(f"/dev/mmcblk0p1 {storage}/.config/pocket-ui/covers/psx vfat rw 0 0\n")

                mkdir_log.write_text("")
                mount_log.write_text("")
                subprocess.run(shell + ["-c", wrapper + "\nmount_cover_systems\n"], check=True)

                mkdir_calls = [l for l in mkdir_log.read_text().splitlines() if l.strip()]
                mount_calls = [l for l in mount_log.read_text().splitlines() if l.strip()]
                self.assertLessEqual(len(mkdir_calls), 1, f"{shell}: expected batched mkdir, got {mkdir_calls}")
                self.assertEqual(len(mount_calls), 3, f"{shell}: expected only 3 active unmounted systems, got {mount_calls}")
                mounted_text = "\n".join(mount_calls)
                for expected in ("/covers/gba", "/covers/snes", "/covers/nes"):
                    self.assertIn(expected, mounted_text)
                self.assertNotIn("/covers/psx", mounted_text)
                self.assertNotIn("/covers/gb\n", mounted_text)
                # Pre-existing cover in covers/nes was migrated into .media before bind-mounting.
                self.assertTrue((card / "Roms/nes/.media/Mario.png").is_file())
                self.assertFalse((storage / ".config/pocket-ui/covers/nes/Mario.png").exists())

    def test_gl_probe_cache_hit_invalidation_and_fallback_clear(self):
        text = (ROOT / "deploy/brick/start.sh").read_text()
        s1 = text.index("file_stamp() {")
        e1 = text.index("\nglibc_cache_key() {", s1)
        s2 = text.index("gl_lib_hash() {")
        e2 = text.index("\n# Each run's own files", s2)
        snippet = text[s1:e1] + "\n" + text[s2:e2]

        for shell in (["dash"], ["busybox", "ash"]):
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root = Path(d)
                app = root / "app"
                fw = root / "fw"
                (app / "bin").mkdir(parents=True)
                (fw / "lib").mkdir(parents=True)
                state = root / "state"
                state.mkdir()
                (app / "RELEASE").write_text("0.12.1\n")
                (fw / "lib/libEGL.so").write_text("egl-blob-v1")
                probe_calls = root / "probe.calls"
                egl_bin = app / "bin/brick-egl"
                egl_bin.write_text(
                    "#!/bin/sh\n"
                    f'echo probe >>"{probe_calls}"\n'
                    'exit "${FAKE_EGL_RC:-0}"\n'
                )
                egl_bin.chmod(0o755)

                def run_probe(board="brick", kernel="4.9.191", egl_rc=0):
                    env = dict(
                        os.environ,
                        D=str(root),
                        P=str(app),
                        FW=str(fw),
                        STATE=str(state),
                        LOG=str(root / "boot.log"),
                        BOARD=board,
                        BRICK_KERNEL=kernel,
                        BRICK_GL_PROBE_SECONDS="5",
                        FAKE_EGL_RC=str(egl_rc),
                        STILL_GL="",
                        STARTING="",
                        GL_TRUST="",
                    )
                    script = (
                        'say() { echo "$*" >>"$LOG"; }\n'
                        + 'stop_starting() { :; }\n'
                        + snippet
                        + '\nprintf "FBGL=%s\\n" "$FBGL"\n'
                    )
                    return subprocess.run(shell + ["-c", script], env=env, capture_output=True, text=True, check=True)

                # Boot 1: misses cache, runs brick-egl --probe, writes cache.
                out1 = run_probe().stdout
                self.assertIn("FBGL=--gl --gl-window null", out1)
                self.assertEqual(len(probe_calls.read_text().splitlines()), 1)
                self.assertTrue((state / "gl-probe-ok").is_file())

                # Boot 2: hits cache, skips brick-egl --probe completely!
                out2 = run_probe().stdout
                self.assertIn("FBGL=--gl --gl-window null", out2)
                self.assertEqual(len(probe_calls.read_text().splitlines()), 1, f"{shell}: expected GL probe cache hit")

                # New RELEASE invalidates cache.
                (app / "RELEASE").write_text("0.12.2\n")
                run_probe()
                self.assertEqual(len(probe_calls.read_text().splitlines()), 2)

                # New Board invalidates cache.
                run_probe(board="smartpro")
                self.assertEqual(len(probe_calls.read_text().splitlines()), 3)

                # New Kernel invalidates cache.
                run_probe(board="smartpro", kernel="5.15.0")
                self.assertEqual(len(probe_calls.read_text().splitlines()), 4)

                # Changed EGL library invalidates cache (even same byte length!).
                (fw / "lib/libEGL.so").write_text("egl-blob-v2")
                run_probe(board="smartpro", kernel="5.15.0")
                self.assertEqual(len(probe_calls.read_text().splitlines()), 5)

                # Changed brick-egl binary invalidates cache, and failure clears cache and falls back to CPU.
                egl_bin.write_text(egl_bin.read_text() + "# v2\n")
                out_fail = run_probe(board="smartpro", kernel="5.15.0", egl_rc=7).stdout
                self.assertEqual(out_fail.strip(), "FBGL=")
                self.assertEqual(len(probe_calls.read_text().splitlines()), 6)
                self.assertFalse((state / "gl-probe-ok").exists())

                # Re-populate cache, then prove drop_gl_cache clears it on runtime fallback.
                run_probe(board="smartpro", kernel="5.15.0", egl_rc=0)
                self.assertTrue((state / "gl-probe-ok").is_file())
                subprocess.run(
                    shell + ["-c", f'STATE="{state}"\n' + text[text.index("drop_gl_cache() {"):text.index("\n# The GPU draws")] + "\ndrop_gl_cache\n"],
                    check=True,
                )
                self.assertFalse((state / "gl-probe-ok").exists())


if __name__ == "__main__":
    unittest.main()
