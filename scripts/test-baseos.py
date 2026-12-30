#!/usr/bin/env python3
"""End-to-end verification of deploy/baseos scripts and hwroot shims under a mock rootfs."""
import contextlib
import hashlib
import json
import os
import shutil
import signal
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import threading
import time
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from proc_group import end_all, is_running, spawn_group

ROOT = Path(__file__).resolve().parent.parent
# BaseOS runs every script with BusyBox ash (v1.36.1). ASH=True runs the start tests through the computer's BusyBox sh
# (its `sh` first in PATH for boot.sh, and the inner start.sh behind the mock unshare); False: /bin/sh as it is.
ASH = False
DEPLOY = ROOT / "deploy" / "baseos"

ALL_TARGETS = [
    ("rg28xx", "rg28xx", True),
    ("rg34xx", "rg34xx", False),
    ("rg34xxsp", "rg34xx-sp", False),
    ("rg35xxplus", "rg35xx-plus", False),
    ("rg35xxh", "rg35xx-h", False),
    ("rg35xxpro", "rg35xx-pro", False),
    ("rg35xxsp", "rg35xx-sp", False),
    ("rg40xxh", "rg40xx-h", False),
    ("rg40xxv", "rg40xx-v", False),
    ("rgcubexx", "rgcubexx", False),
    ("rgsp", "rg-sp", False),
]


def make_exec(path: Path, body: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(body, encoding="utf-8")
    path.chmod(0o755)


def setup_mock_card(tmp: Path) -> tuple[Path, Path, Path, Path]:
    card = tmp / "card"
    app = card / "pocket-ui" / "app"
    system_dir = card / "System"
    mock_bin = tmp / "mock-bin"
    rootfs = tmp / "rootfs"

    system_dir.mkdir(parents=True)
    (app / "bin").mkdir(parents=True)
    (app / "lib").mkdir(parents=True)
    (app / "cores").mkdir(parents=True)
    mock_bin.mkdir(parents=True)

    # Read-only mock rootfs to prove start.sh never writes into /
    for d in ["bin", "data", "dev", "etc", "lib", "media", "mnt", "proc", "root", "run", "sbin", "sys", "tmp", "usr", "var"]:
        (rootfs / d).mkdir(parents=True, exist_ok=True)
    (rootfs / "sys/class/power_supply/axp2202-battery").mkdir(parents=True, exist_ok=True)
    (rootfs / "sys/class/power_supply/axp2202-usb").mkdir(parents=True, exist_ok=True)
    rootfs.chmod(0o555)

    shutil.copy2(DEPLOY / "System" / "launch_frontend.sh", system_dir / "launch_frontend.sh")
    shutil.copy2(DEPLOY / "start.sh", app / "start.sh")
    # The card's fixed boot script (update swap recovery and rollback), as the image and the ZIP install it.
    shutil.copy2(ROOT / "deploy" / "brick" / "boot.sh", card / "pocket-ui" / "start.sh")
    (app / "RELEASE").write_text("0.12.1-beta.2\n", encoding="utf-8")
    (app / "VERSION").write_text("0.12.1-beta.2\n", encoding="utf-8")
    (app / "BASEOS-PORT").write_text("1\n", encoding="utf-8")
    shutil.copy2(DEPLOY / "asoundrc", app / "asoundrc")
    shutil.copytree(DEPLOY / "hwroot", app / "hwroot")
    (app / "es_systems.cfg").write_text("<systemList/>\n", encoding="utf-8")

    # Mock unshare: records call and runs command directly
    make_exec(
        mock_bin / "unshare",
        """#!/bin/sh
echo "UNSHARE $*" >>"$MOCK_LOG"
shift # -m
if [ -n "${MOCK_SH:-}" ] && [ "$1" = /bin/sh ]; then shift; exec "$MOCK_SH" "$@"; fi
exec "$@"
""",
    )
    # Mock mount: records every mount call; fails a call whose arguments contain MOCK_MOUNT_FAIL
    make_exec(
        mock_bin / "mount",
        """#!/bin/sh
echo "MOUNT $*" >>"$MOCK_LOG"
case "$*" in *"${MOCK_MOUNT_FAIL:-@@never@@}"*) echo "mount: mock failure" >&2; exit 32 ;; esac
exit 0
""",
    )
    # Mock amixer / aplay and the sound cards of a RG40XX-V (BaseOS 1.6.0): amixer records each call and answers sget.
    make_exec(
        mock_bin / "amixer",
        """#!/bin/sh
echo "AMIXER $*" >>"$MOCK_LOG"
case "$*" in *" sget "*) echo "  Mono: Playback [on]" ;; esac
exit "${MOCK_AMIXER_RC:-0}"
""",
    )
    make_exec(
        mock_bin / "aplay",
        """#!/bin/sh
echo "hw:CARD=audiocodec,DEV=0"
echo "default"
""",
    )
    (tmp / "asound-cards").write_text(" 0 [audiocodec     ]: audiocodec - audiocodec\n                      audiocodec\n"
                                       " 1 [ahubhdmi       ]: ahubhdmi - ahubhdmi\n                      ahubhdmi\n", encoding="utf-8")
    # Mock BaseOS splash: records the message
    make_exec(
        mock_bin / "baseos-splash",
        """#!/bin/sh
echo "SPLASH $*" >>"$MOCK_LOG"
exit 0
""",
    )
    # Mock brick-egl (the Mali probe): MOCK_EGL_RC exit code, MOCK_EGL_HANG never returns
    make_exec(
        app / "bin" / "brick-egl",
        """#!/bin/sh
echo "BRICK_EGL $*" >>"$MOCK_LOG"
[ -n "${MOCK_EGL_HANG:-}" ] && exec sleep 30
echo "brick-egl: probe ok"
exit "${MOCK_EGL_RC:-0}"
""",
    )
    # Mock chroot: records call, drops view arg, runs binary
    make_exec(
        mock_bin / "chroot",
        """#!/bin/sh
echo "CHROOT $*" >>"$MOCK_LOG"
shift
exec "$@"
""",
    )
    # Mock brick-hw
    make_exec(
        app / "bin" / "brick-hw",
        """#!/bin/sh
echo "BRICK_HW $*" >>"$MOCK_LOG"
case "${1:-}" in
  watch)
    mkdir -p "$2"
    echo "${3:-70}" >"$2/brightness"
    sleep 5
    ;;
  power-watch)
    sleep 5
    ;;
  bl-get)
    echo 96
    ;;
  bl-set)
    exit 0
    ;;
  fb-clear)
    exit 0
    ;;
  seed-rng)
    echo "seed-rng: mock, the generator is ready"
    exit 0
    ;;
  fb-size)
    if [ -n "${MOCK_FB_SIZE_FILE:-}" ] && [ -r "$MOCK_FB_SIZE_FILE" ]; then
      cat "$MOCK_FB_SIZE_FILE"
    else
      echo "${MOCK_FB_SIZE:-640x480}"
    fi
    exit 0
    ;;
  fb-resize)
    if [ "${MOCK_FB_RESIZE_FAIL:-0}" = 1 ] && [ "$2" = 1280 ]; then
      exit 1
    fi
    if [ "${MOCK_FB_RESIZE_STALE:-0}" != 1 ] && [ -n "${MOCK_FB_SIZE_FILE:-}" ]; then
      printf '%sx%s\n' "$2" "$3" >"$MOCK_FB_SIZE_FILE"
    fi
    exit 0
    ;;
  disp-layer)
    if [ "${MOCK_DISP_LAYER_FAIL:-0}" = 1 ] && [ "$2" = 1280 ]; then
      exit 1
    fi
    exit 0
    ;;
esac
""",
    )
    # Mock pocket-fb: creates real Unix sockets for WL and IPC and logs args.
    # MOCK_FB=die (ends at once), die-gl (ends at once with --gl), one (only the Wayland socket).
    make_exec(
        app / "bin" / "pocket-fb",
        """#!/usr/bin/env python3
import os, socket, sys, time
with open(os.environ["MOCK_LOG"], "a") as f:
    f.write("POCKET_FB " + " ".join(sys.argv[1:]) + "\\n")
mode = os.environ.get("MOCK_FB", "")
if mode == "die" or (mode == "die-gl" and "--gl" in sys.argv):
    print("pocket-fb: fb0 is 640x480, not the panel 480x640" if "--panel" in sys.argv else "pocket-fb: mock failure")
    sys.exit(7)
wl = ipc = None
args = sys.argv[1:]
for i, a in enumerate(args):
    if a == "--wayland" and i + 1 < len(args):
        wl = args[i + 1]
    elif a == "--ipc" and i + 1 < len(args):
        ipc = args[i + 1]
socks = []
if mode == "one":
    ipc = None
for p in (wl, ipc):
    if p:
        if os.path.exists(p):
            os.unlink(p)
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        s.bind(p)
        s.listen(1)
        socks.append(s)
time.sleep(5)
""",
    )
    # Mock pocket-ui: supports --brick-seed-data or dumps environment to JSON and exits 0
    make_exec(
        app / "bin" / "pocket-ui",
        """#!/usr/bin/env python3
import hashlib
import json, os, shutil, sys
from pathlib import Path
if len(sys.argv) >= 4 and sys.argv[1] == "--brick-seed-data":
    src, dst = Path(sys.argv[2]), Path(sys.argv[3])
    rel = sys.argv[4] if len(sys.argv) >= 5 else ""
    with open(os.environ["MOCK_LOG"], "a") as f:
        f.write(f"SEED_DATA {src} -> {dst} ({rel})\\n")
    for root, _, files in os.walk(src):
        r = Path(root).relative_to(src)
        (dst / r).mkdir(parents=True, exist_ok=True)
        for name in files:
            shutil.copy2(Path(root) / name, dst / r / name)
    if rel:
        (dst / ".pocket-ui-data").write_text(rel + "\\n", encoding="utf-8")
    sys.exit(0)
out = os.environ["MOCK_ENV_OUT"]
with open(out, "w") as f:
    json.dump(dict(os.environ), f)
release = Path(sys.argv[0]).resolve().parent.parent.joinpath("RELEASE").read_text().strip()
with open(os.environ["MOCK_LOG"], "a") as f:
    f.write("UI_RAN " + release + "\\n")
once = os.environ.get("MOCK_UI_RC_ONCE")
first = bool(once) and not Path(once).exists()
if os.environ.get("MOCK_UI_CONFIRM") and not first:
    # The first picture: update::confirm_running removes update-pending of this version.
    Path(os.environ["POCKETUI_BRICK_CARD"], "storage/pocket-ui/update-pending").unlink(missing_ok=True)
import time
time.sleep(float(os.environ.get("MOCK_UI_SLEEP", "0")))
if first:
    Path(once).write_text("")
    # A screen switch asked at the same moment (the HDMI watcher or a wake wrote it).
    if os.environ.get("MOCK_UI_SWITCH"):
        Path(os.environ["BASEOS_RUN"], "hdmi-switch").write_text(os.environ["MOCK_UI_SWITCH"] + "\\n")
    sys.exit(int(os.environ.get("MOCK_UI_RC_FIRST", "75")))
failing = os.environ.get("MOCK_UI_FAIL_RELEASE")
sys.exit(int(os.environ.get("MOCK_UI_RC", "0")) if not failing or failing == release else 0)
""",
    )
    return card, mock_bin, rootfs, app


def asound_blocks(text: str) -> dict:
    """The top-level `pcm.NAME { ... }` blocks of an asoundrc, by name (comments dropped)."""
    lines = [l.split("#", 1)[0] for l in text.splitlines()]
    blocks, name, depth, body = {}, None, 0, []
    for line in lines:
        stripped = line.strip()
        if name is None and stripped.startswith("pcm.") and stripped.endswith("{"):
            name = stripped[4:-1].strip().lstrip("!")
            depth, body = 1, []
            continue
        if name is not None:
            depth += line.count("{") - line.count("}")
            if depth <= 0:
                blocks[name] = "\n".join(body)
                name = None
            else:
                body.append(stripped)
    return blocks


def asound_chain(text: str, name: str) -> list:
    """Follows `slave.pcm` from `name`: each block's type, the last as hw:<card>."""
    blocks, chain = asound_blocks(text), []
    while name in blocks and len(chain) < 8:
        body = blocks[name]
        kind = next(l.split()[1] for l in body.splitlines() if l.startswith("type "))
        if kind == "hw":
            card = next(l.split()[1] for l in body.splitlines() if l.startswith("card "))
            chain.append(f"hw:{card}")
            return chain
        chain.append(kind)
        slave = next((l.split('"')[1] for l in body.splitlines() if l.startswith("slave.pcm")), None)
        if slave is None:
            return chain
        name = slave
    return chain


def assert_no_ipc_plugins(text: str) -> None:
    """BaseOS's H700 kernel has no System V IPC (CONFIG_SYSVIPC is not set): ALSA's dmix, dsnoop and dshare cannot open
    there, so a card asoundrc with one means no sound at all."""
    code = "\n".join(l.split("#", 1)[0] for l in text.splitlines())
    for plugin in ("dmix", "dsnoop", "dshare"):
        assert f"type {plugin}" not in code, f"{plugin} needs SysV IPC, which BaseOS's kernel does not have"


def test_launcher_and_all_11_targets() -> None:
    with tempfile.TemporaryDirectory(prefix="baseos-test-") as td:
        tmp = Path(td)
        card, mock_bin, rootfs, _ = setup_mock_card(tmp)
        try:
            for target, expected_device, expected_rot in ALL_TARGETS:
                run_dir = tmp / f"run-{target}"
                log_file = tmp / f"mock-{target}.log"
                env_out = tmp / f"env-{target}.json"
                env = os.environ.copy()
                env.update(
                    {
                        "BASEOS_TARGET": target,
                        "BASEOS_PANEL_ROTATION_CCW": "90" if expected_rot else "0",
                        "BASEOS_VERSION": "1.6.0",
                        "BASEOS_WIFI": "0",
                        "BASEOS_RUN": str(run_dir),
                        "BASEOS_ROOT": str(rootfs),
                        "BASEOS_UNSHARE": str(mock_bin / "unshare"),
                        "BASEOS_MOUNT": str(mock_bin / "mount"),
                        "BASEOS_CHROOT": str(mock_bin / "chroot"),
                        "MOCK_LOG": str(log_file),
                        "MOCK_ENV_OUT": str(env_out),
                        "BASEOS_TF2_FILE": str(tmp / "no-tf2"),
                        "BASEOS_SPLASH": str(mock_bin / "baseos-splash"),
                        "BASEOS_AMIXER": str(mock_bin / "amixer"),
                        "BASEOS_APLAY": str(mock_bin / "aplay"),
                        "BASEOS_ASOUND_CARDS": str(tmp / "asound-cards"),
                        "BASEOS_SYSVIPC": str(tmp / "no-sysvipc"),
                        "BASEOS_BT_CTRL": str(tmp / "no-bt-ctrl"),
                        "BASEOS_RANDOM_SEED": str(tmp / "random-seed"),
                    }
                )
                res = subprocess.run(
                    ["/bin/sh", str(card / "System" / "launch_frontend.sh")],
                    cwd=str(card),
                    env=env,
                    capture_output=True,
                    text=True,
                    timeout=15,
                )
                assert res.returncode == 0, f"{target} failed ({res.returncode}): {res.stderr}"
                captured = json.loads(env_out.read_text(encoding="utf-8"))
                assert captured["POCKETUI_HOST"] == "baseos", target
                assert "POCKETUI_TV_OUTPUT" not in captured, target
                assert captured["BASEOS_TARGET"] == target, f"{target}: BASEOS_TARGET not exported"
                assert captured["POCKETUI_DEVICE"] == expected_device, f"{target}: got {captured['POCKETUI_DEVICE']}"
                assert captured["POCKETUI_H700_SUSPEND_MODE"] == "inherit", target
                assert captured["POCKETUI_POWER_KEY"] == "1", target
                assert captured["POCKETUI_CORES"] == "/storage/cores", target
                assert captured["HOME"] == "/storage/home", target

                log_lines = log_file.read_text(encoding="utf-8").splitlines()
                assert any(l.startswith("UNSHARE -m ") for l in log_lines), f"{target}: missing unshare -m"
                assert any(l.startswith("MOUNT -t tmpfs -o mode=0755 pocket-view ") for l in log_lines), f"{target}: missing tmpfs view"
                assert any("/storage" in l and "--bind" in l for l in log_lines), f"{target}: missing /storage bind"
                assert any(l.startswith("CHROOT ") for l in log_lines), f"{target}: missing chroot"
                boot_log = (card / "pocket-ui" / "logs" / "boot.log").read_text(encoding="utf-8")
                assert f"=== BaseOS boot: target={target} device={expected_device}" in boot_log, boot_log
                assert "app=" in boot_log and "starting pocket-ui" in boot_log and "pocket-ui exited with" in boot_log, boot_log

                fb_lines = [l for l in log_lines if l.startswith("POCKET_FB ")]
                assert len(fb_lines) == 1, f"{target}: pocket-fb args missing: {log_lines}"
                egl_lines = [l for l in log_lines if l.startswith("BRICK_EGL ")]
                if expected_rot:
                    assert "--turn ccw" in fb_lines[0] and "--panel 480x640" in fb_lines[0], fb_lines[0]
                    # The turned RG28XX keeps the CPU copy: no probe, no GL.
                    assert not egl_lines and "--gl" not in fb_lines[0], (egl_lines, fb_lines[0])
                else:
                    assert "--turn" not in fb_lines[0], fb_lines[0]
                    # Mali-G31 fbdev GL is on by default on every upright panel, probed at the panel's own size.
                    size = {"rg34xx": "720x480", "rg34xxsp": "720x480", "rgsp": "720x480", "rgcubexx": "720x720"}.get(target, "640x480")
                    assert egl_lines == [f"BRICK_EGL --probe --window fbdev --size {size}"], egl_lines
                    assert "--gl --gl-window fbdev --gl-trust" in fb_lines[0], fb_lines[0]
                    assert "GL: Mali fbdev probe passed" in boot_log, boot_log
                # The boot chain: launch_frontend.sh -> pocket-ui/start.sh (boot.sh) -> app/start.sh.
                assert "app=0.12.1-beta.2" in boot_log and "entry=baseos" in boot_log, boot_log

                # .asoundrc staged: "pipewire" (what pocket-ui and pocket-core open) is the codec itself, never a dmix.
                asound = (card / "pocket-ui" / "storage" / "home" / ".asoundrc").read_text(encoding="utf-8")
                assert_no_ipc_plugins(asound)
                assert asound_chain(asound, "pipewire") == ["plug", "hw:audiocodec"], asound_chain(asound, "pipewire")
                # The audio check block lands in boot.log in one piece, with the chip's answers.
                assert "--- audio check (0.12.1-beta.2" in boot_log and "--- end of audio check ---" in boot_log, boot_log
                assert "volume restore: exit 0" in boot_log and "kernel: no System V IPC" in boot_log, boot_log
        finally:
            rootfs.chmod(0o755)


def test_volume_and_pactl_shims() -> None:
    with tempfile.TemporaryDirectory(prefix="baseos-vol-") as td:
        tmp = Path(td)
        state = tmp / "state"
        amixer_log = tmp / "amixer.log"
        cards = tmp / "cards"
        cards.write_text(" 0 [audiocodec     ]: audiocodec - audiocodec\n", encoding="utf-8")
        fake_amixer = tmp / "amixer"
        make_exec(
            fake_amixer,
            f"""#!/bin/sh
echo "$*" >>"{amixer_log}"
exit 0
""",
        )
        env = os.environ.copy()
        env.update(
            {
                "BASEOS_AMIXER": str(fake_amixer),
                "BASEOS_STATE": str(state),
                "BASEOS_ASOUND_CARDS": str(cards),
                "BASEOS_RUN": str(tmp / "run"),
            }
        )
        vol = str(DEPLOY / "hwroot" / "usr" / "bin" / "volume")
        pactl = str(DEPLOY / "hwroot" / "usr" / "bin" / "pactl")

        subprocess.run([vol, "50"], env=env, check=True)
        out_v = subprocess.check_output([pactl, "get-sink-volume", "@DEFAULT_SINK@"], env=env, text=True)
        out_m = subprocess.check_output([pactl, "get-sink-mute", "@DEFAULT_SINK@"], env=env, text=True)
        assert "50%" in out_v, out_v
        assert out_m.strip() == "Mute: no", out_m
        assert subprocess.check_output([pactl, "get-default-sink"], env=env, text=True).strip() == "alsa_output.audiocodec"
        run_dir = tmp / "run"
        run_dir.mkdir(exist_ok=True)
        (run_dir / "audio-route").write_text("ahubhdmi\n", encoding="utf-8")
        assert subprocess.check_output([pactl, "get-default-sink"], env=env, text=True).strip() == "alsa_output.ahubhdmi"
        (run_dir / "audio-route").write_text("audiocodec\n", encoding="utf-8")
        assert subprocess.check_output([pactl, "get-default-sink"], env=env, text=True).strip() == "alsa_output.audiocodec"
        calls = amixer_log.read_text(encoding="utf-8")
        assert "sset digital volume 63" in calls, calls
        assert "sset lineout volume 16" in calls, calls
        assert "sset SPK on" in calls and "sset LINEOUT on" in calls, calls

        # Mute must silence hardware while preserving remembered 50%
        amixer_log.write_text("", encoding="utf-8")
        subprocess.run([vol, "mute"], env=env, check=True)
        assert subprocess.check_output([pactl, "get-sink-mute", "@DEFAULT_SINK@"], env=env, text=True).strip() == "Mute: yes"
        mute_calls = amixer_log.read_text(encoding="utf-8")
        assert "sset lineout volume 0" in mute_calls and "sset SPK off" in mute_calls and "sset LINEOUT off" not in mute_calls

        # Unmute restores exact 50% (lineout volume 16)
        amixer_log.write_text("", encoding="utf-8")
        subprocess.run([vol, "unmute"], env=env, check=True)
        assert subprocess.check_output([pactl, "get-sink-mute", "@DEFAULT_SINK@"], env=env, text=True).strip() == "Mute: no"
        assert "50%" in subprocess.check_output([pactl, "get-sink-volume", "@DEFAULT_SINK@"], env=env, text=True)
        unmute_calls = amixer_log.read_text(encoding="utf-8")
        assert "sset lineout volume 16" in unmute_calls and "sset SPK on" in unmute_calls

        # 100% -> lineout volume 31 + digital volume 63
        amixer_log.write_text("", encoding="utf-8")
        subprocess.run([vol, "100"], env=env, check=True)
        max_calls = amixer_log.read_text(encoding="utf-8")
        assert "sset digital volume 63" in max_calls and "sset lineout volume 31" in max_calls

        # The curve as the chip gets it (a tester's RG40XX V: 5% was still too loud in the evening). Every level's two
        # gains read back from amixer: lineout 1.5 dB steps (31 = 0 dB), digital 1.16 dB steps (63 = 0 dB).
        def level_db(pct: int, shell: list) -> float:
            amixer_log.write_text("", encoding="utf-8")
            subprocess.run([*shell, vol, str(pct)], env=env, check=True)
            got = {}
            for line in amixer_log.read_text(encoding="utf-8").splitlines():
                for ctl in ("lineout volume", "digital volume"):
                    if f"sset {ctl} " in line:
                        got[ctl] = int(line.rsplit(" ", 1)[1])
            lo, dig = got["lineout volume"], got["digital volume"]
            assert 1 <= lo <= 31 and 0 <= dig <= 63, (pct, got)
            return -46.5 + 1.5 * lo + (dig - 63) * 1.16

        def check_curve(curve: dict, shell: list) -> None:
            # 0% is mute (the speaker off, both levels 0), never a quiet level.
            amixer_log.write_text("", encoding="utf-8")
            subprocess.run([*shell, vol, "0"], env=env, check=True)
            zero = amixer_log.read_text(encoding="utf-8")
            assert "sset SPK off" in zero and "sset digital volume 0" in zero and "sset lineout volume 0" in zero, zero
            # Every step up is at least as loud; the player's 5% steps are always louder.
            assert all(curve[p] <= curve[p + 1] for p in range(1, 100)), curve
            steps = [curve[p] for p in range(5, 101, 5)]
            assert all(a < b for a, b in zip(steps, steps[1:])), steps
            # The low end is quiet: 5% at least 10 dB below Beta 3's -43.5 dB, 10% below -50 dB, 25% below -40 dB.
            assert curve[5] <= -53.5 and curve[10] <= -50 and curve[25] <= -40, (curve[5], curve[10], curve[25])
            # The upper half is unchanged: full digital gain, the lineout as before (50% = -22.5 dB, 100% = 0 dB).
            for p in range(50, 101):
                assert abs(curve[p] - (-46.5 + 1.5 * ((p * 31 + 50) // 100))) < 0.001, (p, curve[p])
            assert curve[100] == 0.0 and abs(curve[50] + 22.5) < 0.001

        for shell in [["/bin/sh"]] + ([[shutil.which("busybox"), "sh"]] if shutil.which("busybox") else []):
            check_curve({p: level_db(p, shell) for p in range(1, 101)}, shell)
        subprocess.run([vol, "50"], env=env, check=True)



        # The speaker follows the sound's route (what the .asoundrc sends), not the screen: Beta 2 kept it muted while a
        # TV picture stayed on with the sound already back on the codec.
        run = tmp / "run"
        run.mkdir(exist_ok=True)
        disp = tmp / "disp-sys"
        disp.write_text("screen 0:\n\thdmi output mode(10)\tfps:60.0\t1920x1080\n", encoding="utf-8")
        env_tv = dict(env, BASEOS_DISP_SYS=str(disp))
        (run / "audio-route").write_text("audiocodec\n", encoding="utf-8")
        amixer_log.write_text("", encoding="utf-8")
        subprocess.run([vol, "restore"], env=env_tv, check=True)
        assert "sset SPK on" in amixer_log.read_text(encoding="utf-8"), "a TV picture alone never mutes the speaker"
        (run / "audio-route").write_text("ahubhdmi\n", encoding="utf-8")
        amixer_log.write_text("", encoding="utf-8")
        subprocess.run([vol, "restore"], env=env_tv, check=True)
        assert "sset SPK off" in amixer_log.read_text(encoding="utf-8"), "the sound on the TV: speaker off"
        (run / "audio-route").unlink()

        # A control the chip does not take is named and the exit code says so (the boot log's audio check shows it).
        bad = tmp / "amixer-bad"
        make_exec(bad, "#!/bin/sh\ncase \"$*\" in *SPK*) exit 1 ;; esac\nexit 0\n")
        res = subprocess.run([vol, "restore"], env=dict(env, BASEOS_AMIXER=str(bad)), capture_output=True, text=True)
        assert res.returncode == 1 and "'SPK'=on" in res.stderr, (res.returncode, res.stderr)

        # Bluetooth headphones: the asoundrc's "BT Volume" follows the level while a headset is named.
        amixer_log.write_text("", encoding="utf-8")
        (run / "bt-audio").write_text("AA:BB:CC:DD:EE:FF\n", encoding="utf-8")
        subprocess.run([vol, "40"], env=env, check=True)
        assert "sset BT Volume 102" in amixer_log.read_text(encoding="utf-8"), amixer_log.read_text(encoding="utf-8")
        subprocess.run([vol, "bt"], env=env, check=True)


def test_silent_volume_keeps_the_dac_clock_running() -> None:
    """A mixer that remembers its controls instead of a list of calls. LINEOUT off stops the DAC's clock and hangs whoever
    plays, so every silent state is the speaker off, both levels 0 and the clock on; no single write is loud on the way."""
    vol = str(DEPLOY / "hwroot" / "usr" / "bin" / "volume")
    loud = {"SPK": "on", "LINEOUT": "on", "OutputL Mixer DACL": "on", "OutputR Mixer DACR": "on", "lineout volume": "19",
            "digital volume": "63"}
    # What the mute of the version before leaves behind, and a card nobody has set up yet.
    old_mute = {**loud, "SPK": "off", "LINEOUT": "off", "lineout volume": "0"}
    fresh = {**old_mute, "OutputL Mixer DACL": "off", "OutputR Mixer DACR": "off"}

    def clock(m: dict) -> bool:
        return m["LINEOUT"] == "on" and "on" in (m["OutputL Mixer DACL"], m["OutputR Mixer DACR"])

    def amp(m: dict) -> bool:  # headphones out
        return m["SPK"] == "on" and m["LINEOUT"] == "on"

    def level_zero(m: dict) -> bool:
        return m["lineout volume"] == "0" and m["digital volume"] == "0"

    for shell in _shells():
        with tempfile.TemporaryDirectory(prefix="baseos-clock-") as td:
            tmp = Path(td)
            state, run, sound, trace, refuse = (tmp / n for n in ("state", "run", "sound", "trace", "refuse"))
            for d in (state, run, sound / "card3", tmp / "proc" / "card3"):
                d.mkdir(parents=True)
            (sound / "card3" / "id").write_text("DAC\n", encoding="utf-8")
            (tmp / "proc" / "card3" / "usbid").write_text("0bda:4b11\n", encoding="utf-8")
            (tmp / "cards").write_text(" 0 [audiocodec ]: audiocodec\n", encoding="utf-8")
            make_exec(tmp / "amixer", f"""#!/bin/sh
[ "$1" = -q ] && shift
[ "$1 $2 $3" = "-c 0 sset" ] || exit 0
grep -qxF "$4=$5" "{refuse}" 2>/dev/null && exit 1
echo "$4=$5" >>"{trace}"
""")
            env = dict(os.environ, BASEOS_AMIXER=str(tmp / "amixer"), BASEOS_STATE=str(state), BASEOS_RUN=str(run),
                       BASEOS_ASOUND_CARDS=str(tmp / "cards"), BASEOS_SYS_SOUND=str(sound), BASEOS_PROC_ASOUND=str(tmp / "proc"))

            def call(arg: str, start: dict, refused: tuple = ()) -> tuple:
                """The exit code, stderr and the mixer after every single write, the start first."""
                trace.write_text("", encoding="utf-8")
                refuse.write_text("".join(f"{r}\n" for r in refused), encoding="utf-8")
                res = subprocess.run([*shell, vol, arg], env=env, capture_output=True, text=True, timeout=15)
                states = [dict(start)]
                for line in trace.read_text(encoding="utf-8").splitlines():
                    name, value = line.split("=", 1)
                    if name in start:
                        states.append({**states[-1], name: value})
                return res.returncode, res.stderr, states

            def saved(pct: str, muted: bool) -> None:
                (state / "baseos-volume").write_text(f"{pct}\n", encoding="utf-8")
                (state / "baseos-muted").unlink(missing_ok=True)
                if muted:
                    (state / "baseos-muted").write_text("1\n", encoding="utf-8")

            route, headset, usb = run / "audio-route", run / "bt-audio", sound / "card3" / "pcmC3D0p"
            # Why it is silent: the call, whether it was muted before, and the file that sends the sound elsewhere.
            silent = [("0", False, None, ""), ("mute", False, None, ""), ("restore", True, None, ""),
                      ("restore", False, route, "ahubhdmi\n"), ("60", False, route, "ahubhdmi\n"),
                      ("restore", False, headset, "00:00:5E:00:53:01\n"), ("bt", False, headset, "00:00:5E:00:53:01\n"),
                      ("restore", False, usb, ""), ("60", False, usb, "")]
            for arg, muted, elsewhere, content in silent:
                for start in (loud, old_mute, fresh):
                    what = (shell, arg, muted, elsewhere and elsewhere.name, start)
                    saved("60", muted)
                    if elsewhere:
                        elsewhere.write_text(content, encoding="utf-8")
                    rc, err, states = call(arg, start)
                    if elsewhere:
                        elsewhere.unlink()
                    end = states[-1]
                    assert rc == 0, (what, err)
                    assert clock(end), (what, "the DAC's clock stands", end)
                    assert not amp(end) and level_zero(end), (what, "not silent", end)
                    if start is loud:
                        assert all(clock(m) for m in states), (what, "the clock stops on the way", states)
                    assert all(not amp(m) or m["lineout volume"] == "0" for m in states[1:]), (what, "loud on the way", states)

            # Audible again from silent: the amplifier starts at lineout level 0 and the clock never stops.
            still = {**loud, "SPK": "off", "lineout volume": "0", "digital volume": "0"}
            for arg, muted in (("unmute", True), ("60", True), ("5", False), ("restore", False)):
                saved("60", muted)
                rc, err, states = call(arg, still)
                what = (shell, arg, states)
                assert rc == 0 and all(clock(m) for m in states), (what, err)
                starts = [b for a, b in zip(states, states[1:]) if amp(b) and not amp(a)]
                assert len(starts) == 1 and starts[0]["lineout volume"] == "0", (what, "a click: the amplifier starts at a level")
                assert amp(states[-1]) and int(states[-1]["lineout volume"]) > 0 and int(states[-1]["digital volume"]) > 0, what
                if arg != "5":
                    assert states[-1] == loud, what

            # Silence goes before the clock: a speaker that does not switch off, or no level that goes to 0.
            for refused in (("SPK=off",), ("lineout volume=0", "digital volume=0")):
                saved("60", False)
                rc, err, states = call("mute", loud, refused)
                assert rc == 1 and all(f"'{r.split('=')[0]}'={r.split('=')[1]}" in err for r in refused), (shell, refused, err)
                assert states[-1]["LINEOUT"] == "off" and not amp(states[-1]), (shell, refused, states[-1])


def test_suspend_and_power_shims() -> None:
    with tempfile.TemporaryDirectory(prefix="baseos-pwr-") as td:
        tmp = Path(td)
        run_dir = tmp / "run"
        run_dir.mkdir()
        power_state = tmp / "state"
        power_state.write_text("freeze mem\n", encoding="utf-8")
        stats = tmp / "suspend_stats"
        stats.write_text("success: 3\n", encoding="utf-8")
        fb_blank = tmp / "blank"
        fb_blank.write_text("0\n", encoding="utf-8")
        work_led = tmp / "work_led"
        work_led.write_text("1\n", encoding="utf-8")
        mcu_pwr = tmp / "mcu_pwr"
        mcu_pwr.write_text("1\n", encoding="utf-8")
        hw_log = tmp / "hw.log"

        fake_hw = tmp / "brick-hw"
        make_exec(
            fake_hw,
            f"""#!/bin/sh
echo "HW $*" >>"{hw_log}"
[ "${{1:-}}" = bl-get ] && echo 88
exit 0
""",
        )
        fake_alsactl = tmp / "alsactl"
        make_exec(
            fake_alsactl,
            f"""#!/bin/sh
echo "ALSA $*" >>"{hw_log}"
[ "${{1:-}}" = store ] && : >"$3"
exit 0
""",
        )
        fake_poweroff = tmp / "poweroff"
        make_exec(
            fake_poweroff,
            f"""#!/bin/sh
echo "POWEROFF" >>"{hw_log}"
exit 0
""",
        )
        fake_umount = tmp / "umount"
        # The games card (TF2) is still busy: its unmount fails, so it has to be made read-only instead.
        make_exec(
            fake_umount,
            f"""#!/bin/sh
echo "UMOUNT $*" >>"{hw_log}"
case "$1" in /run/pocket-tf2) echo "umount: can't unmount $1: Device or resource busy" >&2; exit 1 ;; esac
exit 0
""",
        )
        fake_mount = tmp / "mount"
        make_exec(fake_mount, f'#!/bin/sh\necho "MOUNT $*" >>"{hw_log}"\nexit 0\n')
        fake_reboot = tmp / "reboot"
        make_exec(fake_reboot, f'#!/bin/sh\necho "REBOOT" >>"{hw_log}"\nexit 0\n')
        fake_sync_svc = tmp / "brick-syncthing"
        make_exec(fake_sync_svc, f'#!/bin/sh\necho "SYNCTHING $*" >>"{hw_log}"\nexit 0\n')
        fake_ts_svc = tmp / "brick-tailscale"
        make_exec(fake_ts_svc, f'#!/bin/sh\necho "TAILSCALE $*" >>"{hw_log}"\nexit 0\n')
        mounts = tmp / "mounts"
        mounts.write_text("".join(f"x {m} x rw 0 0\n" for m in (
            "/storage", "/storage/roms", "/storage/roms/bios/PPSSPP", "/storage/roms/bios/scummvm", "/storage/cores",
            "/run/pocket-tf2", "/run/pocket-rocknix-tf2")), encoding="utf-8")

        env = os.environ.copy()
        env.update(
            {
                "BASEOS_HW": str(fake_hw),
                "BASEOS_RUN": str(run_dir),
                "BASEOS_LOG": str(tmp / "suspend.log"),
                "BASEOS_SYS_POWER": str(power_state),
                "BASEOS_SUSPEND_STATS": str(stats),
                "BASEOS_FB_BLANK": str(fb_blank),
                "BASEOS_WORK_LED": str(work_led),
                "BASEOS_MCU_PWR": str(mcu_pwr),
                "BASEOS_ALSACTL": str(fake_alsactl),
                "BASEOS_POWEROFF": str(fake_poweroff),
                "BASEOS_UMOUNT": str(fake_umount),
                "BASEOS_MOUNT_CMD": str(fake_mount),
                "BASEOS_REBOOT": str(fake_reboot),
                "BASEOS_SYNC_SERVICE": str(fake_sync_svc),
                "BASEOS_TS_SERVICE": str(fake_ts_svc),
                "BASEOS_PROC_MOUNTS": str(mounts),
            }
        )
        systemctl = str(DEPLOY / "hwroot" / "usr" / "bin" / "systemctl")

        # Suspend must write "mem" (ARISC deep sleep), restore backlight/blank/LED/ALSA
        subprocess.run([systemctl, "suspend"], env=env, check=True)
        assert power_state.read_text(encoding="utf-8").strip() == "mem"
        assert fb_blank.read_text(encoding="utf-8").strip() == "0"
        assert work_led.read_text(encoding="utf-8").strip() == "1"
        log_txt = hw_log.read_text(encoding="utf-8")
        assert "HW bl-set 0" in log_txt and "HW bl-set 88" in log_txt, log_txt
        assert "ALSA store -f" in log_txt and "ALSA restore -f" in log_txt, log_txt
        # The stick-light MCU rail (RG40XX/CubeXX) and the power LED come back as they were before sleep.
        assert mcu_pwr.read_text(encoding="utf-8").strip() == "1", "mcu_pwr must be powered again after wake"
        lock = run_dir / "suspend.lock"
        for _ in range(100):
            if not lock.exists():
                break
            time.sleep(0.05)
        work_led.write_text("0\n", encoding="utf-8")
        mcu_pwr.write_text("0\n", encoding="utf-8")
        subprocess.run([systemctl, "suspend"], env=env, check=True)
        assert work_led.read_text(encoding="utf-8").strip() == "0", "a power LED that was off stays off"
        assert mcu_pwr.read_text(encoding="utf-8").strip() == "0", "an unpowered MCU rail stays unpowered"

        # Poweroff releases /storage binds (including TF2 BIOS binds before /storage/roms) and calls BaseOS poweroff
        subprocess.run([systemctl, "poweroff"], env=env, check=True)
        log_txt = hw_log.read_text(encoding="utf-8")
        assert "UMOUNT /storage/cores" in log_txt and "UMOUNT /storage" in log_txt, log_txt
        assert "UMOUNT /storage/roms/bios/PPSSPP" in log_txt and "UMOUNT /storage/roms/bios/scummvm" in log_txt, log_txt
        assert log_txt.index("UMOUNT /storage/roms/bios/PPSSPP") < log_txt.index("UMOUNT /storage/roms\n"), log_txt
        assert "POWEROFF" in log_txt, log_txt
        # Nothing that is not mounted is touched (savestates is no mount here).
        assert "UMOUNT /storage/roms/savestates" not in log_txt, log_txt

        # Power off and reboot quiesce the cards first: Syncthing and Tailscale stop (their state saved), /storage comes
        # off, then the second card's own mounts; a busy TF2 is made read-only (flushed, clean) instead, said in the log.
        for verb, last in (("poweroff", "POWEROFF"), ("reboot", "REBOOT")):
            hw_log.write_text("", encoding="utf-8")
            (tmp / "suspend.log").unlink(missing_ok=True)
            plog = tmp / f"{verb}.log"
            subprocess.run([systemctl, verb], env=dict(env, BASEOS_LOG=str(plog)), check=True, timeout=30)
            lines = hw_log.read_text(encoding="utf-8").splitlines()
            order = ["SYNCTHING stop", "TAILSCALE stop", "UMOUNT /storage", "UMOUNT /run/pocket-tf2",
                     "MOUNT -o remount,ro /run/pocket-tf2", "UMOUNT /run/pocket-rocknix-tf2", last]
            for item in order:
                assert item in lines, (verb, item, lines)
            assert [lines.index(i) for i in order] == sorted(lines.index(i) for i in order), (verb, lines)
            assert "MOUNT -o remount,ro /run/pocket-rocknix-tf2" not in lines, lines  # it came off cleanly
            plog_txt = plog.read_text(encoding="utf-8")
            assert "could not unmount /run/pocket-tf2 (umount: can't unmount /run/pocket-tf2: Device or resource busy)" in plog_txt, plog_txt
            assert "/run/pocket-tf2 is read-only for the power off" in plog_txt, plog_txt

        # Wake with HDMI active before sleep and cable unplugged during sleep: requests LCD return & restores speaker
        extcon = tmp / "wake-extcon"
        extcon.mkdir()
        (extcon / "state").write_text("HDMI=0\n", encoding="utf-8")
        disp_sys = tmp / "wake-disp-sys"
        disp_sys.write_text("screen 0:\n\thdmi output mode(10)\tfps:60.0\t1920x1080\n", encoding="utf-8")
        dispdbg = tmp / "wake-dispdbg"
        dispdbg.mkdir()
        for f in ("name", "command", "param", "start"):
            (dispdbg / f).write_text("", encoding="utf-8")
        cards = tmp / "wake-cards"
        cards.write_text(" 0 [audiocodec ]: audiocodec\n 2 [ahubhdmi ]: ahubhdmi\n", encoding="utf-8")
        fake_amixer = tmp / "wake-amixer"
        wake_amixer_log = tmp / "wake-amixer.log"
        make_exec(fake_amixer, f'#!/bin/sh\necho "$*" >>"{wake_amixer_log}"\nexit 0\n')
        for _ in range(100):
            if not lock.exists():
                break
            time.sleep(0.05)
        power_state.write_text("freeze mem\n", encoding="utf-8")
        sleeper = subprocess.Popen(["sleep", "30"])
        try:
            (run_dir / "pocket-ui.pid").write_text(f"{sleeper.pid}\n", encoding="utf-8")
            env_wake = env.copy()
            env_wake.update(
                {
                    "BASEOS_HDMI_EXTCON": str(extcon),
                    "BASEOS_HDMI_SWITCH": str(tmp / "no-switch"),
                    "BASEOS_DISP_SYS": str(disp_sys),
                    "BASEOS_DISPDBG": str(dispdbg),
                    "BASEOS_ASOUND_CARDS": str(cards),
                    "BASEOS_AMIXER": str(fake_amixer),
                    "BASEOS_STATE": str(tmp / "wake-state"),
                    "BASEOS_HDMI_WAIT_STEPS": "2",
                    "BASEOS_HDMI_WAIT_STEP_SECS": "0.01",
                    "BASEOS_HDMI_SETTLE_SECS": "0",
                    "BASEOS_HDMI_UNBLANK_SECS": "0",
                    "BASEOS_HPD_STEP_SECS": "0.02",
                }
            )
            subprocess.run([systemctl, "suspend"], env=env_wake, check=True)
            sleeper.wait(timeout=5)
            assert sleeper.returncode is not None, "baseos-suspend must signal pocket-ui for LCD return"
            assert (run_dir / "hdmi-switch").read_text(encoding="utf-8").strip() == "lcd"
        finally:
            if sleeper.poll() is None:
                sleeper.kill()
                sleeper.wait()

        def wake(extcon_now: str, later: "str | None", disp: str, switch_dir_ok: bool = True) -> "tuple[bool, str]":
            """One sleep and wake; HPD reads `extcon_now` at once and `later` 0.1 s after the wake. True when pocket-ui
            was stopped, and the switch it was asked for."""
            for f in ("hdmi-switch", "hdmi-switch.tmp"):
                (run_dir / f).unlink(missing_ok=True)
            for _ in range(100):
                if not lock.exists():
                    break
                time.sleep(0.05)
            (extcon / "state").write_text(extcon_now + "\n", encoding="utf-8")
            disp_sys.write_text(disp, encoding="utf-8")
            ui = subprocess.Popen(["sleep", "30"])
            try:
                (run_dir / "pocket-ui.pid").write_text(f"{ui.pid}\n", encoding="utf-8")
                if not switch_dir_ok:
                    (run_dir / "hdmi-switch.tmp").mkdir()  # the request cannot be written, as on a full /tmp
                with spawn_group([systemctl, "suspend"], env=env_wake) as t:
                    if later is not None:
                        time.sleep(0.1)
                        (extcon / "state").write_text(later + "\n", encoding="utf-8")
                    t.wait(timeout=10)
                    try:
                        ui.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        pass
                    stopped = ui.poll() is not None
                    asked = ""
                    f = run_dir / "hdmi-switch"
                    if f.is_file():
                        asked = f.read_text(encoding="utf-8").strip()
                    return stopped, asked
            finally:
                if ui.poll() is None:
                    ui.kill()
                    ui.wait()
                if (run_dir / "hdmi-switch.tmp").is_dir():
                    (run_dir / "hdmi-switch.tmp").rmdir()

        on_tv = "screen 0:\n\thdmi output mode(10)\tfps:60.0\t1920x1080\n"
        on_panel = "screen 0:\n\tlcd output\tbacklight( 50)\tfps:60.0\t 640x 480\n"
        # Right after resume the kernel says extcon 0 until its detect thread runs; a TV that stays plugged in
        # must not look like an unplug (Beta 2 stopped pocket-ui at once).
        assert wake("HDMI=0", "HDMI=1", on_tv) == (False, ""), "a short extcon=0 after resume is no unplug"
        # The TV output lost in sleep with the cable still in (on before, off after): asked for again.
        lost = tmp / "hdmi-lost"
        count = tmp / "hdmi-lost-count"
        make_exec(lost, f"""#!/bin/sh
case "$1" in
  active) n=$(cat "{count}" 2>/dev/null || echo 0); echo $((n + 1)) >"{count}"; [ "$n" = 0 ] ;;
  connected) grep -q 'HDMI=1' "{extcon}/state" ;;
  *) exit 0 ;;
esac
""")
        saved = env_wake.get("BASEOS_HDMI_CMD")
        env_wake["BASEOS_HDMI_CMD"] = str(lost)
        assert wake("HDMI=1", None, on_panel) == (True, "hdmi")
        if saved is None:
            del env_wake["BASEOS_HDMI_CMD"]
        else:
            env_wake["BASEOS_HDMI_CMD"] = saved
        # The request cannot be written (full /tmp): pocket-ui keeps running, no crash handling in start.sh.
        assert wake("HDMI=0", None, on_tv, switch_dir_ok=False)[0] is False, "TERM only after the request is in place"


def test_timedatectl_and_licences() -> None:
    with tempfile.TemporaryDirectory(prefix="baseos-td-") as td:
        tmp = Path(td)
        fake_td = tmp / "timedatectl"
        make_exec(
            fake_td,
            """#!/bin/sh
case "$*" in
  *"-p NTP "*) echo yes ;;
  *"-p NTPSynchronized "*) echo yes ;;
  *) exit 1 ;;
esac
""",
        )
        env = os.environ.copy()
        env["BASEOS_TIMEDATECTL"] = str(fake_td)
        td_shim = str(DEPLOY / "hwroot" / "usr" / "bin" / "timedatectl")
        out = subprocess.check_output([td_shim, "show", "-p", "NTP", "-p", "NTPSynchronized"], env=env, text=True)
        assert "NTP=yes\n" in out and "NTPSynchronized=yes\n" in out, out

    mit = (DEPLOY / "LICENCES" / "BaseOS-MIT.txt").read_text(encoding="utf-8")
    gpl = (DEPLOY / "LICENCES" / "NOTICE-GPL.txt").read_text(encoding="utf-8")
    assert "MIT License" in mit and "Prashant Vaibhav" in mit
    assert "GPL-3.0" in gpl and "GPL-2.0" in gpl


def test_hdmi_hotplug_and_audio_routing() -> None:
    with tempfile.TemporaryDirectory(prefix="baseos-hdmi-") as td:
        tmp = Path(td)
        hdmi_shim = str(DEPLOY / "hwroot" / "usr" / "bin" / "baseos-hdmi")
        vol_shim = str(DEPLOY / "hwroot" / "usr" / "bin" / "volume")
        tmpl = str(DEPLOY / "asoundrc")
        asound = tmp / "home" / ".asoundrc"
        missing = tmp / "absent"
        sh = ["busybox", "sh"] if (ASH and shutil.which("busybox")) else ["/bin/sh"]

        def run_hdmi(args: list[str], env: dict) -> subprocess.CompletedProcess:
            return subprocess.run(sh + [hdmi_shim] + args, env=env, capture_output=True, text=True, timeout=15)

        # 1. Absent HDMI sysfs: zero crash, refuses HDMI switch cleanly, audiocodec fallback
        env_absent = os.environ.copy()
        env_absent.update(
            {
                "BASEOS_HDMI_EXTCON": str(missing / "extcon"),
                "BASEOS_HDMI_SWITCH": str(missing / "switch"),
                "BASEOS_DISP_SYS": str(missing / "disp_sys"),
                "BASEOS_DISPDBG": str(missing / "dispdbg"),
                "BASEOS_ASOUND_CARDS": str(missing / "cards"),
                "BASEOS_HW": str(missing / "brick-hw"),
            }
        )
        assert run_hdmi(["connected"], env_absent).returncode != 0
        assert run_hdmi(["ready"], env_absent).returncode != 0
        assert run_hdmi(["audio-route"], env_absent).stdout.strip() == "audiocodec"
        res_abs = run_hdmi(["switch", "hdmi", str(asound), tmpl], env_absent)
        assert res_abs.returncode != 0, "refuse HDMI switch when sysfs/cable absent"
        assert 'slave.pcm "pocket_codec"' in asound.read_text(encoding="utf-8")

        # 2. Live HDMI extcon + switch fallback + dispdbg + stateful mock brick-hw + ahubhdmi card
        extcon = tmp / "extcon"
        extcon.mkdir()
        (extcon / "state").write_text("HDMI=1\n", encoding="utf-8")
        switch_hdmi = tmp / "switch-hdmi-state"
        switch_hdmi.write_text("0\n", encoding="utf-8")
        dispdbg = tmp / "dispdbg"
        dispdbg.mkdir()
        for f in ("name", "command", "param", "start"):
            (dispdbg / f).write_text("", encoding="utf-8")
        disp_sys = tmp / "disp_sys"
        disp_sys.write_text("screen 0:\n\tlcd output\tbacklight( 50)\tfps:60.0\t 640x 480\n", encoding="utf-8")
        fb_blank = tmp / "fb_blank"
        fb_blank.write_text("0\n", encoding="utf-8")
        fb_size_file = tmp / "fb_size"
        fb_size_file.write_text("640x480\n", encoding="utf-8")
        cards = tmp / "cards"
        cards.write_text(
            " 0 [audiocodec     ]: audiocodec - audiocodec\n"
            " 2 [ahubhdmi       ]: ahubhdmi - ahubhdmi\n",
            encoding="utf-8",
        )
        amixer_log = tmp / "amixer.log"
        fake_amixer = tmp / "amixer"
        make_exec(fake_amixer, f'#!/bin/sh\necho "$*" >>"{amixer_log}"\nexit 0\n')
        hw_log = tmp / "hw.log"
        fake_hw = tmp / "brick-hw"
        make_exec(
            fake_hw,
            f"""#!/bin/sh
echo "HW $*" >>"{hw_log}"
case "${{1:-}}" in
  fb-clear|bl-set) exit 0 ;;
  fb-size) cat "{fb_size_file}" ; exit 0 ;;
  fb-resize)
    if [ "${{MOCK_FB_RESIZE_FAIL:-0}}" = 1 ] && [ "$2" = 1280 ]; then exit 1; fi
    if [ "${{MOCK_FB_RESIZE_STALE:-0}}" != 1 ]; then printf '%sx%s\\n' "$2" "$3" >"{fb_size_file}"; fi
    exit 0
    ;;
  disp-layer)
    if [ "${{MOCK_DISP_LAYER_FAIL:-0}}" = 1 ] && [ "$2" = 1280 ]; then exit 1; fi
    exit 0
    ;;
esac
exit 0
""",
        )
        env_live = os.environ.copy()
        env_live.update(
            {
                "BASEOS_HDMI_EXTCON": str(extcon),
                "BASEOS_HDMI_SWITCH": str(switch_hdmi),
                "BASEOS_DISP_SYS": str(disp_sys),
                "BASEOS_DISPDBG": str(dispdbg),
                "BASEOS_FB_BLANK": str(fb_blank),
                "BASEOS_ASOUND_CARDS": str(cards),
                "BASEOS_AMIXER": str(fake_amixer),
                "BASEOS_HW": str(fake_hw),
                "BASEOS_STATE": str(tmp / "state"),
                "BASEOS_RUN": str(tmp / "run-live"),
                "BASEOS_TARGET": "rg35xxplus",
                "BASEOS_HDMI_WAIT_STEPS": "2",
                "BASEOS_HDMI_WAIT_STEP_SECS": "0.01",
                "BASEOS_HDMI_SETTLE_SECS": "0",
                "BASEOS_HDMI_UNBLANK_SECS": "0",
            }
        )
        assert run_hdmi(["connected"], env_live).returncode == 0
        assert run_hdmi(["ready"], env_live).returncode == 0
        assert run_hdmi(["active"], env_live).returncode != 0

        # Legacy switch/hdmi/state fallback when extcon reads 0
        (extcon / "state").write_text("HDMI=0\n", encoding="utf-8")
        switch_hdmi.write_text("1\n", encoding="utf-8")
        assert run_hdmi(["connected"], env_live).returncode == 0, "switch/hdmi/state fallback must detect HPD"
        switch_hdmi.write_text("0\n", encoding="utf-8")
        (extcon / "state").write_text("HDMI=1\n", encoding="utf-8")

        # Cable alone (picture still on LCD): sound stays on handheld, speaker NEVER muted.
        assert run_hdmi(["audio-route"], env_live).stdout.strip() == "audiocodec"
        assert run_hdmi(["sync-audio", str(asound), tmpl], env_live).returncode == 0
        assert 'slave.pcm "pocket_codec"' in asound.read_text(encoding="utf-8")
        subprocess.run(sh + [vol_shim, "75"], env=env_live, check=True)
        lcd_calls = amixer_log.read_text(encoding="utf-8")
        assert "sset SPK on" in lcd_calls and "sset SPK off" not in lcd_calls, lcd_calls
        assert "sset lineout volume 23" in lcd_calls, lcd_calls
        amixer_log.write_text("", encoding="utf-8")

        # Failure rollback 1: disp0 never reports hdmi output -> rolls back to LCD (1 0), 640x480, backlight, pocket_codec, SPK on!
        hw_log.write_text("", encoding="utf-8")
        res_fail_disp = run_hdmi(["switch", "hdmi", str(asound), tmpl], env_live)
        assert res_fail_disp.returncode != 0, res_fail_disp.stdout
        assert (dispdbg / "param").read_text(encoding="utf-8") == "1 0", "must roll dispdbg back to LCD"
        assert fb_size_file.read_text(encoding="utf-8").strip() == "640x480"
        assert fb_blank.read_text(encoding="utf-8").strip() == "0", "fb0 must be unblanked after rollback"
        assert 'slave.pcm "pocket_codec"' in asound.read_text(encoding="utf-8")
        assert "sset SPK on" in amixer_log.read_text(encoding="utf-8")
        assert "HW bl-set " in hw_log.read_text(encoding="utf-8"), "rollback must restore LCD backlight"

        # Failure rollback 2: disp0 reports hdmi, but fb-resize 1280x720 fails -> rolls back to LCD!
        disp_sys.write_text("screen 0:\n\thdmi output mode(10)\tfps:60.0\t1920x1080\n", encoding="utf-8")
        hw_log.write_text("", encoding="utf-8")
        env_fb_fail = env_live.copy()
        env_fb_fail["MOCK_FB_RESIZE_FAIL"] = "1"
        assert run_hdmi(["switch", "hdmi", str(asound), tmpl], env_fb_fail).returncode != 0
        assert (dispdbg / "param").read_text(encoding="utf-8") == "1 0"
        assert "HW fb-resize 640 480" in hw_log.read_text(encoding="utf-8")
        assert 'slave.pcm "pocket_codec"' in asound.read_text(encoding="utf-8")

        # Failure rollback 3: fb-resize exits 0 but fb-size stays 640x480 (unverified) -> rolls back to LCD!
        fb_size_file.write_text("640x480\n", encoding="utf-8")
        env_fb_stale = env_live.copy()
        env_fb_stale["MOCK_FB_RESIZE_STALE"] = "1"
        assert run_hdmi(["switch", "hdmi", str(asound), tmpl], env_fb_stale).returncode != 0
        assert (dispdbg / "param").read_text(encoding="utf-8") == "1 0"
        assert 'slave.pcm "pocket_codec"' in asound.read_text(encoding="utf-8")

        # Failure rollback 4: disp-layer commit fails -> rolls back to LCD!
        fb_size_file.write_text("640x480\n", encoding="utf-8")
        env_layer_fail = env_live.copy()
        env_layer_fail["MOCK_DISP_LAYER_FAIL"] = "1"
        assert run_hdmi(["switch", "hdmi", str(asound), tmpl], env_layer_fail).returncode != 0
        assert (dispdbg / "param").read_text(encoding="utf-8") == "1 0"
        assert fb_size_file.read_text(encoding="utf-8").strip() == "640x480"
        assert 'slave.pcm "pocket_codec"' in asound.read_text(encoding="utf-8")

        # Verified HDMI switch: disp0 active + fb0 1280x720 + disp-layer committed twice + audio routed to ahubhdmi + speaker muted
        disp_sys.write_text("screen 0:\n\thdmi output mode(10)\tfps:60.0\t1920x1080\n", encoding="utf-8")
        hw_log.write_text("", encoding="utf-8")
        amixer_log.write_text("", encoding="utf-8")
        res_ok = run_hdmi(["switch", "hdmi", str(asound), tmpl], env_live)
        assert res_ok.returncode == 0, res_ok.stdout + res_ok.stderr
        assert (dispdbg / "name").read_text(encoding="utf-8") == "disp0"
        assert (dispdbg / "command").read_text(encoding="utf-8") == "switch"
        assert (dispdbg / "param").read_text(encoding="utf-8") == "4 10 0 0 0x4 0x101 0 0 0 8"
        assert (dispdbg / "start").read_text(encoding="utf-8") == "1"
        assert fb_size_file.read_text(encoding="utf-8").strip() == "1280x720"
        assert fb_blank.read_text(encoding="utf-8").strip() == "0"
        hw_lines = hw_log.read_text(encoding="utf-8").splitlines()
        assert "HW fb-clear" in hw_lines and "HW fb-resize 1280 720" in hw_lines, hw_lines
        assert hw_lines.count("HW disp-layer 1280 720 1920 1080") == 2, hw_lines
        assert 'slave.pcm "pocket_hdmi"' in asound.read_text(encoding="utf-8")
        vol_calls = amixer_log.read_text(encoding="utf-8")
        assert "sset SPK off" in vol_calls and "sset LINEOUT off" not in vol_calls, vol_calls

        # Native 720p60 mode option (`BASEOS_HDMI_MODE=720p` -> mode 5, out=1280x720)
        disp_sys.write_text("screen 0:\n\thdmi output mode(5)\tfps:60.0\t1280x 720\n", encoding="utf-8")
        hw_log.write_text("", encoding="utf-8")
        env_720p = env_live.copy()
        env_720p["BASEOS_HDMI_MODE"] = "720p"
        assert run_hdmi(["switch", "hdmi", str(asound), tmpl], env_720p).returncode == 0
        assert (dispdbg / "param").read_text(encoding="utf-8") == "4 5 0 0 0x4 0x101 0 0 0 8"
        assert hw_log.read_text(encoding="utf-8").splitlines().count("HW disp-layer 1280 720 1280 720") == 2

        # Unplug HDMI -> switches back to LCD + 640x480 + backlight + audiocodec dmix + SPK on
        (extcon / "state").write_text("HDMI=0\n", encoding="utf-8")
        disp_sys.write_text("screen 0:\n\tlcd output\tbacklight( 50)\tfps:60.0\t 640x 480\n", encoding="utf-8")
        amixer_log.write_text("", encoding="utf-8")
        hw_log.write_text("", encoding="utf-8")
        assert run_hdmi(["connected"], env_live).returncode != 0
        assert run_hdmi(["audio-route"], env_live).stdout.strip() == "audiocodec"
        assert run_hdmi(["switch", "lcd", str(asound), tmpl], env_live).returncode == 0
        assert (dispdbg / "param").read_text(encoding="utf-8") == "1 0"
        assert fb_size_file.read_text(encoding="utf-8").strip() == "640x480"
        assert 'slave.pcm "pocket_codec"' in asound.read_text(encoding="utf-8")
        assert "sset SPK on" in amixer_log.read_text(encoding="utf-8")
        assert "HW bl-set " in hw_log.read_text(encoding="utf-8")
        assert run_hdmi(["lcd-ok"], env_live).returncode == 0

        # The way back counts only with proof: fb0 left at the TV's size, or disp0 still on the TV, is a failed restore
        # (start.sh then keeps the TV or says so loudly), never "restored".
        fb_size_file.write_text("1280x720\n", encoding="utf-8")
        res = run_hdmi(["switch", "lcd", str(asound), tmpl], env_fb_stale)
        assert res.returncode != 0 and "LCD not confirmed: fb0 is '1280x720'" in res.stdout + res.stderr, res.stdout + res.stderr
        assert "LCD restore NOT confirmed" in res.stdout + res.stderr
        assert run_hdmi(["lcd-ok"], env_live).returncode != 0
        fb_size_file.write_text("640x480\n", encoding="utf-8")
        disp_sys.write_text("screen 0:\n\thdmi output mode(10)\tfps:60.0\t1920x1080\n", encoding="utf-8")
        assert run_hdmi(["lcd-ok"], env_live).returncode != 0
        disp_sys.write_text("screen 0:\n\tlcd output\tbacklight( 50)\tfps:60.0\t 640x 480\n", encoding="utf-8")
        assert run_hdmi(["lcd-ok"], env_live).returncode == 0
        missing = env_live.copy()
        missing["BASEOS_DISP_SYS"] = str(tmp / "no-disp-sys")
        assert run_hdmi(["lcd-ok"], missing).returncode != 0, "a missing status file proves nothing"

        # 3. Booting an RG28XX through start.sh:
        #    (a) Default ON with cable connected & verified 1280x720 -> drops turn, probes 1280x720 GL, pocket_hdmi
        #    (b) Opt-out POCKET_BASEOS_HDMI=0 -> keeps turn, never touches dispdbg, pocket_codec
        #    (c) Default ON with fb-resize failure -> rolls back cleanly to 480x640 + turn + pocket_codec
        #    (d) Stale HDMI active on unplugged boot -> restores LCD 640x480 + pocket_codec before bridge starts
        def boot_device(name: str, target: str, extra: dict, *, on_tv: bool = False) -> tuple:
            card, mock_bin, rootfs, _ = setup_mock_card(tmp / name)
            try:
                fb_sz = tmp / f"{name}-fbsize"
                fb_sz.write_text("480x640\n" if target == "rg28xx" else "640x480\n", encoding="utf-8")
                env_boot = card_env(
                    tmp,
                    mock_bin,
                    rootfs,
                    target,
                    name,
                    BASEOS_HDMI_EXTCON=str(extcon),
                    BASEOS_HDMI_SWITCH=str(switch_hdmi),
                    BASEOS_DISP_SYS=str(disp_sys),
                    BASEOS_DISPDBG=str(dispdbg),
                    BASEOS_FB_BLANK=str(fb_blank),
                    BASEOS_ASOUND_CARDS=str(cards),
                    BASEOS_AMIXER=str(fake_amixer),
                    BASEOS_HDMI_WAIT_STEPS="2",
                    BASEOS_HDMI_WAIT_STEP_SECS="0.01",
                    BASEOS_HDMI_SETTLE_SECS="0",
                    BASEOS_HDMI_UNBLANK_SECS="0",
                    MOCK_FB_SIZE_FILE=str(fb_sz),
                )
                env_boot["POCKETUI_TV_OUTPUT"] = "stale"
                env_boot.update(extra)
                res = boot(card, env_boot)
                assert res.returncode == 0, (name, res.returncode, res.stderr, boot_log(card)[-800:])
                captured = json.loads(Path(env_boot["MOCK_ENV_OUT"]).read_text(encoding="utf-8"))
                assert captured.get("POCKETUI_TV_OUTPUT") == ("FB-0" if on_tv else None), name
                lines = mock_lines(env_boot)
                fb_lines = [l for l in lines if l.startswith("POCKET_FB ")]
                egl_lines = [l for l in lines if l.startswith("BRICK_EGL ")]
                assert len(fb_lines) >= 1, lines
                card_asound = (card / "pocket-ui" / "storage" / "home" / ".asoundrc").read_text(encoding="utf-8")
                return lines, fb_lines, egl_lines, card_asound, boot_log(card), fb_sz.read_text(encoding="utf-8").strip()
            finally:
                rootfs.chmod(0o755)

        # (a) Default ON with cable connected & verified 1280x720
        (extcon / "state").write_text("1\n", encoding="utf-8")
        disp_sys.write_text("screen 0:\n\thdmi output mode(10)\tfps:60.0\t1920x1080\n", encoding="utf-8")
        for f in ("name", "command", "param", "start"):
            (dispdbg / f).write_text("", encoding="utf-8")
        _, fb_lines, egl_lines, card_asound, blog, got_sz = boot_device("hdmi-boot-default-on", "rg28xx", {}, on_tv=True)
        assert "--turn" not in fb_lines[0] and "--panel" not in fb_lines[0], fb_lines
        assert egl_lines == ["BRICK_EGL --probe --window fbdev --size 1280x720"], egl_lines
        assert (dispdbg / "start").read_text(encoding="utf-8") == "1"
        assert got_sz == "1280x720"
        assert 'slave.pcm "pocket_hdmi"' in card_asound
        assert "switched output to 1280x720" in blog, blog

        # (b) Opt-out POCKET_BASEOS_HDMI=0 keeps built-in portrait LCD untouched
        disp_sys.write_text("screen 0:\nlcd output(480x640)\n", encoding="utf-8")
        for f in ("name", "command", "param", "start"):
            (dispdbg / f).write_text("", encoding="utf-8")
        _, fb_lines, egl_lines, card_asound, blog, _ = boot_device("hdmi-boot-optout", "rg28xx", {"POCKET_BASEOS_HDMI": "0"})
        assert "--turn ccw" in fb_lines[0] and "--panel 480x640" in fb_lines[0], fb_lines
        assert not egl_lines, "turned RG28XX stays on CPU copy"
        assert (dispdbg / "start").read_text(encoding="utf-8") == "", "opt-out must not touch dispdbg when LCD is active"
        assert 'slave.pcm "pocket_codec"' in card_asound
        assert "POCKET_BASEOS_HDMI=0" in blog, blog

        # (c) Cable connected, but fb-resize fails -> automatic rollback to 480x640 portrait LCD + audiocodec
        disp_sys.write_text("screen 0:\n\thdmi output mode(10)\tfps:60.0\t1920x1080\n", encoding="utf-8")
        _, fb_lines, _, card_asound, blog, got_sz = boot_device(
            "hdmi-boot-rollback", "rg28xx", {"MOCK_FB_RESIZE_FAIL": "1"}
        )
        assert "--turn ccw" in fb_lines[0] and "--panel 480x640" in fb_lines[0], fb_lines
        assert (dispdbg / "param").read_text(encoding="utf-8") == "1 0"
        assert got_sz == "480x640"
        assert 'slave.pcm "pocket_codec"' in card_asound
        assert "did not switch cleanly" in blog, blog

        # (d) Stale HDMI output at boot with NO cable connected -> automatically restored to built-in LCD
        (extcon / "state").write_text("0\n", encoding="utf-8")
        disp_sys.write_text("screen 0:\n\thdmi output mode(10)\tfps:60.0\t1920x1080\n", encoding="utf-8")
        _, fb_lines, _, card_asound, blog, got_sz = boot_device("hdmi-boot-stale", "rg35xxplus", {})
        assert (dispdbg / "param").read_text(encoding="utf-8") == "1 0"
        assert got_sz == "640x480"
        assert 'slave.pcm "pocket_codec"' in card_asound
        assert "left on HDMI with no cable" in blog, blog

        # 4. Runtime hotplug disconnect-revert & failed-plug anti-loop latch through start.sh
        card, mock_bin, rootfs, app = setup_mock_card(tmp / "hotplug-unplug")
        try:
            # Plug in from LCD, then unplug from HDMI, all within one launcher process.
            run_count = tmp / "hotplug-count"
            make_exec(
                app / "bin" / "pocket-ui",
                f"""#!/usr/bin/env python3
import os, signal, sys, time
from pathlib import Path
cnt_file = Path("{run_count}")
n = int(cnt_file.read_text()) if cnt_file.exists() else 0
n += 1
cnt_file.write_text(str(n))
with open(os.environ["MOCK_LOG"], "a") as f:
    seats = Path(os.environ["BASEOS_RUN"], "view/tmp/pocket-core.effective-players.json")
    if seats.exists():
        f.write("UI_RUN stale seats\\n")
    if n == 2:
        seats.write_text('{{"dock_prefer_external": true}}')
    f.write(f"UI_RUN {{n}} {{os.environ.get('POCKETUI_TV_OUTPUT', 'absent')}}\\n")
if n <= 2:
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    time.sleep(0.15)
    Path("{disp_sys}").write_text("screen 0:\\n" + ("hdmi output mode(10)\\n" if n == 1 else "lcd output(480x640)\\n"))
    Path("{extcon}/state").write_text("HDMI=1\\n" if n == 1 else "HDMI=0\\n")
    time.sleep(10)
    sys.exit(99)
sys.exit(0)
""",
            )
            (extcon / "state").write_text("HDMI=0\n", encoding="utf-8")
            disp_sys.write_text("screen 0:\nlcd output(480x640)\n", encoding="utf-8")
            fb_sz = tmp / "hotplug-fbsize"
            fb_sz.write_text("480x640\n", encoding="utf-8")
            env_hp = card_env(
                tmp,
                mock_bin,
                rootfs,
                "rg28xx",
                "hp-unplug",
                BASEOS_HDMI_EXTCON=str(extcon),
                BASEOS_HDMI_SWITCH=str(switch_hdmi),
                BASEOS_DISP_SYS=str(disp_sys),
                BASEOS_DISPDBG=str(dispdbg),
                BASEOS_FB_BLANK=str(fb_blank),
                BASEOS_ASOUND_CARDS=str(cards),
                BASEOS_AMIXER=str(fake_amixer),
                BASEOS_HDMI_WAIT_STEPS="2",
                BASEOS_HDMI_WAIT_STEP_SECS="0.01",
                BASEOS_HDMI_SETTLE_SECS="0",
                BASEOS_HDMI_UNBLANK_SECS="0",
                BASEOS_HDMI_POLL_SECS="0.1",
                BASEOS_HDMI_DEBOUNCE_SECS="0.05",
                MOCK_FB_SIZE_FILE=str(fb_sz),
            )
            res_hp = boot(card, env_hp)
            assert res_hp.returncode == 0, (res_hp.returncode, res_hp.stderr, boot_log(card)[-1200:])
            lines = mock_lines(env_hp)
            ui_runs = [l for l in lines if l.startswith("UI_RUN ")]
            fb_lines = [l for l in lines if l.startswith("POCKET_FB ")]
            assert ui_runs == ["UI_RUN 1 absent", "UI_RUN 2 FB-0", "UI_RUN 3 absent"], ui_runs
            assert len(fb_lines) == 3, fb_lines
            assert "--turn" not in fb_lines[1] and "--panel" not in fb_lines[1], fb_lines
            for line in (fb_lines[0], fb_lines[2]):
                assert "--turn ccw" in line and "--panel 480x640" in line, line
            assert fb_sz.read_text(encoding="utf-8").strip() == "480x640"
            assert (dispdbg / "param").read_text(encoding="utf-8") == "1 0"
            assert 'slave.pcm "pocket_codec"' in (card / "pocket-ui" / "storage" / "home" / ".asoundrc").read_text(encoding="utf-8")
            assert not (card / "pocket-ui" / "storage" / ".config" / "pocket-ui" / "baseos-gl-off").exists(), "HDMI hotplug must not latch baseos-gl-off"
            assert (tmp / "run-hp-unplug" / "fast-ends").read_text(encoding="utf-8").strip() == "0", "HDMI hotplug must not count as a fast crash"
            blog = boot_log(card)
            assert "hotplug change detected -> switching to lcd" in blog, blog
            assert "HDMI: returned from the TV; built-in screen (480x640) confirmed" in blog, blog
        finally:
            rootfs.chmod(0o755)

        # 5. Runtime hotplug plug-in failure rolls back to LCD and stays latched (no retry loop while cable stays plugged)
        card, mock_bin, rootfs, app = setup_mock_card(tmp / "hotplug-fail")
        try:
            run_count = tmp / "hotplug-fail-count"
            make_exec(
                app / "bin" / "pocket-ui",
                f"""#!/usr/bin/env python3
import os, signal, sys, time
from pathlib import Path
cnt_file = Path("{run_count}")
n = int(cnt_file.read_text()) if cnt_file.exists() else 0
n += 1
cnt_file.write_text(str(n))
with open(os.environ["MOCK_LOG"], "a") as f:
    f.write(f"UI_RUN {{n}}\\n")
signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
if n == 1:
    # Plug cable in while running on LCD
    time.sleep(0.15)
    Path("{extcon}/state").write_text("HDMI=1\\n")
    time.sleep(10)
    sys.exit(99)
# Second run stays alive long enough to prove watcher stays latched and does NOT re-trigger while cable stays 1
time.sleep(0.5)
sys.exit(0)
""",
            )
            (extcon / "state").write_text("HDMI=0\n", encoding="utf-8")
            disp_sys.write_text("screen 0:\n\tlcd output\tbacklight( 50)\tfps:60.0\t 640x 480\n", encoding="utf-8")
            fb_sz = tmp / "hotplug-fail-fbsize"
            fb_sz.write_text("640x480\n", encoding="utf-8")
            env_hpf = card_env(
                tmp,
                mock_bin,
                rootfs,
                "rg35xxplus",
                "hp-fail",
                BASEOS_HDMI_EXTCON=str(extcon),
                BASEOS_HDMI_SWITCH=str(switch_hdmi),
                BASEOS_DISP_SYS=str(disp_sys),
                BASEOS_DISPDBG=str(dispdbg),
                BASEOS_FB_BLANK=str(fb_blank),
                BASEOS_ASOUND_CARDS=str(cards),
                BASEOS_AMIXER=str(fake_amixer),
                BASEOS_HDMI_WAIT_STEPS="2",
                BASEOS_HDMI_WAIT_STEP_SECS="0.01",
                BASEOS_HDMI_SETTLE_SECS="0",
                BASEOS_HDMI_UNBLANK_SECS="0",
                BASEOS_HDMI_POLL_SECS="0.1",
                BASEOS_HDMI_DEBOUNCE_SECS="0.05",
                MOCK_FB_SIZE_FILE=str(fb_sz),
                MOCK_FB_RESIZE_FAIL="1",
            )
            res_hpf = boot(card, env_hpf)
            assert res_hpf.returncode == 0, (res_hpf.returncode, res_hpf.stderr, boot_log(card)[-1200:])
            ui_runs = [l for l in mock_lines(env_hpf) if l.startswith("UI_RUN ")]
            assert ui_runs == ["UI_RUN 1", "UI_RUN 2"], f"failed plug must latch and never loop: {ui_runs}"
            assert fb_sz.read_text(encoding="utf-8").strip() == "640x480"
            assert 'slave.pcm "pocket_codec"' in (card / "pocket-ui" / "storage" / "home" / ".asoundrc").read_text(encoding="utf-8")
            assert "HDMI: hotplug switch failed, rolled back; built-in screen (640x480) confirmed" in boot_log(card), boot_log(card)
        finally:
            rootfs.chmod(0o755)


def test_zip_install_and_start_bios_seeding() -> None:
    with tempfile.TemporaryDirectory(prefix="baseos-zip-") as td:
        tmp = Path(td)
        # 1. start.sh seeds Roms/bios from nested app/bios-data/bios on first boot and skips on second boot
        card, mock_bin, rootfs, app = setup_mock_card(tmp / "seed-card")
        try:
            (app / "RELEASE").write_text("0.12.2-test\n", encoding="utf-8")
            (app / "bios-data" / "bios" / "PPSSPP").mkdir(parents=True)
            (app / "bios-data" / "bios" / "scummvm").mkdir(parents=True)
            (app / "bios-data" / "bios" / "PPSSPP" / "ppge_atlas.zim").write_bytes(b"psp-atlas")
            (app / "bios-data" / "bios" / "scummvm" / "scummmodern.zip").write_bytes(b"scumm-theme")

            log_file = tmp / "seed.log"
            env_out = tmp / "seed-env.json"
            env = os.environ.copy()
            env.update(
                {
                    "BASEOS_TARGET": "rg35xxsp",
                    "BASEOS_WIFI": "0",
                    "BASEOS_RUN": str(tmp / "seed-run"),
                    "BASEOS_ROOT": str(rootfs),
                    "BASEOS_UNSHARE": str(mock_bin / "unshare"),
                    "BASEOS_MOUNT": str(mock_bin / "mount"),
                    "BASEOS_CHROOT": str(mock_bin / "chroot"),
                    "MOCK_LOG": str(log_file),
                    "MOCK_ENV_OUT": str(env_out),
                }
            )
            subprocess.run(["/bin/sh", str(card / "System" / "launch_frontend.sh")], cwd=str(card), env=env, check=True, timeout=15)
            assert (card / "Roms" / "bios" / "PPSSPP" / "ppge_atlas.zim").read_bytes() == b"psp-atlas"
            assert (card / "Roms" / "bios" / "scummvm" / "scummmodern.zip").read_bytes() == b"scumm-theme"
            assert (card / "Roms" / "bios" / ".pocket-ui-data").read_text(encoding="utf-8").strip() == "0.12.2-test"
            first_seeds = [l for l in log_file.read_text(encoding="utf-8").splitlines() if l.startswith("SEED_DATA ")]
            assert len(first_seeds) == 1, first_seeds

            # Second boot with matching marker skips seeding
            log_file.write_text("", encoding="utf-8")
            subprocess.run(["/bin/sh", str(card / "System" / "launch_frontend.sh")], cwd=str(card), env=env, check=True, timeout=15)
            second_seeds = [l for l in log_file.read_text(encoding="utf-8").splitlines() if l.startswith("SEED_DATA ")]
            assert len(second_seeds) == 0, f"second boot should skip already-seeded BIOS data: {second_seeds}"
            exported_env = json.loads(env_out.read_text(encoding="utf-8"))
            assert exported_env.get("POCKETUI_PPSSPP_ASSETS") == str(app / "bios-data" / "bios" / "PPSSPP"), exported_env

            # Symlinked parent bios-data directory must never be seeded from or exported as POCKETUI_PPSSPP_ASSETS.
            outside = tmp / "outside-bios-data"
            (outside / "PPSSPP").mkdir(parents=True)
            (outside / "PPSSPP" / "ppge_atlas.zim").write_bytes(b"evil-atlas")
            shutil.rmtree(app / "bios-data")
            (app / "bios-data").symlink_to(outside)
            (card / "Roms" / "bios" / ".pocket-ui-data").unlink()
            log_file.write_text("", encoding="utf-8")
            env_out.unlink()
            subprocess.run(["/bin/sh", str(card / "System" / "launch_frontend.sh")], cwd=str(card), env=env, check=True, timeout=15)
            sym_seeds = [l for l in log_file.read_text(encoding="utf-8").splitlines() if l.startswith("SEED_DATA ")]
            assert len(sym_seeds) == 0, f"symlinked bios-data must not trigger seeding: {sym_seeds}"
            sym_env = json.loads(env_out.read_text(encoding="utf-8"))
            assert "POCKETUI_PPSSPP_ASSETS" not in sym_env, f"symlinked bios-data must not export POCKETUI_PPSSPP_ASSETS: {sym_env}"
        finally:
            rootfs.chmod(0o755)

        # 2. Standalone ZIP packager installs filtered PPSSPP and ScummVM assets into app/bios-data ONLY
        #    (never under Roms/bios in the ZIP, so extracting over an existing card preserves player files).
        stage_app = tmp / "stage-app"
        (stage_app / "bin").mkdir(parents=True)
        (stage_app / "bin" / "pocket-ui").write_bytes(b"ELF-mock")
        # An older staged app still carries its nested bios-data/bios: it must not end up in the ZIP a second time
        # (start.sh would seed it into Roms/bios/bios).
        (stage_app / "bios-data" / "bios" / "PPSSPP").mkdir(parents=True)
        (stage_app / "bios-data" / "bios" / "PPSSPP" / "ppge_atlas.zim").write_bytes(b"old-psp-atlas")
        stage_bios = tmp / "stage-bios"
        (stage_bios / "bios" / "PPSSPP" / "flash0" / "font").mkdir(parents=True)
        (stage_bios / "bios" / "PPSSPP" / "debugger").mkdir(parents=True)
        (stage_bios / "bios" / "PPSSPP" / "ppge_atlas.zim").write_bytes(b"psp-atlas")
        (stage_bios / "bios" / "PPSSPP" / "flash0" / "font" / "ltn0.pgf").write_bytes(b"psp-font")
        (stage_bios / "bios" / "PPSSPP" / "font_atlas.zim").write_bytes(b"excluded-ui-atlas")
        (stage_bios / "bios" / "PPSSPP" / "debugger" / "index.html").write_bytes(b"excluded-debugger")
        (stage_bios / "bios" / "scummvm").mkdir(parents=True)
        (stage_bios / "bios" / "scummvm" / "scummmodern.zip").write_bytes(b"scumm-theme")

        out_zip = tmp / "pocket-ui-baseos-h700-test.zip"
        subprocess.run(
            [
                "/bin/sh",
                str(DEPLOY / "pack-zip.sh"),
                "--app",
                str(stage_app),
                "--bios",
                str(stage_bios),
                "--out",
                str(out_zip),
                "--version",
                "0.12.2-zip",
            ],
            check=True,
        )
        with zipfile.ZipFile(out_zip) as zf:
            names = set(zf.namelist())
            for req in (
                "System/launch_frontend.sh",
                "pocket-ui/app/start.sh",
                "pocket-ui/start.sh",
                "pocket-ui/app/BASEOS-PORT",
                "pocket-ui/app/asoundrc",
                "pocket-ui/app/hwroot/usr/bin/baseos-hdmi",
                "pocket-ui/app/bios-data/PPSSPP/ppge_atlas.zim",
                "pocket-ui/app/bios-data/PPSSPP/flash0/font/ltn0.pgf",
                "pocket-ui/app/bios-data/scummvm/scummmodern.zip",
            ):
                assert req in names, f"missing {req} in ZIP"
            for forbidden in (
                "Roms/bios/PPSSPP/ppge_atlas.zim",
                "Roms/bios/PPSSPP/flash0/font/ltn0.pgf",
                "Roms/bios/scummvm/scummmodern.zip",
                "Roms/bios/.pocket-ui-data",
                "pocket-ui/app/bios-data/PPSSPP/font_atlas.zim",
                "pocket-ui/app/bios-data/PPSSPP/debugger/index.html",
            ):
                assert forbidden not in names, f"forbidden {forbidden} in ZIP"
            assert zf.read("pocket-ui/start.sh") == (ROOT / "deploy" / "brick" / "boot.sh").read_bytes()
            assert zf.read("pocket-ui/app/BASEOS-PORT") == b"1\n"
            stale = sorted(n for n in names if n.startswith("pocket-ui/app/bios-data/bios/"))
            assert not stale, f"stale nested bios-data in ZIP: {stale}"
            assert zf.read("pocket-ui/app/bios-data/PPSSPP/ppge_atlas.zim") == b"psp-atlas"


def card_env(tmp: Path, mock_bin: Path, rootfs: Path, target: str, tag: str, **extra: str) -> dict:
    env = os.environ.copy()
    env.update(
        {
            "BASEOS_TARGET": target,
            "BASEOS_PANEL_ROTATION_CCW": "90" if target == "rg28xx" else "0",
            "BASEOS_VERSION": "1.6.0",
            "BASEOS_WIFI": "0",
            "BASEOS_RUN": str(tmp / f"run-{tag}"),
            "BASEOS_ROOT": str(rootfs),
            "BASEOS_UNSHARE": str(mock_bin / "unshare"),
            "BASEOS_MOUNT": str(mock_bin / "mount"),
            "BASEOS_CHROOT": str(mock_bin / "chroot"),
            "BASEOS_SPLASH": str(mock_bin / "baseos-splash"),
            "BASEOS_TF2_FILE": str(tmp / "no-tf2"),
            "BASEOS_FAIL_HOLD": "0",
            "BASEOS_AMIXER": str(mock_bin / "amixer"),
            "BASEOS_APLAY": str(mock_bin / "aplay"),
            "BASEOS_ASOUND_CARDS": str(tmp / "asound-cards"),
            "BASEOS_SYSVIPC": str(tmp / "no-sysvipc"),
            "BASEOS_BT_CTRL": str(tmp / "no-bt-ctrl"),
            "BASEOS_RANDOM_SEED": str(tmp / "random-seed"),
            "MOCK_LOG": str(tmp / f"mock-{tag}.log"),
            "MOCK_ENV_OUT": str(tmp / f"env-{tag}.json"),
        }
    )
    if ASH:
        ash = tmp / "ash-path"
        if not (ash / "sh").exists():
            ash.mkdir(exist_ok=True)
            (ash / "sh").symlink_to(shutil.which("busybox"))
        env["PATH"] = f"{ash}:{env['PATH']}"
        env["MOCK_SH"] = str(ash / "sh")
    env.update(extra)
    return env


def boot(card: Path, env: dict, entry: "Path | None" = None) -> subprocess.CompletedProcess:
    """One BaseOS frontend session: launch_frontend.sh (or another entry) as BaseOS runs it."""
    script = entry or card / "System" / "launch_frontend.sh"
    shell = [env["MOCK_SH"]] if ASH else ["/bin/sh"]
    return subprocess.run(shell + [str(script)], cwd=str(card), env=env, capture_output=True, text=True, timeout=60)


def mock_lines(env: dict) -> list:
    path = Path(env["MOCK_LOG"])
    return path.read_text(encoding="utf-8").splitlines() if path.exists() else []


def boot_log(card: Path) -> str:
    return (card / "pocket-ui" / "logs" / "boot.log").read_text(encoding="utf-8")


def test_gl_default_probe_escape_hatch_and_cpu_fallback() -> None:
    with tempfile.TemporaryDirectory(prefix="baseos-gl-") as td:
        tmp = Path(td)
        card, mock_bin, rootfs, app = setup_mock_card(tmp)
        try:
            # 1. Escape hatch: POCKET_BASEOS_GL=0 never probes and never asks pocket-fb for GL.
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "off", POCKET_BASEOS_GL="0")
            assert boot(card, env).returncode == 0
            lines = mock_lines(env)
            assert not [l for l in lines if l.startswith("BRICK_EGL ")], lines
            fb = [l for l in lines if l.startswith("POCKET_FB ")]
            assert len(fb) == 1 and "--gl" not in fb[0], fb
            assert "GL: off (POCKET_BASEOS_GL=0)" in boot_log(card)

            # 2. A failing probe: CPU copy, the UI still starts.
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "probe-fail", MOCK_EGL_RC="14")
            assert boot(card, env).returncode == 0
            fb = [l for l in mock_lines(env) if l.startswith("POCKET_FB ")]
            assert len(fb) == 1 and "--gl" not in fb[0], fb
            assert "GL: Mali fbdev probe failed (exit 14), CPU copy" in boot_log(card)
            assert any(l.startswith("UI_RAN") for l in mock_lines(env))

            # 3. A probe that hangs is stopped after its time limit: CPU copy.
            env = card_env(tmp, mock_bin, rootfs, "rg35xxh", "probe-hang", MOCK_EGL_HANG="1", BASEOS_GL_PROBE_SECS="1")
            t0 = time.monotonic()
            assert boot(card, env).returncode == 0
            assert time.monotonic() - t0 < 20
            assert "GL: probe still running after 1 s, stopped; CPU copy" in boot_log(card)
            fb = [l for l in mock_lines(env) if l.startswith("POCKET_FB ")]
            assert len(fb) == 1 and "--gl" not in fb[0], fb

            # 4. Probe passes, but the GL bridge dies at once: the same start retries with the CPU copy, and later starts of
            #    this version skip the probe (baseos-gl-off names it).
            env = card_env(tmp, mock_bin, rootfs, "rgcubexx", "gl-bridge-dies", MOCK_FB="die-gl")
            assert boot(card, env).returncode == 0
            fb = [l for l in mock_lines(env) if l.startswith("POCKET_FB ")]
            assert len(fb) == 2 and "--gl" in fb[0] and "--gl" not in fb[1], fb
            assert any(l.startswith("UI_RAN") for l in mock_lines(env))
            gl_off = card / "pocket-ui" / "storage" / ".config" / "pocket-ui" / "baseos-gl-off"
            assert gl_off.read_text(encoding="utf-8").strip() == "0.12.1-beta.2"
            env = card_env(tmp, mock_bin, rootfs, "rgcubexx", "gl-remembered")
            assert boot(card, env).returncode == 0
            assert not [l for l in mock_lines(env) if l.startswith("BRICK_EGL ")]
            assert "GL: the GL bridge failed with 0.12.1-beta.2 on this card before" in boot_log(card)
            # The next version (an update) tries the GPU again.
            (app / "RELEASE").write_text("0.12.1-beta.3\n", encoding="utf-8")
            env = card_env(tmp, mock_bin, rootfs, "rgcubexx", "gl-next-version")
            assert boot(card, env).returncode == 0
            assert [l for l in mock_lines(env) if l.startswith("BRICK_EGL ")]
            (app / "RELEASE").write_text("0.12.1-beta.2\n", encoding="utf-8")
        finally:
            rootfs.chmod(0o755)


def test_second_boot_skips_probe_and_copies_and_bluetooth_only_on_radio_boards() -> None:
    with tempfile.TemporaryDirectory(prefix="baseos-cache-") as td:
        tmp = Path(td)
        card, mock_bin, rootfs, app = setup_mock_card(tmp)
        try:
            d = card / "pocket-ui"
            gl_ok = d / "storage" / ".config" / "pocket-ui" / "baseos-gl-ok"
            es_cfg = d / "storage" / ".config" / "emulationstation" / "es_systems.cfg"
            asoundrc = d / "storage" / "home" / ".asoundrc"
            # 1. First start: the Mali probe runs, passes and is remembered for this version, model, BaseOS and screen.
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "first")
            assert boot(card, env).returncode == 0
            lines = mock_lines(env)
            assert [l for l in lines if l.startswith("BRICK_EGL ")], lines
            assert gl_ok.read_text(encoding="utf-8").strip() == "0.12.1-beta.2|rg40xxv/rg40xx-v|1.6.0|640x480"
            fb = [l for l in lines if l.startswith("POCKET_FB ")]
            assert len(fb) == 1 and "--gl" in fb[0] and "--no-save-fb" in fb[0].split() and "--sockets-first" in fb[0].split(), fb
            log = boot_log(card)
            marks = [l.split("BOOT_MARK ")[1].split()[0] for l in log.splitlines() if "BOOT_MARK " in l]
            assert marks == ["start_enter", "rng_ready", "mounts_ready", "hdmi_done", "gl_ready", "fb_ready", "ui_exec"], marks
            # The random generator is made ready from the kept seed before anything of the UI starts.
            assert lines.index(f"BRICK_HW seed-rng {tmp / 'random-seed'}") < min(
                i for i, l in enumerate(lines) if l.startswith(("POCKET_FB ", "UI_RAN", "BRICK_EGL "))), lines
            assert "BOOT_MARK rng_ready rc=0" in log and "seed-rng: mock, the generator is ready" in log
            assert all(l.startswith("[+") for l in log.splitlines() if "BOOT_MARK " in l)
            assert es_cfg.read_text(encoding="utf-8") == "<systemList/>\n" and asoundrc.is_file()
            # 2. Second start: no probe, GL straight away, es_systems.cfg and .asoundrc untouched (their time stamps hold,
            #    so pocket-ui's library cache keyed on es_systems.cfg holds too).
            os.utime(es_cfg, (1_000_000_000, 1_000_000_000))
            os.utime(asoundrc, (1_000_000_000, 1_000_000_000))
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "second")
            assert boot(card, env).returncode == 0
            lines = mock_lines(env)
            assert not [l for l in lines if l.startswith("BRICK_EGL ")], lines
            fb = [l for l in lines if l.startswith("POCKET_FB ")]
            assert len(fb) == 1 and "--gl" in fb[0], fb
            assert "GL: Mali fbdev passed before with this version and screen, no probe" in boot_log(card)
            assert es_cfg.stat().st_mtime == 1_000_000_000 and asoundrc.stat().st_mtime == 1_000_000_000
            # 3. A changed es_systems.cfg (an update) is copied again.
            (app / "es_systems.cfg").write_text("<systemList><system/></systemList>\n", encoding="utf-8")
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "changed")
            assert boot(card, env).returncode == 0
            assert es_cfg.read_text(encoding="utf-8") == "<systemList><system/></systemList>\n"
            assert asoundrc.stat().st_mtime == 1_000_000_000
            # 4. Another BaseOS version probes again; a failing probe forgets the pass.
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "new-baseos", BASEOS_VERSION="1.6.1", MOCK_EGL_RC="14")
            assert boot(card, env).returncode == 0
            assert [l for l in mock_lines(env) if l.startswith("BRICK_EGL ")]
            assert not gl_ok.exists()
            # 5. A remembered pass whose GL bridge then dies: the pass is forgotten with the CPU copy.
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "pass-again")
            assert boot(card, env).returncode == 0 and gl_ok.exists()
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "bridge-dies", MOCK_FB="die-gl")
            assert boot(card, env).returncode == 0
            assert not [l for l in mock_lines(env) if l.startswith("BRICK_EGL ")]
            assert not gl_ok.exists()

            # 6. Bluetooth: pocket-ui's service is linked into its hardware root only where the board has a radio and
            #    BaseOS has its parts; RG28XX and RG35XX 2024 never get a Bluetooth row.
            for name in ("bt-ctrl", "bt-ctl", "bt-daemon"):
                make_exec(tmp / name, "#!/bin/sh\nexit 0\n")
            bt = {"BASEOS_BT_CTRL": str(tmp / "bt-ctrl"), "BASEOS_BT_CTL": str(tmp / "bt-ctl"),
                  "BASEOS_BT_DAEMON": str(tmp / "bt-daemon")}
            links = ("brick-bluetooth", "brick-bluetoothctl")
            env = card_env(tmp, mock_bin, rootfs, "rg35xxplus", "bt-plus", **bt)
            assert boot(card, env).returncode == 0
            hw = tmp / "run-bt-plus" / "hwroot" / "usr" / "bin"
            assert all((hw / n).is_symlink() for n in links), sorted(x.name for x in hw.iterdir())
            assert "Bluetooth: none" not in boot_log(card).split("=== BaseOS boot: target=rg35xxplus")[-1]
            env = card_env(tmp, mock_bin, rootfs, "rg28xx", "bt-28", **bt)
            assert boot(card, env).returncode == 0
            hw = tmp / "run-bt-28" / "hwroot" / "usr" / "bin"
            assert not any((hw / n).exists() or (hw / n).is_symlink() for n in links)
            assert (hw / "volume").is_symlink()
            assert "Bluetooth: none on rg28xx" in boot_log(card)
            (card / "pocket-ui" / "device").write_text("rg35xx-2024\n", encoding="utf-8")
            env = card_env(tmp, mock_bin, rootfs, "rg35xxplus", "bt-2024", **bt)
            assert boot(card, env).returncode == 0
            hw = tmp / "run-bt-2024" / "hwroot" / "usr" / "bin"
            assert not any((hw / n).exists() or (hw / n).is_symlink() for n in links)
            (card / "pocket-ui" / "device").unlink()
            # A Plus whose BaseOS lacks the Bluetooth parts: no row either.
            env = card_env(tmp, mock_bin, rootfs, "rg35xxplus", "bt-none")
            assert boot(card, env).returncode == 0
            hw = tmp / "run-bt-none" / "hwroot" / "usr" / "bin"
            assert not any((hw / n).exists() or (hw / n).is_symlink() for n in links)
        finally:
            rootfs.chmod(0o755)


def own_processes(tag: str) -> list:
    """Running processes whose command line names this test's folder (mocks and the service under test)."""
    found = []
    for pid in os.listdir("/proc"):
        if not pid.isdigit() or int(pid) == os.getpid():
            continue
        try:
            cmd = Path("/proc", pid, "cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace")
        except OSError:
            continue
        if tag in cmd:
            found.append(f"{pid}: {cmd}")
    return found


def wait_until(check, secs: float) -> bool:
    end = time.monotonic() + secs
    while time.monotonic() < end:
        if check():
            return True
        time.sleep(0.1)
    return check()


@contextlib.contextmanager
def _usr1_client(mark: Path):
    """Stands in for a running udhcpc: SIGUSR1 leaves `mark` and ends it. Its `sleep` goes with it."""
    ready = mark.with_name(mark.name + "-ready")
    ready.unlink(missing_ok=True)
    with spawn_group(["/bin/sh", "-c", f'trap "touch {mark}; exit 0" USR1; sleep 10 & touch {ready}; wait $!']) as proc:
        assert wait_until(ready.exists, 10), "the stand-in never came up"
        yield proc


def _end_own(tag: str) -> None:
    end_all(lambda: [int(line.split(":")[0]) for line in own_processes(tag)])


def _stop_and_end(stop, tag: str) -> None:
    """Asks a service to stop and ends what is left of it, also when the stop fails or hangs."""
    try:
        stop()
    finally:
        _end_own(tag)


@contextlib.contextmanager
def _file_says(path: Path, data: bytes):
    """`path` holds `data` for the block, then again what it held before, also after a failed check."""
    before = path.read_bytes()
    path.write_bytes(data)
    try:
        yield
    finally:
        path.write_bytes(before)


def _kill_once(cmd: list, env: dict, reached) -> None:
    """Starts a program and ends its whole group with SIGKILL once `reached` says so; it is gone also when that never comes."""
    with spawn_group(cmd, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as p:
        assert wait_until(reached, 10), "it never got there"
        os.killpg(p.pid, signal.SIGKILL)
        p.wait(timeout=5)


def test_a_failing_step_leaves_nothing_behind() -> None:
    """The stand-ins above when a check fails or a service hangs: no process runs on into the next test, and a service's pid file
    names the service again, so it can still be stopped."""
    with tempfile.TemporaryDirectory(prefix="baseos-cleanup-") as td:
        tmp = Path(td)

        def children(pid: int) -> list:
            return [int(p) for p in Path("/proc", str(pid), "task", str(pid), "children").read_text().split()]

        # The udhcpc stand-in ends by its signal, or a check fails while it still waits: its `sleep` never stays.
        for signalled in (True, False):
            left = []
            try:
                with _usr1_client(tmp / "usr1") as p:
                    left = children(p.pid)
                    assert left, "no child to leave behind"
                    if signalled:
                        p.send_signal(signal.SIGUSR1)
                        assert p.wait(timeout=5) == 0 and (tmp / "usr1").exists()
                    raise InterruptedError
            except InterruptedError:
                pass
            still = [x for x in left if is_running(x)]
            end_all(lambda: [x for x in still if is_running(x)])
            assert not still, (signalled, "the stand-in's sleep runs on")

        # A program that never gets where it should be killed.
        make_exec(tmp / "stuck", f'#!/bin/sh\nsleep 60 &\necho $! >"{tmp}/stuck.child"\nwait\n')
        real, polls = wait_until, []
        try:
            globals()["wait_until"] = lambda check, secs: real(lambda: polls.append(1) or check(), 0.5)
            _kill_once([str(tmp / "stuck")], dict(os.environ), lambda: False)
        except AssertionError as e:
            assert "never got there" in str(e), e
        else:
            raise AssertionError("a step that never came must fail the test")
        finally:
            globals()["wait_until"] = real
        child = int((tmp / "stuck.child").read_text())
        ran_on = is_running(child)
        end_all(lambda: [child] if is_running(child) else [])
        assert not ran_on, "its child runs on"

        # A stop that hangs until its time is up.
        make_exec(tmp / "service", "#!/bin/sh\nwhile :; do sleep 0.05; done\n")
        with spawn_group([str(tmp / "service")]) as service:
            try:
                _stop_and_end(lambda: subprocess.run(["sleep", "5"], timeout=0.2), str(tmp))
            except subprocess.TimeoutExpired:
                pass
            else:
                raise AssertionError("the stop that hangs is reported")
            assert wait_until(lambda: not is_running(service.pid), 1), "the service runs on after a stop that hangs"

        # A check that fails while the pid file names another process.
        pid_file = tmp / "service.pid"
        pid_file.write_bytes(b"4242")
        try:
            with _file_says(pid_file, b"999999"):
                assert pid_file.read_bytes() == b"999999"
                raise InterruptedError
        except InterruptedError:
            pass
        assert pid_file.read_bytes() == b"4242", "the service's own pid is back"


def test_bluetooth_service_headset_sleep_and_stop() -> None:
    for shell in _shells():
        with tempfile.TemporaryDirectory(prefix="baseos-bt-") as td:
            tmp = Path(td)
            log = tmp / "calls.log"
            # The service starts itself again by its own path: the shell under test goes in its first line. pocket-ui
            # reaches it through a link in its hardware root, as on the device.
            svc = tmp / "app" / "brick-bluetooth"
            svc.parent.mkdir()
            body = (DEPLOY / "hwroot" / "usr" / "bin" / "brick-bluetooth").read_text(encoding="utf-8")
            make_exec(svc, "#!" + " ".join(shell) + "\n" + body.split("\n", 1)[1])
            link = tmp / "hwroot" / "brick-bluetooth"
            link.parent.mkdir()
            link.symlink_to(svc)
            hci = tmp / "hci0"
            make_exec(tmp / "setBluetooth.sh", f'#!/bin/sh\necho "ATTACH $*" >>"{log}"\necho "rtk_hciattach: firmware loaded"\n[ -e "{tmp}/no-chip" ] || mkdir -p "{hci}"\n')
            make_exec(tmp / "systemctl", f'#!/bin/sh\necho "SYSTEMCTL $*" >>"{log}"\n')
            make_exec(tmp / "rfkill", f'#!/bin/sh\necho "RFKILL $*" >>"{log}"\n')
            make_exec(tmp / "hciconfig", f'#!/bin/sh\necho "HCICONFIG $*" >>"{log}"\n')
            make_exec(tmp / "pidof", f"""#!/bin/sh
case "$1" in
  bluetoothd) [ -e "{tmp}/daemon-up" ] ;;
  dbus-daemon) [ -e "{tmp}/dbus-up" ] ;;
  *) exit 1 ;;
esac
""")
            make_exec(tmp / "dbus-daemon", f'#!/bin/sh\necho "DBUS $*" >>"{log}"\n: >"{tmp}/dbus-up"\n')
            make_exec(tmp / "bluetoothd", f"""#!/bin/sh
echo "BLUETOOTHD $*" >>"{log}"
if [ -e "{tmp}/daemon-dies" ]; then echo "bluetoothd[1]: Unable to get on D-Bus" >&2; exit 1; fi
echo "bluetoothd[1]: Bluetooth daemon 5.66" >&2
: >"{tmp}/daemon-up"
trap 'rm -f "{tmp}/daemon-up"; exit 0' TERM
while :; do sleep 1; done
""")
            make_exec(tmp / "bluetoothctl", f"""#!/bin/sh
echo "CTL $*" >>"{log}"
case "$1" in
  --agent) while IFS= read -r l; do [ "$l" = default-agent ] && echo "Default agent request successful"; done; exit 0 ;;
  power) if [ -e "{tmp}/blocked" ]; then echo "Failed to set power on: org.bluez.Error.Blocked"; else echo "Changing power $2 succeeded"; fi ;;
  show) if [ -e "{tmp}/blocked" ]; then echo "Powered: no"; else echo "Powered: yes"; fi ;;
  devices) [ -e "{tmp}/connected" ] && printf "Device 00:00:5E:00:53:01 Pad\\nDevice AA:BB:CC:DD:EE:FF Phones$(cat "{tmp}/connected")" ;;
  info) [ "$2" = AA:BB:CC:DD:EE:FF ] && printf 'Device %s\\n\\tConnected: yes\\n\\tUUID: Audio Sink (0000110b-0000-1000-8000-00805f9b34fb)\\n' "$2" ;;
  connect) echo "Connection successful" ;;
esac
exit 0
""")
            make_exec(tmp / "bluealsa", "#!/bin/sh\nwhile :; do sleep 1; done\n")
            make_exec(tmp / "volume", f'#!/bin/sh\necho "VOLUME $*" >>"{log}"\n')
            bus = tmp / "system_bus_socket"
            sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            sock.bind(str(bus))
            sock.close()
            run, state = tmp / "run", tmp / "state"
            card_logs = tmp / "card-logs"
            card_logs.mkdir()
            btlog, bootlog = card_logs / "bluetooth.log", card_logs / "boot.log"
            dbus_pid = tmp / "dbus.pid"
            env = os.environ.copy()
            env.update({
                "BASEOS_RUN": str(run), "BASEOS_STATE": str(state), "BASEOS_BT_HCI": str(hci),
                "BASEOS_BT_CTRL": str(tmp / "setBluetooth.sh"), "BASEOS_SYSTEMCTL": str(tmp / "systemctl"),
                "BASEOS_BT_CTL": str(tmp / "bluetoothctl"), "BASEOS_BLUEALSA": str(tmp / "bluealsa"),
                "BASEOS_BT_DAEMON": str(tmp / "bluetoothd"), "BASEOS_DBUS_DAEMON": str(tmp / "dbus-daemon"),
                "BASEOS_DBUS_PIDFILE": str(dbus_pid), "BASEOS_RFKILL": str(tmp / "rfkill"),
                "BASEOS_HCICONFIG": str(tmp / "hciconfig"),
                "BASEOS_BT_BUS": str(bus), "BASEOS_PIDOF": str(tmp / "pidof"), "BASEOS_VOLUME_CMD": str(tmp / "volume"),
                "BASEOS_BT_HCI_WAIT": "2", "POCKETUI_DEVICE": "rg40xx-v", "BASEOS_BLUETOOTH": "1",
                "BASEOS_BT_LOG": str(btlog), "BASEOS_LOG": str(bootlog),
            })

            def bt(*args: str, timeout_s: int = 90, **extra: str) -> subprocess.CompletedProcess:
                e = dict(env, **extra)
                return subprocess.run([str(link), *args], env=e, capture_output=True, text=True, timeout=timeout_s)

            def calls() -> list:
                return log.read_text(encoding="utf-8").splitlines() if log.exists() else []

            def card_log() -> str:
                return btlog.read_text(encoding="utf-8") if btlog.exists() else ""

            def down() -> bool:
                return not own_processes(str(tmp)) and not (tmp / "daemon-up").exists()

            try:
                # Which boards have it at all.
                assert bt("available").returncode == 0
                assert bt("available", POCKETUI_DEVICE="rg28xx").returncode == 1
                assert bt("available", POCKETUI_DEVICE="rg35xx-2024").returncode == 1
                assert bt("available", BASEOS_BLUETOOTH="0").returncode == 1
                assert bt("available", BASEOS_BT_CTRL=str(tmp / "missing")).returncode == 1
                assert bt("available", BASEOS_BT_DAEMON=str(tmp / "missing")).returncode == 1
                res = bt("start", POCKETUI_DEVICE="rg28xx")
                assert res.returncode == 1 and "no Bluetooth on rg28xx" in res.stdout and not calls()

                # Start: the radio switch, the chip, D-Bus (a pid file of a bus that is gone removed first), bluetoothd
                # in the foreground with its messages kept, the agent, BlueALSA; Settings' "on" is kept for the next boot.
                dbus_pid.write_text("4242\n", encoding="utf-8")
                res = bt("start")
                assert res.returncode == 0, (shell, res.stdout, res.stderr, (run / "bluetooth" / "service.log").read_text())
                assert (state / "bluetooth-on").exists() and bt("status").returncode == 0
                c = calls()
                assert c.index("RFKILL unblock bluetooth") < c.index("ATTACH all") < c.index("DBUS --system"), c
                assert c.index("DBUS --system") < c.index(f"BLUETOOTHD -n") < c.index("CTL --agent NoInputNoOutput"), c
                assert "HCICONFIG hci0 up" in c and not [x for x in c if x.startswith("SYSTEMCTL")], c
                assert not dbus_pid.exists()
                assert "Default agent request successful" in (run / "bluetooth" / "agent.log").read_text(encoding="utf-8")
                assert "Bluetooth daemon 5.66" in (run / "bluetooth" / "daemon.log").read_text(encoding="utf-8")
                # Every step in the card's log, readable after a restart.
                cl = card_log()
                for step in ("=== start on rg40xx-v", "rfkill: bluetooth unblocked", "attaching the chip",
                             "chip attached (hci0)", "pid file of a D-Bus that is gone", "system D-Bus started",
                             "bluetoothd started", "adapter powered on", "ready"):
                    assert step in cl, (step, cl)
                # A second start while it runs is fine and starts nothing twice.
                assert bt("start").returncode == 0 and calls().count("BLUETOOTHD -n") == 1
                # Headphones connect: the sound goes to them (route file) and their volume follows the player's.
                (tmp / "hci0:256").mkdir()
                (tmp / "connected").write_text("\\n", encoding="utf-8")
                route = run / "bt-audio"
                assert wait_until(lambda: route.exists() and route.read_text().strip() == "AA:BB:CC:DD:EE:FF", 10), calls()
                assert wait_until(lambda: "VOLUME bt" in calls(), 5), calls()
                assert bt("audio").stdout.strip() == "AA:BB:CC:DD:EE:FF"
                assert "sound to the headphones AA:BB:CC:DD:EE:FF" in card_log()
                # They disconnect: back to the speaker. And again, with bluetoothctl's answer cut off before its last newline.
                (tmp / "connected").unlink()
                assert wait_until(lambda: not route.exists(), 10)
                (tmp / "connected").write_text("", encoding="utf-8")
                assert wait_until(route.exists, 10), "the headset on an unfinished last line"

                # Sleep: everything down, the chip powered off, "on" kept and the headset asked back afterwards.
                res = bt("sleep")
                assert res.returncode == 0, res.stderr
                assert (run / "bluetooth" / "reconnect").read_text().strip() == "AA:BB:CC:DD:EE:FF"
                assert (state / "bluetooth-on").exists() and not route.exists() and bt("status").returncode != 0
                assert "CTL power off" in calls(), calls()
                assert wait_until(down, 8), own_processes(str(tmp))
                assert "stopped" in card_log()
                assert bt("start").returncode == 0
                assert wait_until(lambda: "CTL connect AA:BB:CC:DD:EE:FF" in calls(), 5), calls()
                assert wait_until(lambda: "connected again after sleep" in card_log(), 5), card_log()
                assert not (run / "bluetooth" / "reconnect").exists()

                # Stop (Settings off): down, and "on" forgotten.
                assert bt("stop").returncode == 0
                assert not (state / "bluetooth-on").exists() and bt("status").returncode != 0
                assert wait_until(down, 8), own_processes(str(tmp))

                # A start that was killed left its lock behind (pocket-ui's timeout ends the whole group): the next start
                # takes it over instead of ending at once without a word.
                lock = run / "bluetooth" / "start.lock"
                lock.mkdir()
                dead = subprocess.Popen(["true"]); dead.wait()
                (lock / "pid").write_text(f"{dead.pid}\n", encoding="utf-8")
                res = bt("start")
                assert res.returncode == 0, (res.stdout, res.stderr, card_log())
                assert "left its lock" in card_log() and not lock.exists()
                assert bt("stop").returncode == 0 and wait_until(down, 8)
                # The lock of an older version (no pid inside) too.
                lock.mkdir()
                assert bt("start").returncode == 0 and not lock.exists()
                assert bt("stop").returncode == 0 and wait_until(down, 8)

                # The service just started still carries this shell's command line until it runs: start waits for the
                # child it made instead of calling that a failure. Here the child is held before it runs by its log (a pipe
                # nobody reads for 2 s), as a slow fork on the device would hold it.
                slog = run / "bluetooth" / "service.log"
                slog.unlink()
                os.mkfifo(slog)
                drained = []

                def drain() -> None:
                    time.sleep(2)
                    with open(slog, "rb") as r:
                        drained.append(r.read())

                reader = threading.Thread(target=drain, daemon=True)
                reader.start()
                try:
                    res = bt("start", timeout_s=30)
                    assert res.returncode == 0, (res.stdout, res.stderr, card_log())
                    assert bt("stop").returncode == 0 and wait_until(down, 8), own_processes(str(tmp))
                    reader.join(10)
                finally:
                    if not drained:
                        try:
                            os.close(os.open(slog, os.O_RDONLY | os.O_NONBLOCK))
                        except OSError:
                            pass
                    slog.unlink()

                # bluetoothd that ends at once: the reason and its own last words on the card, one line in boot.log.
                (tmp / "daemon-dies").write_text("", encoding="utf-8")
                res = bt("start")
                assert res.returncode == 1 and "start failed" in res.stderr, (res.stdout, res.stderr)
                cl = card_log()
                assert "FAILED: bluetoothd ended right after its start" in cl, cl
                assert "last lines of daemon.log" in cl and "Unable to get on D-Bus" in cl, cl
                assert "Bluetooth did not start: bluetoothd ended right after its start" in bootlog.read_text(encoding="utf-8")
                assert not (state / "bluetooth-on").exists() and wait_until(down, 8)
                (tmp / "daemon-dies").unlink()

                # A radio that refuses to power on: bluetoothctl's own answer lands in the card's log.
                (tmp / "blocked").write_text("", encoding="utf-8")
                res = bt("start")
                assert res.returncode == 1, (res.stdout, res.stderr)
                cl = card_log()
                assert "FAILED: the adapter did not power on" in cl and "org.bluez.Error.Blocked" in cl, cl
                assert wait_until(down, 8), own_processes(str(tmp))
                (tmp / "blocked").unlink()

                # A chip that never attaches: start says so and leaves nothing running and no "on".
                (tmp / "no-chip").write_text("", encoding="utf-8")
                shutil.rmtree(hci)
                res = bt("start")
                assert res.returncode == 1 and "start failed" in res.stderr, (res.stdout, res.stderr)
                assert "the chip did not attach" in res.stderr, res.stderr
                cl = card_log()
                assert "FAILED: the chip did not attach" in cl and "last lines of attach.log" in cl, cl
                assert "rtk_hciattach: firmware loaded" in cl, cl
                assert "Bluetooth did not start: the chip did not attach" in bootlog.read_text(encoding="utf-8")
                assert not (state / "bluetooth-on").exists() and not (run / "bluetooth" / "start.lock").exists()
                assert wait_until(down, 5), own_processes(str(tmp))

                # The card's log stays small: a big one is moved aside at the next start.
                btlog.write_text("x" * 300000, encoding="utf-8")
                bt("start")
                assert (card_logs / "bluetooth.log.old").exists() and btlog.stat().st_size < 100000

                # halt must never signal a live unrelated PID that happens to sit in service.pid.
                assert bt("stop").returncode == 0 and wait_until(down, 8)
                bystander = subprocess.Popen(["sleep", "60"], start_new_session=True)
                try:
                    (run / "bluetooth" / "service.pid").write_text(f"{bystander.pid}\n", encoding="utf-8")
                    assert bt("halt").returncode == 0
                    time.sleep(0.2)
                    assert bystander.poll() is None, (shell, "halt killed an unrelated PID from stale service.pid")
                finally:
                    bystander.kill()
                    bystander.wait()
            finally:
                _stop_and_end(lambda: bt("stop"), str(tmp))


def test_required_mounts_stop_before_the_ui_and_a_clean_restart_keeps_saves() -> None:
    with tempfile.TemporaryDirectory(prefix="baseos-mnt-") as td:
        tmp = Path(td)
        card, mock_bin, rootfs, app = setup_mock_card(tmp)
        try:
            state = card / "Saves" / "savestates" / "gba"
            state.mkdir(parents=True)
            (state / "Minish.pstate").write_bytes(b"state")
            cases = {
                "view": "pocket-view",
                "mnt": f"{rootfs}/mnt ",
                "storage": f"{card}/pocket-ui/storage ",
                "roms": f"{card}/Roms ",
                "saves": f"{card}/Saves/savestates ",
                "cores": f"{app}/cores ",
            }
            for tag, needle in cases.items():
                env = card_env(tmp, mock_bin, rootfs, "rg35xxplus", f"fail-{tag}", MOCK_MOUNT_FAIL=needle)
                res = boot(card, env)
                assert res.returncode == 3, (tag, res.returncode, boot_log(card)[-800:])
                lines = mock_lines(env)
                assert not [l for l in lines if l.startswith(("CHROOT", "UI_RAN", "POCKET_FB"))], (tag, lines)
                assert any(l.startswith("SPLASH --important -1 POCKET-UI: CARD MOUNT ERROR") for l in lines), (tag, lines)
                log = boot_log(card)
                assert "STOP: could not mount" in log and needle.strip() in log, (tag, log[-600:])
            # A folder that cannot be made stops too, before any mount.
            shutil.rmtree(card / "pocket-ui" / "storage", ignore_errors=True)
            (card / "pocket-ui").chmod(0o555)
            env = card_env(tmp, mock_bin, rootfs, "rg35xxplus", "fail-dir")
            res = boot(card, env)
            (card / "pocket-ui").chmod(0o755)
            assert res.returncode != 0 and not [l for l in mock_lines(env) if l.startswith("UI_RAN")]
            # Next start with everything in place: the UI starts and the earlier state is where it was.
            env = card_env(tmp, mock_bin, rootfs, "rg35xxplus", "ok")
            assert boot(card, env).returncode == 0
            assert any(l.startswith("UI_RAN") for l in mock_lines(env))
            assert (state / "Minish.pstate").read_bytes() == b"state"
            assert not (card / "Roms" / "savestates" / "gba").exists(), "no state ever landed under Roms/savestates"
            # A just-installed version that hits a mount error stops at once with 76 (boot.sh takes the previous back).
            pend = card / "pocket-ui" / "storage" / "pocket-ui"
            pend.mkdir(parents=True, exist_ok=True)
            (pend / "update-pending").write_text("0.12.1-beta.2", encoding="utf-8")
            env = card_env(tmp, mock_bin, rootfs, "rg35xxplus", "fail-pending",
                           MOCK_MOUNT_FAIL=f"{card}/Saves/savestates ", BASEOS_FAIL_HOLD="30")
            t0 = time.monotonic()
            res = boot(card, env, app / "start.sh")
            assert res.returncode == 76 and time.monotonic() - t0 < 10, res.returncode
            assert not [l for l in mock_lines(env) if l.startswith("SPLASH")]
            (pend / "update-pending").unlink()
        finally:
            rootfs.chmod(0o755)


def test_screen_bridge_failures_are_told_apart_and_never_start_the_ui() -> None:
    with tempfile.TemporaryDirectory(prefix="baseos-fb-") as td:
        tmp = Path(td)
        card, mock_bin, rootfs, app = setup_mock_card(tmp)
        try:
            outcomes = [
                ("rg35xxplus", "die", {"POCKET_BASEOS_GL": "0"}, "pocket-fb ended at once (exit 7)"),
                ("rg35xxplus", "one", {"POCKET_BASEOS_GL": "0", "BASEOS_FB_WAIT": "25"},
                 "pocket-fb did not come up within 0 s (Wayland ready, IPC missing)"),
                ("rg28xx", "die", {}, "pocket-fb ended at once (exit 7, panel 480x640 turned ccw)"),
            ]
            for target, mode, extra, line in outcomes:
                env = card_env(tmp, mock_bin, rootfs, target, f"{target}-{mode}", MOCK_FB=mode, **extra)
                res = boot(card, env)
                assert res.returncode == 3, (target, mode, res.returncode)
                lines = mock_lines(env)
                assert not [l for l in lines if l.startswith("UI_RAN") or (l.startswith("CHROOT ") and "/bin/pocket-ui" in l)], (target, mode, lines)
                assert any("SCREEN BRIDGE FAILED" in l for l in lines if l.startswith("SPLASH")), lines
                log = boot_log(card)
                assert f"STOP: {line}" in log, (line, log[-800:])
            assert "fb0 is 640x480, not the panel 480x640" in boot_log(card), "pocket-fb's own reason is in the log"
            env = card_env(tmp, mock_bin, rootfs, "rg35xxplus", "fb-ok", POCKET_BASEOS_GL="0")
            assert boot(card, env).returncode == 0
            assert "pocket-fb ready after" in boot_log(card)
            # Quick failed ends in a row: after three, the message instead of a fourth try in a tight loop.
            for i in range(3):
                env = card_env(tmp, mock_bin, rootfs, "rg35xxplus", "crashy", POCKET_BASEOS_GL="0", MOCK_UI_RC="139")
                res = boot(card, env)
                assert res.returncode == (139 if i < 2 else 3), (i, res.returncode)
            assert "STOP: pocket-ui ended 3 times in a row within 20 s (exit 139)" in boot_log(card)
            assert (tmp / "run-crashy" / "fast-ends").read_text().strip() == "3"
        finally:
            rootfs.chmod(0o755)


def test_radios_on_models_without_wifi() -> None:
    with tempfile.TemporaryDirectory(prefix="baseos-radio-") as td:
        tmp = Path(td)
        card, mock_bin, rootfs, app = setup_mock_card(tmp)
        try:
            net = tmp / "net"
            net.mkdir()
            wifi_env = {"BASEOS_WIFI": "1", "BASEOS_NET_CLASS": str(net), "BASEOS_WIFI_WAIT_BOOT": "1"}
            env = card_env(tmp, mock_bin, rootfs, "rg28xx", "rg28xx", **wifi_env)
            assert boot(card, env).returncode == 0
            assert "Wi-Fi: no radio on rg28xx" in boot_log(card)
            # The RG35XX 2024 boots the Plus image; pocket-ui/device names it once.
            (card / "pocket-ui" / "device").write_text("rg35xx-2024\n", encoding="utf-8")
            env = card_env(tmp, mock_bin, rootfs, "rg35xxplus", "rg2024", **wifi_env)
            assert boot(card, env).returncode == 0
            captured = json.loads(Path(env["MOCK_ENV_OUT"]).read_text(encoding="utf-8"))
            assert captured["POCKETUI_DEVICE"] == "rg35xx-2024" and captured["BASEOS_TARGET"] == "rg35xxplus"
            assert "Wi-Fi: no radio on rg35xx-2024" in boot_log(card)
            (card / "pocket-ui" / "device").write_text("anything-else\n", encoding="utf-8")
            env = card_env(tmp, mock_bin, rootfs, "rg35xxplus", "plus", **wifi_env)
            assert boot(card, env).returncode == 0
            captured = json.loads(Path(env["MOCK_ENV_OUT"]).read_text(encoding="utf-8"))
            assert captured["POCKETUI_DEVICE"] == "rg35xx-plus"
            assert "Wi-Fi: no radio" not in boot_log(card).split("=== BaseOS boot: target=rg35xxplus device=rg35xx-plus")[-1]
            # wifictl: switching Wi-Fi on without a radio fails with words, before pocket-ui's own 20 s limit.
            wifictl = str(DEPLOY / "hwroot" / "usr" / "bin" / "wifictl")
            wenv = os.environ.copy()
            wenv.update({"BASEOS_STATE": str(tmp / "wstate"), "BASEOS_NET_CLASS": str(net), "BRICK_WPA_SOCKETS": str(tmp / "wpa"),
                         "BRICK_RFKILL": str(tmp / "rfkill"), "BASEOS_WIFI_WAIT_ENABLE": "2",
                         "BASEOS_RUN": str(tmp / "wrun")})
            t0 = time.monotonic()
            res = subprocess.run([wifictl, "enable"], env=wenv, capture_output=True, text=True, timeout=30)
            assert res.returncode == 1 and "no Wi-Fi radio" in res.stderr, (res.returncode, res.stderr)
            assert time.monotonic() - t0 < 5
            # Boot in the background: a missing radio is no error.
            wenv["BASEOS_WIFI_WAIT_BOOT"] = "1"
            res = subprocess.run([wifictl, "boot"], env=wenv, capture_output=True, text=True, timeout=30)
            assert res.returncode == 0 and "no wlan0" in res.stderr, res.stderr
            # The default waits are long enough for a late 8821cs (boot) and short enough for the caller (enable).
            body = (DEPLOY / "hwroot" / "usr" / "bin" / "wifictl").read_text(encoding="utf-8")
            assert "BASEOS_WIFI_WAIT_BOOT:-120}" in body and "BASEOS_WIFI_WAIT_ENABLE:-30}" in body
        finally:
            rootfs.chmod(0o755)


def test_remote_access_and_tailscale_on_wifi_boards() -> None:
    """Remote access (the card's dropbear) and Tailscale (the official tailscaled) with the Brick card's helpers, linked
    only on boards with a Wi-Fi chip and with the programs on the card; systemctl reaches them like on the Brick."""
    # The very helpers the Brick card ships, byte for byte: a fix on one card is a fix on both.
    for name in ("brick-ssh", "brick-tailscale", "tailscale"):
        ours = (DEPLOY / "hwroot" / "usr" / "bin" / name).read_bytes()
        assert ours == (ROOT / "deploy" / "brick" / "hwroot" / "usr" / "bin" / name).read_bytes(), f"{name} differs from the Brick's"
    with tempfile.TemporaryDirectory(prefix="baseos-net-") as td:
        tmp = Path(td)
        card, mock_bin, rootfs, app = setup_mock_card(tmp)
        try:
            net = tmp / "net"
            net.mkdir()
            wifi = {"BASEOS_WIFI": "1", "BASEOS_NET_CLASS": str(net), "BASEOS_WIFI_WAIT_BOOT": "1"}
            names = ("brick-ssh", "brick-tailscale", "tailscale")

            def links(tag: str) -> dict:
                hw = tmp / f"run-{tag}" / "hwroot" / "usr" / "bin"
                return {n: (hw / n).is_symlink() for n in names}

            # A card without the programs (an older image seed): no rows that could not work.
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "net-nobins", **wifi)
            assert boot(card, env).returncode == 0
            assert links("net-nobins") == {n: False for n in names}
            # With them on a Wi-Fi board: all three in pocket-ui's hardware root, and the helpers' places in its environment.
            make_exec(app / "bin" / "dropbearmulti", "#!/bin/sh\nexit 0\n")
            make_exec(app / "bin" / "tailscale", "#!/bin/sh\nexit 0\n")
            make_exec(app / "bin" / "tailscaled", '#!/bin/sh\necho "TAILSCALED $*" >>"$MOCK_LOG"\nexit 1\n')
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "net-v", **wifi)
            assert boot(card, env).returncode == 0
            assert links("net-v") == {n: True for n in names}, links("net-v")
            run = tmp / "run-net-v"
            captured = json.loads(Path(env["MOCK_ENV_OUT"]).read_text(encoding="utf-8"))
            d = card / "pocket-ui"
            want = {"BRICK_APP": str(d / "app"), "BRICK_DATA": str(d), "BRICK_RUN": str(run),
                    "BRICK_STATE": str(d / "storage" / ".config" / "pocket-ui"), "BRICK_TS_HOSTNAME": "pocket-rg40xx-v",
                    "POCKETUI_TAILSCALE": str(run / "hwroot" / "usr" / "bin" / "tailscale"),
                    "POCKETUI_TAILSCALED_SOCKET": str(run / "tailscaled.sock"), "POCKETUI_TS_PROXY": "http://127.0.0.1:1055",
                    # Bluetooth's every step on the card, where a report picks it up (report::CARD_LOGS).
                    "BASEOS_BT_LOG": str(d / "logs" / "bluetooth.log")}
            for k, v in want.items():
                assert captured.get(k) == v, (k, captured.get(k), v)
            # Tailscale left on (tailscale.up=1, as Settings writes it) comes up again at boot, in the background.
            assert not [l for l in mock_lines(env) if l.startswith("TAILSCALED ")]
            cfg = d / "storage" / ".config" / "system" / "configs" / "system.cfg"
            cfg.parent.mkdir(parents=True, exist_ok=True)
            cfg.write_text("tailscale.up=1\n", encoding="utf-8")
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "net-up", **wifi)
            assert boot(card, env).returncode == 0
            assert wait_until(lambda: any(l.startswith("TAILSCALED ") and f"--socket={tmp / 'run-net-up' / 'tailscaled.sock'}" in l
                                          for l in mock_lines(env)), 30), mock_lines(env)
            cfg.unlink()
            # No Wi-Fi chip: neither on the RG28XX nor the RG35XX 2024, nor where BaseOS says there is no Wi-Fi.
            for target, tag, extra in (("rg28xx", "net-28", wifi), ("rg35xxplus", "net-nowifi", {"BASEOS_WIFI": "0"})):
                env = card_env(tmp, mock_bin, rootfs, target, tag, **extra)
                assert boot(card, env).returncode == 0
                assert links(tag) == {n: False for n in names}, (tag, links(tag))
            (d / "device").write_text("rg35xx-2024\n", encoding="utf-8")
            env = card_env(tmp, mock_bin, rootfs, "rg35xxplus", "net-2024", **wifi)
            assert boot(card, env).returncode == 0
            assert links("net-2024") == {n: False for n in names}
            (d / "device").unlink()
        finally:
            rootfs.chmod(0o755)

        # systemctl as pocket-ui asks it (remote::current, tailscale's page): sshd and tailscaled reach the card's helpers.
        hw = tmp / "shim"
        hw.mkdir()
        shim = hw / "systemctl"
        shutil.copy2(DEPLOY / "hwroot" / "usr" / "bin" / "systemctl", shim)
        log = tmp / "shim.log"
        for name in ("brick-ssh", "brick-tailscale"):
            make_exec(hw / name, f'#!/bin/sh\necho "{name} $*" >>"{log}"\n[ "$1" != status ] || [ -e "{tmp}/{name}.up" ]\n')
        env = dict(os.environ)
        shells = [["/bin/sh"]] + ([[shutil.which("busybox"), "sh"]] if shutil.which("busybox") else [])
        for shell in shells:
            def sc(*a: str) -> subprocess.CompletedProcess:
                return subprocess.run([*shell, str(shim), *a], env=env, capture_output=True, text=True, timeout=30)
            for unit, helper in (("sshd", "brick-ssh"), ("ssh", "brick-ssh"), ("dropbear", "brick-ssh"), ("tailscaled", "brick-tailscale")):
                (tmp / f"{helper}.up").unlink(missing_ok=True)
                r = sc("is-active", "--quiet", unit)
                assert r.returncode == 3 and r.stdout.strip() == "inactive", (shell, unit, r)
                (tmp / f"{helper}.up").write_text("", encoding="utf-8")
                r = sc("is-active", unit)
                assert r.returncode == 0 and r.stdout.strip() == "active", (shell, unit, r)
                log.write_text("", encoding="utf-8")
                assert sc("start", unit).returncode == 0 and sc("stop", unit).returncode == 0
                assert log.read_text(encoding="utf-8").splitlines() == [f"{helper} start", f"{helper} stop"], (unit, log.read_text())
            # A board where start.sh linked no helper: inactive and "did not work", never a pretend switch.
            for name in ("brick-ssh", "brick-tailscale"):
                (hw / name).unlink()
            assert sc("is-active", "sshd").returncode == 3 and sc("start", "sshd").returncode == 1
            assert sc("is-active", "tailscaled").returncode == 3 and sc("start", "tailscaled").returncode == 1
            for name in ("brick-ssh", "brick-tailscale"):
                make_exec(hw / name, f'#!/bin/sh\necho "{name} $*" >>"{log}"\n[ "$1" != status ] || [ -e "{tmp}/{name}.up" ]\n')


CARDS_HOOK = DEPLOY / "image" / "pocket-cards.sh"


def run_cards_hook(tmp: Path, sd_dev: str, tf1: Path, tf2: Path, seed: bool = False, seeded: bool = True,
                   fail_tf1_on_sd: bool = False, fail_move: str = "", tf2_p2: Path | None = None,
                   p2_corrupt: bool = False, sd_busy: bool = False, fail_remount: bool = False,
                   fail_tf1: bool = False, shell: list[str] | None = None):
    """pocket-cards.sh against folders standing in for the two cards: mounting a device links its folder."""
    sd = tmp / "sdcard"
    tf2_dir = tmp / "run" / "pocket-tf2"
    rocknix_dir = tmp / "run" / "pocket-rocknix-tf2"
    mark = tmp / "run" / "pocket-ui-tf2"
    rocknix_mark = tmp / "run" / "pocket-ui-rocknix-tf2"
    (tmp / "run").mkdir(parents=True, exist_ok=True)
    for d in (sd, tf2_dir, rocknix_dir, tmp / "run" / "peek"):
        if d.is_symlink():
            d.unlink()
        shutil.rmtree(d, ignore_errors=True)
    for m in (mark, rocknix_mark):
        if m.exists():
            m.unlink()
    devices = {"/dev/mmcblk0p7": tf1, "/dev/mmcblk1p1": tf2}
    sd.symlink_to(devices[sd_dev])
    mounts = tmp / "mounts"
    mounts.write_text(f"{sd_dev} {sd} vfat rw,noatime 0 0\n", encoding="utf-8")
    log = tmp / "mount.log"
    if log.exists():
        log.unlink()
    fail = "1" if fail_tf1_on_sd else ""
    peek = tmp / "run" / "peek"
    p2_src = str(tf2_p2) if tf2_p2 is not None else ""
    # mount --move: the mounted folder (a link here) moves, an empty folder stays behind. fail_move: "all" (no --move at
    # all), "peek" (TF1 does not move), "peek-back" (TF1 does not move and TF2 does not move back).
    make_exec(tmp / "bin" / "mount", f"""#!/bin/sh
echo "MOUNT $*" >>"{log}"
# Under a stuck p1 a new mount lies over it: the link is replaced, as the folder then shows the new one.
if [ "$2" = remount,ro ]; then [ -z "{'1' if fail_remount else ''}" ]; exit $?; fi
if [ "$2" = tmpfs ]; then for last; do :; done; rm -f "$last" && mkdir "$last"; exit 0; fi
for last; do :; done; [ "$last" = "{sd}" ] && [ -L "{sd}" ] && {{ over=1; }}
if [ "$1" = --move ]; then
  [ "{fail_move}" = all ] && exit 32
  [ -L "$2" ] || exit 32
  case "{fail_move}:$2" in "peek:{peek}"|"peek-back:{peek}"|"peek-back:{tf2_dir}") exit 32 ;; esac
  src=$(readlink "$2")
  rm -f "$2" && mkdir "$2"
  rmdir "$3" 2>/dev/null; rm -f "$3"
  ln -s "$src" "$3"
  exit 0
fi
for last; do :; done
dev=; for a; do case "$a" in /dev/*) dev=$a ;; esac; done
case "$dev" in
  /dev/mmcblk0p7) src="{tf1}" ;;
  /dev/mmcblk1p1) src="{tf2}" ;;
  /dev/mmcblk1p2) [ -n "{p2_src}" ] || exit 32; src="{p2_src}" ;;
  *) exit 1 ;;
esac
[ -n "{fail}" ] && [ "$dev" = /dev/mmcblk0p7 ] && [ "$last" = "{sd}" ] && exit 32
[ -n "{'1' if fail_tf1 else ''}" ] && [ "$dev" = /dev/mmcblk0p7 ] && exit 32
[ -L "$last" ] && [ -z "$over" ] && exit 32
rmdir "$last" 2>/dev/null; rm -f "$last"
ln -s "$src" "$last"
""")
    make_exec(tmp / "bin" / "umount", f"""#!/bin/sh
echo "UMOUNT $*" >>"{log}"
[ -n "{'1' if sd_busy else ''}" ] && [ "$1" = "{sd}" ] && exit 32
[ "$1" != -l ] || exit 32
[ -L "$1" ] || exit 1
rm -f "$1" && mkdir "$1"
""")
    seed_file = tmp / "pocket-seed.tgz"
    if seed:
        seed_file.write_bytes(b"seed")
    elif seed_file.exists():
        seed_file.unlink()
    seeded_file = tmp / "installed"
    if seeded:
        seeded_file.write_text("", encoding="utf-8")
    elif seeded_file.exists():
        seeded_file.unlink()
    env = os.environ.copy()
    env.update({
        "POCKET_CARDS_TEST": "1", "POCKET_CARDS_SD": str(sd), "POCKET_CARDS_DIR": str(tf2_dir),
        "POCKET_CARDS_PEEK": str(tmp / "run" / "peek"), "POCKET_CARDS_MARK": str(mark),
        "POCKET_CARDS_ROCKNIX_DIR": str(rocknix_dir), "POCKET_CARDS_ROCKNIX_MARK": str(rocknix_mark),
        "POCKET_CARDS_MOUNTS": str(mounts), "POCKET_CARDS_MOUNT": str(tmp / "bin" / "mount"),
        "POCKET_CARDS_UMOUNT": str(tmp / "bin" / "umount"), "POCKET_CARDS_SEED": str(seed_file),
        "POCKET_CARDS_SEEDED": str(seeded_file),
    })
    # p2_corrupt: the partition is there, its mount fails.
    if tf2_p2 is not None or p2_corrupt:
        env["POCKET_CARDS_ROCKNIX_TEST"] = "1"
    if shell is None:
        shell = ["busybox", "sh"] if ASH else ["dash"]
    res = subprocess.run(shell + [str(CARDS_HOOK)], env=env, capture_output=True, text=True, timeout=30)
    res.mount_log = log.read_text(encoding="utf-8").splitlines() if log.exists() else []
    res.rocknix_dir = rocknix_dir
    res.rocknix_mark = rocknix_mark
    return res, sd, tf2_dir, mark


def test_tf2_games_card_keeps_pocket_ui_on_tf1() -> None:
    with tempfile.TemporaryDirectory(prefix="baseos-tf2-") as td:
        tmp = Path(td)
        tf1 = tmp / "tf1"
        (tf1 / "System").mkdir(parents=True)
        shutil.copy2(DEPLOY / "System" / "launch_frontend.sh", tf1 / "System" / "launch_frontend.sh")
        (tf1 / "pocket-ui" / "app").mkdir(parents=True)
        (tf1 / "pocket-ui" / "app" / "start.sh").write_text("#!/bin/sh\n", encoding="utf-8")
        tf2 = tmp / "tf2"
        (tf2 / "Roms" / "gba").mkdir(parents=True)
        (tf2 / "Roms" / "gba" / "Minish.gba").write_bytes(b"rom")

        # 1. BaseOS put the games-only TF2 on /mnt/sdcard: TF1 goes back there, TF2 beside it, the mark says where.
        res, sd, tf2_dir, mark = run_cards_hook(tmp, "/dev/mmcblk1p1", tf1, tf2)
        assert res.returncode == 0, res.stderr
        assert sd.resolve() == tf1.resolve() and tf2_dir.resolve() == tf2.resolve(), (sd.resolve(), tf2_dir.resolve())
        assert mark.read_text().strip() == str(tf2_dir)
        assert "TF2 has games only" in res.stdout, res.stdout
        # The fast way: both mounts move, no card is unmounted and mounted again.
        peek = tmp / "run" / "peek"
        assert f"MOUNT --move {sd} {tf2_dir}" in res.mount_log and f"MOUNT --move {peek} {sd}" in res.mount_log, res.mount_log
        assert not [l for l in res.mount_log if l.startswith("UMOUNT")], res.mount_log
        assert not peek.exists()
        # 1b. A mount without --move: the old way, the same cards in the same places.
        # 1c. TF1 does not move: TF2 moves back, then the old way.
        # 1d. TF1 does not move and TF2 does not move back: TF2 stays beside, TF1 gets a fresh mount (never an empty /mnt/sdcard).
        for fail_move in ("all", "peek", "peek-back"):
            res, sd, tf2_dir, mark = run_cards_hook(tmp, "/dev/mmcblk1p1", tf1, tf2, fail_move=fail_move)
            assert res.returncode == 0, (fail_move, res.stderr)
            assert sd.resolve() == tf1.resolve() and tf2_dir.resolve() == tf2.resolve(), (fail_move, res.mount_log)
            assert mark.read_text().strip() == str(tf2_dir), fail_move
            assert "TF2 has games only" in res.stdout, (fail_move, res.stdout)
            assert f"UMOUNT {peek}" in res.mount_log, (fail_move, res.mount_log)
        assert f"MOUNT --move {tf2_dir} {sd}" in res.mount_log, res.mount_log
        # 2. One card (TF1 on /mnt/sdcard): nothing happens.
        res, sd, tf2_dir, mark = run_cards_hook(tmp, "/dev/mmcblk0p7", tf1, tf2)
        assert res.returncode == 0 and sd.resolve() == tf1.resolve() and not mark.exists() and not res.stdout
        # 3. TF2 with a frontend of its own (or its installer): BaseOS's choice stands.
        for entry in ("System/launch_frontend.sh", "System/frontend", ".system/h700/paks/MinUI.pak/launch.sh", "MinUI.zip", "x.pakz"):
            other = tmp / ("tf2-" + entry.replace("/", "_"))
            shutil.copytree(tf2, other)
            (other / entry).parent.mkdir(parents=True, exist_ok=True)
            (other / entry).write_text("frontend", encoding="utf-8")
            res, sd, tf2_dir, mark = run_cards_hook(tmp, "/dev/mmcblk1p1", tf1, other)
            assert res.returncode == 0 and sd.resolve() == other.resolve() and not mark.exists(), entry
        # 4. TF1 without pocket-ui (another frontend there): BaseOS's choice stands.
        plain = tmp / "tf1-other"
        (plain / "System").mkdir(parents=True)
        (plain / "System" / "launch_frontend.sh").write_text("#!/bin/sh\nexec other\n", encoding="utf-8")
        res, sd, tf2_dir, mark = run_cards_hook(tmp, "/dev/mmcblk1p1", plain, tf2)
        assert res.returncode == 0 and sd.resolve() == tf2.resolve() and not mark.exists()
        # 5. First boot of the image with TF2 already in: TF1 is still empty, the install is due, so TF1 goes on /mnt/sdcard.
        empty = tmp / "tf1-empty"
        empty.mkdir()
        res, sd, tf2_dir, mark = run_cards_hook(tmp, "/dev/mmcblk1p1", empty, tf2, seed=True, seeded=False)
        assert res.returncode == 0 and sd.resolve() == empty.resolve() and mark.exists()
        res, sd, tf2_dir, mark = run_cards_hook(tmp, "/dev/mmcblk1p1", empty, tf2, seed=True, seeded=True)
        assert sd.resolve() == tf2.resolve() and not mark.exists(), "installed but no pocket-ui on TF1: left alone"
        # 6. TF1 does not mount on /mnt/sdcard: TF2 goes back, no mark.
        res, sd, tf2_dir, mark = run_cards_hook(tmp, "/dev/mmcblk1p1", tf1, tf2, fail_tf1_on_sd=True, fail_move="all")
        assert res.returncode == 0 and sd.resolve() == tf2.resolve() and not mark.exists(), res.stdout
        assert "TF2 back in its place" in res.stdout
        # 6b. Neither card moves back and TF1 does not mount: TF2 is mounted on /mnt/sdcard again, no mark.
        res, sd, tf2_dir, mark = run_cards_hook(tmp, "/dev/mmcblk1p1", tf1, tf2, fail_tf1_on_sd=True, fail_move="peek-back")
        assert res.returncode == 0 and sd.resolve() == tf2.resolve() and not mark.exists(), (res.stdout, res.mount_log)
        assert "TF2 mounted there again" in res.stdout, res.stdout

        # 7. start.sh with the mark: games and saves from TF2, settings on TF1, TF1's PSP/ScummVM data shown on TF2.
        card, mock_bin, rootfs, app = setup_mock_card(tmp / "start")
        try:
            (card / "Roms" / "bios" / "PPSSPP").mkdir(parents=True)
            (card / "Roms" / "bios" / "PPSSPP" / "ppge_atlas.zim").write_bytes(b"atlas")
            games = tmp / "games-card"
            (games / "Roms" / "gba").mkdir(parents=True)
            mark_file = tmp / "tf2-mark"
            mark_file.write_text(f"{games}\n", encoding="utf-8")
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "tf2", BASEOS_TF2_FILE=str(mark_file))
            assert boot(card, env).returncode == 0
            lines = mock_lines(env)
            view = tmp / "run-tf2" / "view"
            assert f"MOUNT --bind {games}/Roms {view}/storage/roms" in lines, lines
            assert f"MOUNT --bind {games}/Saves/savestates {view}/storage/roms/savestates" in lines, lines
            assert f"MOUNT --bind {card}/pocket-ui/storage {view}/storage" in lines, "settings stay on TF1"
            assert f"MOUNT --bind {card}/Roms/bios/PPSSPP {view}/storage/roms/bios/PPSSPP" in lines, lines
            assert (games / "Saves" / "savestates").is_dir()
            assert "games and saves from TF2" in boot_log(card)
            assert any(l.startswith("UI_RAN") for l in lines)
            # A TF2 that takes no folders (read only, even when Roms and Saves/savestates already exist!):
            # games and saves both stay on TF1, never a broken read-only TF2 mount.
            ro = tmp / "ro-card"
            (ro / "Roms").mkdir(parents=True)
            (ro / "Saves" / "savestates").mkdir(parents=True)
            (ro / "Saves" / "savestates").chmod(0o555)
            (ro / "Saves").chmod(0o555)
            (ro / "Roms").chmod(0o555)
            ro.chmod(0o555)
            mark_file.write_text(f"{ro}\n", encoding="utf-8")
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "tf2-ro", BASEOS_TF2_FILE=str(mark_file))
            assert boot(card, env).returncode == 0
            ro.chmod(0o755)
            (ro / "Roms").chmod(0o755)
            (ro / "Saves").chmod(0o755)
            (ro / "Saves" / "savestates").chmod(0o755)
            lines = mock_lines(env)
            view = tmp / "run-tf2-ro" / "view"
            assert f"MOUNT --bind {card}/Roms {view}/storage/roms" in lines
            assert f"MOUNT --bind {card}/Saves/savestates {view}/storage/roms/savestates" in lines
            assert "games and saves stay on TF1" in boot_log(card)
        finally:
            rootfs.chmod(0o755)


def test_tf2_only_kernel_and_system_files_make_a_rocknix_card() -> None:
    """FAT32 and exFAT ignore case: on a games card with a System/ folder the name SYSTEM is found too. Only a regular
    file KERNEL or SYSTEM is a ROCKNIX card. The folders are named SYSTEM here, as this file system keeps case."""
    with tempfile.TemporaryDirectory(prefix="baseos-tf2-system-") as td:
        tmp = Path(td)
        tf1 = tmp / "tf1"
        (tf1 / "System").mkdir(parents=True)
        shutil.copy2(DEPLOY / "System" / "launch_frontend.sh", tf1 / "System" / "launch_frontend.sh")
        (tf1 / "pocket-ui" / "app").mkdir(parents=True)
        (tf1 / "pocket-ui" / "app" / "start.sh").write_text("#!/bin/sh\n", encoding="utf-8")
        shells = [s for s in (["busybox", "sh"], ["dash"], ["bash"]) if shutil.which(s[0])]
        assert shells
        for shell in shells:
            run = tmp / f"run-{shell[0]}"

            # (a) A games card with a SYSTEM (and KERNEL) folder: the writable games card beside TF1, never read-only,
            # also when a second partition is there.
            for names in (("SYSTEM",), ("KERNEL",), ("SYSTEM", "KERNEL")):
                for p2 in (False, True):
                    what = (shell, names, p2)
                    tag = "-".join(names) + f"-{p2}"
                    games = tmp / f"games-{shell[0]}-{tag}"
                    (games / "Roms" / "gba").mkdir(parents=True)
                    for name in names:
                        (games / name / "backup").mkdir(parents=True)
                    second = tmp / f"games-p2-{shell[0]}-{tag}" if p2 else None
                    if second:
                        second.mkdir()
                    res, sd, tf2_dir, mark = run_cards_hook(run / tag, "/dev/mmcblk1p1", tf1, games, tf2_p2=second, shell=shell)
                    assert res.returncode == 0, (what, res.stderr)
                    assert sd.resolve() == tf1.resolve() and tf2_dir.resolve() == games.resolve(), (what, res.mount_log)
                    assert mark.exists() and mark.read_text().strip() == str(tf2_dir), (what, res.stdout)
                    assert not res.rocknix_mark.exists() and not res.rocknix_dir.exists(), (what, res.stdout)
                    assert "TF2 has games only" in res.stdout and "ROCKNIX" not in res.stdout, (what, res.stdout)
                    assert not [l for l in res.mount_log if "remount,ro" in l or " -o ro" in l], (what, res.mount_log)

            # (b) A real ROCKNIX SD card, KERNEL and SYSTEM as files and storage on p2: p2 read-only, TF1 runs pocket-ui.
            # (c) The same card without p2: no games card, no mark, p1 read-only and not written to.
            for names in (("KERNEL", "SYSTEM"), ("SYSTEM",), ("KERNEL",)):
                boot_p1 = tmp / f"rocknix-{shell[0]}-{'-'.join(names)}"
                boot_p1.mkdir()
                for name in names:
                    (boot_p1 / name).write_bytes(b"rocknix")
                storage = tmp / f"rocknix-p2-{shell[0]}-{'-'.join(names)}"
                (storage / "roms").mkdir(parents=True)
                for p2 in (storage, None):
                    what = (shell, names, p2 is not None)
                    res, sd, tf2_dir, mark = run_cards_hook(run / f"rk-{'-'.join(names)}-{p2 is not None}", "/dev/mmcblk1p1",
                                                            tf1, boot_p1, tf2_p2=p2, shell=shell)
                    assert res.returncode == 0 and sd.resolve() == tf1.resolve(), (what, res.mount_log)
                    assert res.mount_log[0] == f"MOUNT -o remount,ro {sd}", (what, res.mount_log)
                    assert not mark.exists() and not tf2_dir.is_symlink(), (what, "p1 is the games card", res.mount_log)
                    if p2:
                        assert res.rocknix_mark.read_text().strip() == str(res.rocknix_dir), what
                        assert res.rocknix_dir.resolve() == storage.resolve(), what
                        p2_mounts = [l for l in res.mount_log if "/dev/mmcblk1p2" in l]
                        assert p2_mounts == [f"MOUNT -t ext4 -o ro,noload,noatime /dev/mmcblk1p2 {res.rocknix_dir}"], (what, p2_mounts)
                    else:
                        assert not res.rocknix_mark.exists() and not res.rocknix_dir.exists(), what
                    assert sorted(p.name for p in boot_p1.iterdir()) == sorted(names), what

            # (d) A card with a frontend of its own is BaseOS's choice: nothing is mounted, moved or set read-only.
            own = tmp / f"own-{shell[0]}"
            (own / "System").mkdir(parents=True)
            (own / "System" / "launch_frontend.sh").write_text("#!/bin/sh\nexec other\n", encoding="utf-8")
            (own / "SYSTEM").mkdir(exist_ok=True)
            res, sd, tf2_dir, mark = run_cards_hook(run / "own", "/dev/mmcblk1p1", tf1, own, shell=shell)
            assert res.returncode == 0 and sd.resolve() == own.resolve(), (shell, res.mount_log)
            assert not mark.exists() and not res.rocknix_mark.exists() and not res.mount_log, (shell, res.mount_log)


def test_ota_boot_chain_rollback_known_good_and_restart() -> None:
    with tempfile.TemporaryDirectory(prefix="baseos-ota-") as td:
        tmp = Path(td)
        card, mock_bin, rootfs, app = setup_mock_card(tmp)
        try:
            d = card / "pocket-ui"
            mock_src = tmp / "app-template"
            shutil.copytree(app, mock_src)
            pend = d / "storage" / "pocket-ui" / "update-pending"
            kg = d / "storage" / "pocket-ui" / "known-good"

            def install(version: str) -> None:
                # What update::install_baseos leaves: app.previous (the running one), app (the new one), update-pending.
                shutil.rmtree(d / "app.previous", ignore_errors=True)
                (d / "app").rename(d / "app.previous")
                shutil.copytree(mock_src, d / "app")
                (d / "app" / "RELEASE").write_text(version + "\n", encoding="utf-8")
                pend.parent.mkdir(parents=True, exist_ok=True)
                pend.write_text(version, encoding="utf-8")

            # 1. A new version that ends before its first picture: the real boot.sh puts the previous one back.
            #    With the GPU on it first gets one more start on the CPU copy, then the way back.
            install("0.12.1-beta.3")
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "rollback", MOCK_UI_RC="9", MOCK_UI_FAIL_RELEASE="0.12.1-beta.3")
            assert boot(card, env).returncode == 0
            assert (d / "app" / "RELEASE").read_text().strip() == "0.12.1-beta.2"
            assert not pend.exists() and (d / "storage" / "pocket-ui" / "rolled-back").read_text().strip() == "0.12.1-beta.3"
            ran = [l for l in mock_lines(env) if l.startswith("UI_RAN")]
            assert ran == ["UI_RAN 0.12.1-beta.3", "UI_RAN 0.12.1-beta.3", "UI_RAN 0.12.1-beta.2"], ran
            fbs = [l for l in mock_lines(env) if l.startswith("POCKET_FB ")]
            assert "--gl" in fbs[0] and "--gl" not in fbs[1], fbs
            assert "ended before its first picture: back to the previous version" in boot_log(card)

            # 1b. A just-installed version whose only trouble is the GPU: the CPU copy's start confirms it, it stays.
            install("0.12.1-beta.31")
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "gl-then-cpu", MOCK_UI_RC_ONCE=str(tmp / "gl-once"),
                           MOCK_UI_RC_FIRST="139", MOCK_UI_CONFIRM="1")
            assert boot(card, env).returncode == 0
            assert (d / "app" / "RELEASE").read_text().strip() == "0.12.1-beta.31" and not pend.exists()
            assert len([l for l in mock_lines(env) if l.startswith("UI_RAN")]) == 2
            assert "ended at once with the GPU on: CPU copy from now on for 0.12.1-beta.31" in boot_log(card)
            assert "beta.31 ended before its first picture" not in boot_log(card)

            # 2. A version that confirms itself and runs STABLE_SECS becomes the known good one and stays.
            install("0.12.1-beta.4")
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "confirm", MOCK_UI_CONFIRM="1", MOCK_UI_SLEEP="2.5",
                           BASEOS_STABLE_SECS="1")
            assert boot(card, env).returncode == 0
            assert (d / "app" / "RELEASE").read_text().strip() == "0.12.1-beta.4" and not pend.exists()
            assert kg.read_text().strip() == "0.12.1-beta.4"

            # 3. pocket-ui installed an update (exit 75): boot.sh starts the program folder again, in the same session.
            once = tmp / "once"
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "restart", MOCK_UI_RC_ONCE=str(once))
            assert boot(card, env).returncode == 0
            assert len([l for l in mock_lines(env) if l.startswith("UI_RAN")]) == 2
            assert "pocket-ui installed an update: restarting from the program folder" in boot_log(card)

            # 4. A confirmed but unproven version that keeps ending: after three quick ends the previous one comes back.
            install("0.12.1-beta.5")
            pend.unlink()  # it confirmed itself
            for _ in range(3):
                env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "unproven", MOCK_UI_RC="139", MOCK_UI_FAIL_RELEASE="0.12.1-beta.5")
                boot(card, env)
            assert (d / "app" / "RELEASE").read_text().strip() == "0.12.1-beta.4", (d / "app" / "RELEASE").read_text()
            assert "keeps ending and never ran 120 s on this card: back to the previous version" in boot_log(card)
            assert kg.read_text().strip() == "0.12.1-beta.4"
        finally:
            rootfs.chmod(0o755)


def test_syncthing_grim_mdns_and_sp_wifi_recovery() -> None:
    """Beta 5 shims: grim IPC screenshot, brick-syncthing lifecycle + chroot boot auto-start,
    systemctl syncthing/daemon-reload/poweroff flush, baseos-suspend sync + mdns stop,
    and nmcli/wifictl DHCP kick + wedged wpa_supplicant recovery after 8821cs reset."""
    shells = [["/bin/sh"]] + ([[shutil.which("busybox"), "sh"]] if shutil.which("busybox") else [])

    # 1. deploy/baseos/es_systems.cfg lists all 10 extra cores and their systems.
    es_cfg = (DEPLOY / "es_systems.cfg").read_text(encoding="utf-8")
    for core in ("np2kai", "genesis_plus_gx", "puae", "vice_x64", "bluemsx", "fuse", "cap32", "hatari", "mame2003_plus", "opera"):
        assert f">{core}</core>" in es_cfg, f"missing {core} in deploy/baseos/es_systems.cfg"
    # The arcade folders, each with its default core first and the other one to switch to; ZIP sets only.
    arcade = {s.findtext("name"): s for s in ET.fromstring(es_cfg)}
    for name, cores in (("fbn", ["fbneo", "mame2003_plus"]), ("fbneo", ["fbneo", "mame2003_plus"]),
                        ("arcade", ["mame2003_plus", "fbneo"]), ("mame", ["mame2003_plus", "fbneo"])):
        listed = arcade[name].findall(".//core")
        assert [c.text for c in listed] == cores and listed[0].get("default") == "true", name
        assert arcade[name].findtext("path") == f"/storage/roms/{name}", name
        assert arcade[name].findtext("extension") == ".zip .ZIP", name

    with tempfile.TemporaryDirectory(prefix="baseos-b5-") as td:
        tmp = Path(td)

        # 2. grim -t png - against mock pocket-fb IPC
        grim = str(DEPLOY / "hwroot" / "usr" / "bin" / "grim")
        mock_fb = tmp / "mock-fb"
        fb_log = tmp / "fb.log"
        make_exec(
            mock_fb,
            f"""#!/bin/sh
echo "FB $*" >>"{fb_log}"
if [ "$1" = "--ipc-send" ]; then
  cmd=$3
  out=${{cmd#pocket_grab }}
  printf '\\211PNG\\r\\n\\032\\nMOCK' >"$out"
  exit 0
fi
exit 1
""",
        )
        genv = dict(os.environ, BRICK_FB=str(mock_fb), SWAYSOCK=str(tmp / "sway.sock"), BRICK_GRIM_TMP=str(tmp))
        for shell in shells:
            res = subprocess.run([*shell, grim, "-t", "png", "-"], env=genv, capture_output=True, timeout=15)
            assert res.returncode == 0 and res.stdout.startswith(b"\x89PNG\r\n\x1a\nMOCK"), (shell, res)
            out_file = tmp / "shot.png"
            res2 = subprocess.run([*shell, grim, str(out_file)], env=genv, capture_output=True, timeout=15)
            assert res2.returncode == 0 and out_file.read_bytes().startswith(b"\x89PNG"), (shell, res2)
            out_file.unlink()

        # 3. brick-syncthing start / status / sync / stop + systemctl daemon-reload & poweroff stop
        card, mock_bin, rootfs, app = setup_mock_card(tmp / "sync-card")
        try:
            d = card / "pocket-ui"
            sync_log = tmp / "sync.log"
            mock_st = app / "bin" / "syncthing"
            make_exec(
                mock_st,
                f"""#!/bin/sh
echo "ST $*" >>"{sync_log}"
if [ "$1" = generate ]; then
  home=
  shift
  while [ $# -gt 0 ]; do
    [ "$1" = "--home" ] && {{ home=$2; shift 2; continue; }}
    shift
  done
  cat >"$home/config.xml" <<'XML'
<configuration>
  <folder id="default"><maxConcurrentWrites>2</maxConcurrentWrites><pullerMaxPendingKiB>2000</pullerMaxPendingKiB><disableFsync>true</disableFsync></folder>
  <gui enabled="true" tls="false"><address>127.0.0.1:8384</address></gui>
  <options><urAccepted>0</urAccepted><crashReportingEnabled>true</crashReportingEnabled><startBrowser>true</startBrowser><autoUpgradeIntervalH>12</autoUpgradeIntervalH></options>
</configuration>
XML
  printf 'CERT' >"$home/cert.pem"
  printf 'KEY' >"$home/key.pem"
  exit 0
fi
if [ "$1" = serve ]; then
  exec sleep 30
fi
exit 1
""",
            )
            # Extend mock pocket-ui to support --brick-idle
            make_exec(
                app / "bin" / "pocket-ui",
                f"""#!/bin/sh
if [ "$1" = "--brick-idle" ]; then
  shift
  exec "$@"
fi
exit 0
""",
            )
            passf = d / "storage" / ".config" / "pocket-ui" / "sync" / "password"
            passf.parent.mkdir(parents=True, exist_ok=True)
            passf.write_text("otter-cedar-lamp-315", encoding="utf-8")
            srun = tmp / "sync-run"
            senv = dict(
                os.environ,
                BRICK_APP=str(app),
                BRICK_DATA=str(d),
                BASEOS_RUN=str(srun),
                BRICK_SYNCTHING=str(mock_st),
                BRICK_SYNC_EVERY="60",
            )
            b_sync = str(DEPLOY / "hwroot" / "usr" / "bin" / "brick-syncthing")
            assert subprocess.run([b_sync, "start"], env=senv, check=False).returncode == 0
            try:
                assert subprocess.run([b_sync, "status"], env=senv).returncode == 0
                cfg_on_card = (d / "storage" / ".config" / "syncthing" / "config.xml").read_text(encoding="utf-8")
                assert '<address>0.0.0.0:8384</address>' in cfg_on_card and 'tls="true"' in cfg_on_card, cfg_on_card
                assert '<maxRecvKbps>512</maxRecvKbps>' in cfg_on_card, cfg_on_card
                assert (d / "storage" / ".config" / "syncthing" / "cert.pem").is_file()
            finally:
                assert subprocess.run([b_sync, "stop"], env=senv).returncode == 0
            assert subprocess.run([b_sync, "status"], env=senv).returncode != 0

            # systemctl: daemon-reload, syncthing start/stop/is-active, and poweroff calls syncthing stop BEFORE umount
            shw = tmp / "sync-hw"
            shw.mkdir()
            s_ctl = shw / "systemctl"
            shutil.copy2(DEPLOY / "hwroot" / "usr" / "bin" / "systemctl", s_ctl)
            order_log = tmp / "order.log"
            make_exec(shw / "brick-syncthing", f'#!/bin/sh\necho "SYNC $*" >>"{order_log}"\n[ "$1" != status ] || [ -e "{tmp}/st.up" ]\n')
            mock_umount = tmp / "mock-umount"
            mock_poff = tmp / "mock-poweroff"
            make_exec(mock_umount, f'#!/bin/sh\necho "UMOUNT $*" >>"{order_log}"\nexit 0\n')
            make_exec(mock_poff, f'#!/bin/sh\necho "POWEROFF" >>"{order_log}"\nexit 0\n')
            ctl_mounts = tmp / "ctl-mounts"
            ctl_mounts.write_text("x /storage x rw 0 0\nx /storage/roms x rw 0 0\n", encoding="utf-8")
            ctlenv = dict(os.environ, BASEOS_UMOUNT=str(mock_umount), BASEOS_POWEROFF=str(mock_poff),
                          BASEOS_PROC_MOUNTS=str(ctl_mounts))
            for shell in shells:
                assert subprocess.run([*shell, str(s_ctl), "daemon-reload"], env=ctlenv).returncode == 0
                (tmp / "st.up").unlink(missing_ok=True)
                assert subprocess.run([*shell, str(s_ctl), "is-active", "--quiet", "syncthing"], env=ctlenv).returncode == 3
                (tmp / "st.up").write_text("", encoding="utf-8")
                assert subprocess.run([*shell, str(s_ctl), "is-active", "--quiet", "syncthing"], env=ctlenv).returncode == 0
                order_log.write_text("", encoding="utf-8")
                assert subprocess.run([*shell, str(s_ctl), "poweroff"], env=ctlenv).returncode == 0
                lines = order_log.read_text(encoding="utf-8").splitlines()
                assert lines[0] == "SYNC stop" and any(l.startswith("UMOUNT ") for l in lines) and lines[-1] == "POWEROFF", lines

            # start.sh links brick-syncthing ONLY on Wi-Fi boards with bin/syncthing and auto-starts inside chroot "$VIEW"
            net = tmp / "net-b5"
            net.mkdir()
            wifi = {"BASEOS_WIFI": "1", "BASEOS_NET_CLASS": str(net), "BASEOS_WIFI_WAIT_BOOT": "1"}
            # Restore python mock pocket-ui for start.sh boot check
            card2, mock_bin2, rootfs2, app2 = setup_mock_card(tmp / "sync-boot")
            try:
                # Without bin/syncthing -> not linked
                env = card_env(tmp, mock_bin2, rootfs2, "rg40xxv", "sync-nobin", **wifi)
                assert boot(card2, env).returncode == 0
                assert not (tmp / "run-sync-nobin" / "hwroot" / "usr" / "bin" / "brick-syncthing").exists()
                # With bin/syncthing + syncthing.enabled=1 on Wi-Fi board -> linked AND started via CHROOT <view> .../brick-syncthing start
                make_exec(app2 / "bin" / "syncthing", "#!/bin/sh\nexit 0\n")
                cfg = card2 / "pocket-ui" / "storage" / ".config" / "system" / "configs" / "system.cfg"
                cfg.parent.mkdir(parents=True, exist_ok=True)
                cfg.write_text("syncthing.enabled=1\n", encoding="utf-8")
                env = card_env(tmp, mock_bin2, rootfs2, "rg40xxv", "sync-on", **wifi)
                assert boot(card2, env).returncode == 0
                assert (tmp / "run-sync-on" / "hwroot" / "usr" / "bin" / "brick-syncthing").is_symlink()
                assert wait_until(lambda: any("CHROOT " in l and "brick-syncthing start" in l for l in mock_lines(env)), 30), mock_lines(env)
                # On non-Wi-Fi board (rg28xx): NOT linked and NOT started
                env = card_env(tmp, mock_bin2, rootfs2, "rg28xx", "sync-28", **wifi)
                assert boot(card2, env).returncode == 0
                assert not (tmp / "run-sync-28" / "hwroot" / "usr" / "bin" / "brick-syncthing").exists()
            finally:
                rootfs2.chmod(0o755)
        finally:
            rootfs.chmod(0o755)

        # 4. nmcli + wifictl: Fix 1 (DHCP kick after COMPLETED + 0.25s poll) & Fix 2 (wedged wpa_supplicant recovery) + Avahi stop
        wdir = tmp / "wifi-fix"
        wdir.mkdir()
        wlog = wdir / "wifi.log"
        wpa_ok_flag = wdir / "wpa-ok"
        wpa_state_file = wdir / "wpa-state"
        net_cls = wdir / "net"
        (net_cls / "wlan0").mkdir(parents=True)
        rfk = wdir / "rfkill"
        (rfk / "rfkill0").mkdir(parents=True)
        (rfk / "rfkill0" / "type").write_text("wlan\n", encoding="utf-8")
        (rfk / "rfkill0" / "soft").write_text("0\n", encoding="utf-8")
        (rfk / "rfkill0" / "hard").write_text("0\n", encoding="utf-8")
        wbin = wdir / "bin"
        wbin.mkdir()
        make_exec(
            wbin / "wpa_cli",
            f"""#!/bin/sh
shift 4
case "$1" in
  status)
    [ -f "{wpa_ok_flag}" ] || exit 1
    st=$(cat "{wpa_state_file}" 2>/dev/null || echo DISCONNECTED)
    echo "wpa_state=$st"
    [ "$st" = COMPLETED ] && echo "ssid=HomeNet" && echo "id=0"
    exit 0 ;;
  scan) [ -f "{wpa_ok_flag}" ] || exit 1; echo OK; exit 0 ;;
  scan_results)
    [ -f "{wpa_ok_flag}" ] || exit 1
    printf 'bssid / frequency / signal level / flags / ssid\\n'
    printf 'aa:bb:cc:dd:ee:ff\\t2412\\t-45\\t[WPA2-PSK-CCMP]\\tHomeNet\\n' ;;
  list_networks)
    [ -f "{wpa_ok_flag}" ] || exit 1
    printf 'network id / ssid / bssid / flags\\n'
    printf '0\\tHomeNet\\tany\\t\\n' ;;
  select_network|enable_network)
    [ -f "{wpa_ok_flag}" ] || exit 1
    echo "COMPLETED" >"{wpa_state_file}"
    echo OK ;;
  save_config|set_network|reconnect|disconnect)
    [ -f "{wpa_ok_flag}" ] || exit 1
    echo OK ;;
  *) exit 0 ;;
esac
""",
        )
        make_exec(
            wbin / "wpa_supplicant",
            f'#!/bin/sh\necho "WPA_START $*" >>"{wlog}"\ntouch "{wpa_ok_flag}"\nexit 0\n',
        )
        lease = wdir / "lease"
        make_exec(wbin / "udhcpc", f'#!/bin/sh\necho "UDHCPC $*" >>"{wlog}"\n: >"{lease}"\nexit 0\n')
        # ip: the interface has an address once DHCP gave one (the lease file).
        make_exec(wbin / "ip", f"""#!/bin/sh
case "$*" in
  *"addr show"*) [ -e "{lease}" ] && echo "3: wlan0    inet 198.51.100.50/24 brd 198.51.100.255 scope global wlan0" ;;
  *"addr flush"*) echo "IP_FLUSH" >>"{wlog}"; rm -f "{lease}" ;;
esac
exit 0
""")
        make_exec(wbin / "ifconfig", f'#!/bin/sh\necho "IFCONFIG $*" >>"{wlog}"\nexit 0\n')
        make_exec(wbin / "baseos-mdns", f'#!/bin/sh\necho "MDNS $*" >>"{wlog}"\nexit 0\n')
        make_exec(wbin / "host-systemctl", f'#!/bin/sh\necho "HOSTCTL $*" >>"{wlog}"\nexit 0\n')
        make_exec(wbin / "killall", f'#!/bin/sh\necho "KILLALL $*" >>"{wlog}"\nexit 0\n')
        # pidof returns empty by default (so udhcpc -b branch runs), or a real PID when MOCK_UDHCPC_PID is set
        make_exec(
            wbin / "pidof",
            '#!/bin/sh\nif [ "$1" = udhcpc ] && [ -n "${MOCK_UDHCPC_PID:-}" ]; then echo "$MOCK_UDHCPC_PID"; exit 0; fi\nexit 1\n',
        )
        nmcli = str(DEPLOY / "hwroot" / "usr" / "bin" / "nmcli")
        wifictl = str(DEPLOY / "hwroot" / "usr" / "bin" / "wifictl")
        wenv = dict(
            os.environ,
            PATH=f"{wbin}:{os.environ['PATH']}",
            BRICK_WPA_CLI=str(wbin / "wpa_cli"),
            BRICK_WPA_SOCKETS=str(wdir / "sock"),
            BRICK_RFKILL=str(rfk),
            BRICK_SCAN_WAIT="0",
            BRICK_CONNECT_POLL="0.05",
            BASEOS_STATE=str(wdir / "state"),
            BASEOS_RUN=str(wdir / "run"),
            BASEOS_NET_CLASS=str(net_cls),
            BASEOS_WIFICTL=wifictl,
            BASEOS_WPA_SUPPLICANT=str(wbin / "wpa_supplicant"),
            BASEOS_UDHCPC=str(wbin / "udhcpc"),
            BASEOS_IP=str(wbin / "ip"),
            BASEOS_PIDOF=str(wbin / "pidof"),
            BASEOS_KILLALL=str(wbin / "killall"),
            BASEOS_IFCONFIG=str(wbin / "ifconfig"),
            BASEOS_MDNS=str(wbin / "baseos-mdns"),
            BASEOS_SYSTEMCTL=str(wbin / "host-systemctl"),
            BASEOS_WPA_POLL="0.05",
        )
        for shell in shells:
            (rfk / "rfkill0" / "soft").write_text("0\n", encoding="utf-8")
            (wdir / "state" / "wifi-off").unlink(missing_ok=True)
            # Wedged wpa_supplicant (wpa_cli status fails even though wlan0 exists): nmcli wifi list must recover it!
            wpa_ok_flag.unlink(missing_ok=True)
            wpa_state_file.write_text("DISCONNECTED\n", encoding="utf-8")
            wlog.write_text("", encoding="utf-8")
            res = subprocess.run([*shell, nmcli, "-t", "-f", "SSID", "device", "wifi", "list"], env=wenv, capture_output=True, text=True, timeout=15)
            assert res.returncode == 0 and "HomeNet" in res.stdout, (shell, res)
            assert "WPA_START " in wlog.read_text(encoding="utf-8"), (shell, wlog.read_text())

            # Wedged again before wifi connect: recovers wpa_supplicant AND kicks udhcpc immediately after COMPLETED!
            wpa_ok_flag.unlink(missing_ok=True)
            wpa_state_file.write_text("DISCONNECTED\n", encoding="utf-8")
            wlog.write_text("", encoding="utf-8")
            res = subprocess.run([*shell, nmcli, "-w", "5", "device", "wifi", "connect", "HomeNet"], env=wenv, capture_output=True, text=True, timeout=15)
            assert res.returncode == 0 and "successfully activated" in res.stdout, (shell, res)
            logs = wlog.read_text(encoding="utf-8")
            assert "WPA_START " in logs and "UDHCPC -i wlan0 -b" in logs, (shell, logs)

            # connection up with an already-running udhcpc sends SIGUSR1 immediately!
            usr1_mark = wdir / "got-usr1"
            usr1_mark.unlink(missing_ok=True)
            with _usr1_client(usr1_mark) as sleeper:
                uenv = dict(wenv, MOCK_UDHCPC_PID=str(sleeper.pid))
                wpa_state_file.write_text("DISCONNECTED\n", encoding="utf-8")
                lease.write_text("", encoding="utf-8")  # the running client renews the address it has
                res = subprocess.run([*shell, nmcli, "-w", "5", "connection", "up", "uuid", "baseos-net-0"], env=uenv, capture_output=True, text=True, timeout=15)
                assert res.returncode == 0, (shell, res)
                assert wait_until(usr1_mark.exists, 20), "nmcli connection up must send SIGUSR1 to running udhcpc"

            # wifictl disable stops Avahi mDNS cleanly
            wlog.write_text("", encoding="utf-8")
            assert subprocess.run([*shell, wifictl, "disable"], env=wenv, timeout=15).returncode == 0
            assert wait_until(lambda: "MDNS stop wlan0" in wlog.read_text(encoding="utf-8"), 20), wlog.read_text()
            (wdir / "state" / "wifi-off").unlink(missing_ok=True)

        # 5. pocket-fb runs inside chroot "$VIEW" so custom frame packs under /storage/roms/frames are visible!
        card_fb, mock_bin_fb, rootfs_fb, _ = setup_mock_card(tmp / "fb-chroot")
        try:
            env_fb = card_env(tmp, mock_bin_fb, rootfs_fb, "rg40xxv", "fb-chroot", POCKET_BASEOS_GL="0")
            assert boot(card_fb, env_fb).returncode == 0
            fb_lines = mock_lines(env_fb)
            view_fb = tmp / "run-fb-chroot" / "view"
            assert any(l.startswith(f"CHROOT {view_fb} ") and "/bin/pocket-fb " in l for l in fb_lines), fb_lines
            assert any(l.startswith(f"MOUNT --bind {card_fb}/Roms {view_fb}/storage/roms") for l in fb_lines), fb_lines
            # Order check: /storage/roms mount happens BEFORE pocket-fb enters chroot "$VIEW".
            m_idx = next(i for i, l in enumerate(fb_lines) if l.startswith(f"MOUNT --bind {card_fb}/Roms {view_fb}/storage/roms"))
            fb_idx = next(i for i, l in enumerate(fb_lines) if l.startswith(f"CHROOT {view_fb} ") and "/bin/pocket-fb " in l)
            assert m_idx < fb_idx, (m_idx, fb_idx, fb_lines)
        finally:
            rootfs_fb.chmod(0o755)

        # 6. baseos-suspend: immediate re-suspend while restore_radios sleeps (no suspend.lock block) + non-zero wake backlight
        sdir = tmp / "suspend-fixes"
        sdir.mkdir()
        srun = sdir / "run"
        srun.mkdir()
        shw_root = sdir / "hwroot"
        (shw_root / "usr" / "bin").mkdir(parents=True)
        bl_val = sdir / "bl-val"
        bl_log = sdir / "bl.log"
        spower = sdir / "power-state"
        sstats = sdir / "suspend-stats"
        sblank = sdir / "blank"
        sled = sdir / "work-led"
        smcu = sdir / "mcu-pwr"
        sblank.write_text("0\n", encoding="utf-8")
        sled.write_text("1\n", encoding="utf-8")
        smcu.write_text("1\n", encoding="utf-8")
        shw = sdir / "brick-hw"
        make_exec(
            shw,
            f"""#!/bin/sh
echo "HW $*" >>"{bl_log}"
if [ "${{1:-}}" = bl-get ]; then
  cat "{bl_val}" 2>/dev/null || echo 0
fi
exit 0
""",
        )
        salsa = sdir / "alsactl"
        make_exec(salsa, '#!/bin/sh\n[ "${1:-}" = store ] && : >"$3"\nexit 0\n')
        sbin = sdir / "bin"
        sbin.mkdir()
        # Slow wifictl boot (sleeps 10 s) simulates 20-40 s Wi-Fi/BT reconnect after wake.
        make_exec(
            shw_root / "usr" / "bin" / "wifictl",
            f'#!/bin/sh\necho "WIFICTL $*" >>"{bl_log}"\nsleep 10\n',
        )
        make_exec(sbin / "pidof", '#!/bin/sh\n[ "$1" = wpa_supplicant ] && { echo 12345; exit 0; }\nexit 1\n')
        make_exec(sbin / "killall", '#!/bin/sh\nexit 0\n')
        make_exec(sbin / "ifconfig", '#!/bin/sh\nexit 0\n')
        make_exec(sbin / "host-systemctl", '#!/bin/sh\nexit 0\n')
        suspend_bin = str(DEPLOY / "hwroot" / "usr" / "bin" / "baseos-suspend")
        senv = dict(
            os.environ,
            POCKETUI_HW_ROOT=str(shw_root),
            BASEOS_HW=str(shw),
            BASEOS_RUN=str(srun),
            BASEOS_LOG=str(sdir / "suspend.log"),
            BASEOS_SYS_POWER=str(spower),
            BASEOS_SUSPEND_STATS=str(sstats),
            BASEOS_FB_BLANK=str(sblank),
            BASEOS_WORK_LED=str(sled),
            BASEOS_MCU_PWR=str(smcu),
            BASEOS_ALSACTL=str(salsa),
            BASEOS_HDMI_CMD=str(sdir / "no-hdmi"),
            BASEOS_BT_SERVICE=str(sdir / "no-bt"),
            BASEOS_SYNC_SERVICE=str(sdir / "no-sync"),
            BASEOS_MDNS=str(sdir / "no-mdns"),
            BASEOS_PIDOF=str(sbin / "pidof"),
            BASEOS_KILLALL=str(sbin / "killall"),
            BASEOS_IFCONFIG=str(sbin / "ifconfig"),
            BASEOS_SYSTEMCTL=str(sbin / "host-systemctl"),
        )
        for shell in shells:
            (srun / "last-bl").unlink(missing_ok=True)
            (srun / "restore-radios.pid").unlink(missing_ok=True)
            (srun / "restore-radios.want").unlink(missing_ok=True)
            # Case A: first suspend with bl-get == 0 (no prior last-bl) must wake with fallback 128, never 0!
            bl_val.write_text("0\n", encoding="utf-8")
            bl_log.write_text("", encoding="utf-8")
            spower.write_text("freeze mem\n", encoding="utf-8")
            sstats.write_text("success: 1\n", encoding="utf-8")
            r1 = subprocess.run([*shell, suspend_bin], env=senv, capture_output=True, text=True, timeout=15)
            assert r1.returncode == 0, (shell, r1.stderr)
            assert subprocess.run([*shell, suspend_bin, "busy"], env=senv).returncode == 1, "suspend.lock must be released immediately after wake"
            lines_a = bl_log.read_text(encoding="utf-8").splitlines()
            assert "HW bl-set 128" in lines_a and lines_a.count("HW bl-set 0") == 1, (shell, lines_a)

            # Case B: immediate second suspend while slow restore_radios is still sleeping must succeed (not 'already suspending')!
            old_rpid = int((srun / "restore-radios.pid").read_text(encoding="utf-8").strip())
            bl_val.write_text("96\n", encoding="utf-8")
            bl_log.write_text("", encoding="utf-8")
            spower.write_text("freeze mem\n", encoding="utf-8")
            r2 = subprocess.run([*shell, suspend_bin], env=senv, capture_output=True, text=True, timeout=15)
            assert r2.returncode == 0 and "already suspending" not in r2.stderr, (shell, r2.returncode, r2.stderr)
            assert subprocess.run([*shell, suspend_bin, "busy"], env=senv).returncode == 1
            lines_b = bl_log.read_text(encoding="utf-8").splitlines()
            assert "HW bl-set 96" in lines_b, (shell, lines_b)
            assert (srun / "last-bl").read_text(encoding="utf-8").strip() == "96"
            # Verify the interrupted restore_radios process was stopped cleanly
            try:
                os.kill(old_rpid, 0)
                still_alive = True
            except ProcessLookupError:
                still_alive = False
            assert not still_alive, f"previous restore_radios pid {old_rpid} was not terminated"

            # Case C: third suspend with bl-get == 0 (screen already dimmed) must wake with remembered 96, NEVER 0!
            bl_val.write_text("0\n", encoding="utf-8")
            bl_log.write_text("", encoding="utf-8")
            spower.write_text("freeze mem\n", encoding="utf-8")
            r3 = subprocess.run([*shell, suspend_bin], env=senv, capture_output=True, text=True, timeout=15)
            assert r3.returncode == 0, (shell, r3.stderr)
            lines_c = bl_log.read_text(encoding="utf-8").splitlines()
            assert "HW bl-set 96" in lines_c and lines_c.count("HW bl-set 0") == 1, (shell, lines_c)

            # Clean up background slow restore_radios child spawned by r3
            rpid_file = srun / "restore-radios.pid"
            if rpid_file.is_file():
                try:
                    os.kill(int(rpid_file.read_text().strip()), signal.SIGTERM)
                except (ValueError, ProcessLookupError):
                    pass


def test_beta6_lid_rocknix_tf2_portmaster_and_extra_cores() -> None:
    """Beta 6 behavioral tests: SP os_sleep=0 + last-ms hallkey abort, ROCKNIX TF2 RO mount,
    BaseOS PortMaster shell wiring, and 3 extra cores in es_systems.cfg."""
    with tempfile.TemporaryDirectory(prefix="baseos-beta6-") as td:
        tmp = Path(td)
        shells = [["/bin/sh"]]
        if shutil.which("busybox"):
            shells.append(["busybox", "sh"])

        # 1. SP os_sleep=0 in start.sh (clamshell targets only) + PortMaster env exports
        card, mock_bin, rootfs, app = setup_mock_card(tmp / "card")
        try:
            env_dump = tmp / "ui-env.txt"
            make_exec(
                app / "bin" / "pocket-ui",
                f"""#!/bin/sh
env >"{env_dump}"
echo "UI_RAN $(cat "$(dirname "$0")/../RELEASE" 2>/dev/null || echo ?)" >>"${{MOCK_LOG:-/dev/null}}"
exit 0
""",
            )
            os_sleep = tmp / "os_sleep"
            for target, expect_zero in (("rg35xxsp", True), ("rg34xxsp", True), ("rgsp", True), ("rg35xxplus", False), ("rg40xxh", False)):
                os_sleep.write_text("16\n", encoding="utf-8")
                env = card_env(tmp, mock_bin, rootfs, target, f"lid-{target}", BASEOS_OS_SLEEP=str(os_sleep))
                assert boot(card, env).returncode == 0
                got = os_sleep.read_text(encoding="utf-8").strip()
                if expect_zero:
                    assert got == "0", f"{target}: expected os_sleep=0, got {got!r}"
                else:
                    assert got == "16", f"{target}: non-clamshell must not touch os_sleep, got {got!r}"
            # Verify PortMaster env vars exported by start.sh
            ui_env = env_dump.read_text(encoding="utf-8")
            for needle in (
                f"BRICK_CARD={card}",
                f"BRICK_PORTMASTER_DATA={card}/pocket-ui/portmaster",
                f"BRICK_PORTMASTER_HOME={card}/pocket-ui/portmaster/current/PortMaster",
                f"BRICK_PORTMASTER_RUNTIME={card}/pocket-ui/portmaster/current/runtime",
                f"BRICK_PORTMASTER_HELPER={app}/bin/portmaster",
                f"BRICK_PORTMASTER_RUN={app}/bin/portmaster-run",
                "BRICK_PORTS_DIR=/storage/roms/ports",
                "BRICK_PORTMASTER_CURL=/usr/bin/curl",
                "BRICK_FIRMWARE=/usr",
            ):
                assert needle in ui_env, f"missing {needle!r} in start.sh env"

            # 2. start.sh binds ROCKNIX TF2 strictly read-only at $VIEW/run/pocket-rocknix-tf2
            rocknix_storage = tmp / "rocknix-ext4"
            (rocknix_storage / "roms" / "snes").mkdir(parents=True)
            rocknix_mark = tmp / "rocknix-mark"
            rocknix_mark.write_text(f"{rocknix_storage}\n", encoding="utf-8")
            env = card_env(tmp, mock_bin, rootfs, "rg35xxsp", "rocknix-tf2", BASEOS_ROCKNIX_TF2_FILE=str(rocknix_mark))
            assert boot(card, env).returncode == 0
            lines = mock_lines(env)
            view = tmp / "run-rocknix-tf2" / "view"
            assert f"MOUNT --bind {rocknix_storage} {view}/run/pocket-rocknix-tf2" in lines, lines
            assert f"MOUNT -o remount,ro,bind {view}/run/pocket-rocknix-tf2" in lines, lines
            assert f"MOUNT --bind {card}/Roms {view}/storage/roms" in lines, "TF1 stays the active ROMs card"
        finally:
            rootfs.chmod(0o755)

        # 3. baseos-suspend: os_sleep=0 + last-millisecond hallkey check (closed->reopened aborts mem, open-lid power-button still suspends)
        suspend_bin = str(DEPLOY / "hwroot" / "usr" / "bin" / "baseos-suspend")
        for idx, shell in enumerate(shells):
            sdir = tmp / f"susp-{idx}"
            srun = sdir / "run"
            srun.mkdir(parents=True)
            spower = sdir / "state"
            sstats = sdir / "stats"
            sblank = sdir / "blank"
            sled = sdir / "work_led"
            smcu = sdir / "mcu_pwr"
            sos = sdir / "os_sleep"
            shk = sdir / "hallkey"
            slog = sdir / "suspend.log"
            hw_log = sdir / "hw.log"
            flip_flag = sdir / "flip-open"

            fake_hw = sdir / "brick-hw"
            make_exec(fake_hw, f'#!/bin/sh\necho "HW $*" >>"{hw_log}"\n[ "${{1:-}}" = bl-get ] && echo 88\nexit 0\n')
            fake_alsa = sdir / "alsactl"
            make_exec(
                fake_alsa,
                f"""#!/bin/sh
echo "ALSA $*" >>"{hw_log}"
if [ "${{1:-}}" = store ]; then
  : >"$3"
  [ -f "{flip_flag}" ] && printf '1\\n' >"{shk}"
fi
exit 0
""",
            )
            senv = os.environ.copy()
            senv.update({
                "BASEOS_TARGET": "rg35xxsp",
                "POCKETUI_DEVICE": "rg35xx-sp",
                "BASEOS_HW": str(fake_hw),
                "BASEOS_RUN": str(srun),
                "BASEOS_LOG": str(slog),
                "BASEOS_SYS_POWER": str(spower),
                "BASEOS_SUSPEND_STATS": str(sstats),
                "BASEOS_FB_BLANK": str(sblank),
                "BASEOS_WORK_LED": str(sled),
                "BASEOS_MCU_PWR": str(smcu),
                "BASEOS_OS_SLEEP": str(sos),
                "BASEOS_HALLKEY": str(shk),
                "BASEOS_ALSACTL": str(fake_alsa),
                "BASEOS_HDMI_CMD": str(sdir / "no-hdmi"),
                "BASEOS_BT_SERVICE": str(sdir / "no-bt"),
                "BASEOS_SYNC_SERVICE": str(sdir / "no-sync"),
                "BASEOS_PIDOF": "/bin/false",
            })

            # 3a. Lid closed at entry (0) -> reopened (1) during teardown -> ABORT mem, restore screen/LED/ALSA, and say so (exit 90,
            #     `sleep.rs` LID_REOPENED: awake at once, no wait for a suspend that never came)
            spower.write_text("freeze mem\n", encoding="utf-8")
            sstats.write_text("success: 5\n", encoding="utf-8")
            sblank.write_text("0\n", encoding="utf-8")
            sled.write_text("1\n", encoding="utf-8")
            smcu.write_text("1\n", encoding="utf-8")
            sos.write_text("16\n", encoding="utf-8")
            shk.write_text("0\n", encoding="utf-8")
            hw_log.write_text("", encoding="utf-8")
            flip_flag.write_text("1", encoding="utf-8")
            r = subprocess.run([*shell, suspend_bin], env=senv, capture_output=True, text=True, timeout=15)
            assert r.returncode == 90, (shell, r.returncode, r.stderr)
            assert sos.read_text(encoding="utf-8").strip() == "0", "os_sleep must be forced to 0 on SP"
            assert spower.read_text(encoding="utf-8").strip() == "freeze mem", "reopened lid must NEVER write mem to /sys/power/state"
            assert sblank.read_text(encoding="utf-8").strip() == "0", "display must be unblanked immediately"
            assert sled.read_text(encoding="utf-8").strip() == "1", "work LED must be restored"
            assert subprocess.run([*shell, suspend_bin, "busy"], env=senv).returncode == 1
            log_text = hw_log.read_text(encoding="utf-8")
            assert "HW bl-set 88" in log_text and "ALSA restore -f" in log_text, log_text
            assert wait_until(lambda: slog.exists() and "lid reopened before mem entry" in slog.read_text(encoding="utf-8"), 5)

            # 3a'. The lid asked for the sleep and is open again at entry -> exit 90, and nothing was switched off on the way
            flip_flag.unlink()
            sos.write_text("16\n", encoding="utf-8")
            shk.write_text("1\n", encoding="utf-8")
            hw_log.write_text("", encoding="utf-8")
            r = subprocess.run([*shell, suspend_bin], env={**senv, "POCKETUI_LID_SLEEP": "1"}, capture_output=True, text=True, timeout=15)
            assert r.returncode == 90, (shell, r.returncode, r.stderr)
            assert spower.read_text(encoding="utf-8").strip() == "freeze mem", "an open lid must never write mem"
            assert hw_log.read_text(encoding="utf-8") == "", "nothing goes off for a sleep that doesn't come"
            assert not (srun / "suspend-recovery.env").exists()
            assert subprocess.run([*shell, suspend_bin, "busy"], env=senv).returncode == 1

            # 3b. Lid closed at entry (0) and stays closed (0) -> writes mem normally!
            spower.write_text("freeze mem\n", encoding="utf-8")
            sos.write_text("16\n", encoding="utf-8")
            shk.write_text("0\n", encoding="utf-8")
            r = subprocess.run([*shell, suspend_bin], env=senv, capture_output=True, text=True, timeout=15)
            assert r.returncode == 0, (shell, r.stderr)
            assert sos.read_text(encoding="utf-8").strip() == "0"
            assert spower.read_text(encoding="utf-8").strip() == "mem"

            # 3c. Lid OPEN at entry (1, e.g. Power button press) -> must NOT falsely abort; enters mem normally!
            spower.write_text("freeze mem\n", encoding="utf-8")
            sos.write_text("16\n", encoding="utf-8")
            shk.write_text("1\n", encoding="utf-8")
            r = subprocess.run([*shell, suspend_bin], env=senv, capture_output=True, text=True, timeout=15)
            assert r.returncode == 0, (shell, r.stderr)
            assert sos.read_text(encoding="utf-8").strip() == "0"
            assert spower.read_text(encoding="utf-8").strip() == "mem"

        # 4. pocket-cards.sh ROCKNIX 2-partition TF2 mount (strictly read-only ext4, TF1 runs pocket-ui, normal TF2 unchanged)
        tf1 = tmp / "cards-tf1"
        (tf1 / "System").mkdir(parents=True)
        shutil.copy2(DEPLOY / "System" / "launch_frontend.sh", tf1 / "System" / "launch_frontend.sh")
        (tf1 / "pocket-ui" / "app").mkdir(parents=True)
        (tf1 / "pocket-ui" / "app" / "start.sh").write_text("#!/bin/sh\n", encoding="utf-8")
        for boot_marker in ("KERNEL", "SYSTEM"):
            rk_p1 = tmp / f"rk-p1-{boot_marker}"
            rk_p1.mkdir()
            (rk_p1 / boot_marker).write_bytes(b"rocknix")
            rk_p2 = tmp / f"rk-p2-{boot_marker}"
            (rk_p2 / "roms" / "gba").mkdir(parents=True)
            res, sd, _tf2_dir, mark = run_cards_hook(tmp / f"rk-run-{boot_marker}", "/dev/mmcblk1p1", tf1, rk_p1, tf2_p2=rk_p2)
            assert res.returncode == 0, (boot_marker, res.stderr)
            assert sd.resolve() == tf1.resolve(), f"{boot_marker}: TF1 must run pocket-ui"
            assert not mark.exists(), f"{boot_marker}: ROCKNIX TF2 must NOT write /run/pocket-ui-tf2"
            assert res.rocknix_mark.read_text().strip() == str(res.rocknix_dir)
            assert res.rocknix_dir.resolve() == rk_p2.resolve()
            # p1 turns read-only before TF1 or p2 is touched.
            assert res.mount_log[0] == f"MOUNT -o remount,ro {sd}", (boot_marker, res.mount_log)
            # noload: the foreign card's ext4 journal is never replayed (not one block written).
            assert f"MOUNT -t ext4 -o ro,noload,noatime /dev/mmcblk1p2 {res.rocknix_dir}" in res.mount_log, res.mount_log
        # A ROCKNIX card whose p2 is missing or does not mount: p1 (KERNEL, SYSTEM) never becomes the writable games card.
        # TF1 runs pocket-ui, no mark of either kind, nothing written on p1, however TF1 gets back on /mnt/sdcard.
        hook_shells = [s for s in (["busybox", "sh"], ["dash"], ["bash"]) if shutil.which(s[0])]
        assert hook_shells
        rk_p1 = tmp / "rk-p1-nostorage"
        rk_p1.mkdir()
        for name in ("KERNEL", "SYSTEM"):
            (rk_p1 / name).write_bytes(b"rocknix " + name.encode())
        before = {p.name: p.read_bytes() for p in rk_p1.iterdir()}
        for n, (shell, corrupt, fail_move) in enumerate(
                (s, c, f) for s in hook_shells for c in (False, True) for f in ("", "all", "peek")):
            what = (shell, corrupt, fail_move)
            res, sd, tf2_dir, mark = run_cards_hook(tmp / f"rk-nostorage-{n}", "/dev/mmcblk1p1", tf1, rk_p1,
                                                    p2_corrupt=corrupt, fail_move=fail_move, shell=shell)
            assert res.returncode == 0, (what, res.stderr)
            assert sd.resolve() == tf1.resolve(), (what, res.mount_log)
            assert not mark.exists() and not res.rocknix_mark.exists(), (what, res.stdout)
            assert not tf2_dir.is_symlink(), (what, "p1 is mounted as the games card", res.mount_log)
            assert not res.rocknix_dir.exists(), (what, res.mount_log)
            assert not [l for l in res.mount_log if l.startswith("MOUNT") and str(tf2_dir) in l], (what, res.mount_log)
            assert not [l for l in res.mount_log if "/dev/mmcblk1p1" in l], (what, "p1 is not mounted again", res.mount_log)
            assert {p.name: p.read_bytes() for p in rk_p1.iterdir()} == before, what
            assert "does not mount: pocket-ui runs from TF1" in res.stdout, (what, res.stdout)
            # TF1 does not mount either: p1 goes back in BaseOS's place, but read-only and without a mark.
            res, sd, tf2_dir, mark = run_cards_hook(tmp / f"rk-notf1-{n}", "/dev/mmcblk1p1", tf1, rk_p1,
                                                    p2_corrupt=corrupt, fail_move="all", fail_tf1_on_sd=True, shell=shell)
            assert res.returncode == 0 and sd.resolve() == rk_p1.resolve(), (what, res.mount_log)
            again = [l for l in res.mount_log if "/dev/mmcblk1p1" in l]
            assert again and all(" -o ro," in l for l in again), (what, again)
            assert not mark.exists() and not res.rocknix_mark.exists() and not tf2_dir.is_symlink(), what
            # /mnt/sdcard is busy: the cards stay, p1 is set read-only.
            res, sd, tf2_dir, mark = run_cards_hook(tmp / f"rk-busy-{n}", "/dev/mmcblk1p1", tf1, rk_p1,
                                                    p2_corrupt=corrupt, sd_busy=True, shell=shell)
            assert res.returncode == 0 and sd.resolve() == rk_p1.resolve(), (what, res.mount_log)
            assert f"MOUNT -o remount,ro {sd}" in res.mount_log, (what, res.mount_log)
            assert not mark.exists() and not res.rocknix_mark.exists() and not tf2_dir.is_symlink(), what
            assert not [l for l in res.mount_log if l.startswith("UMOUNT -l")], (what, res.mount_log)
            # TF1 does not mount at all, or has no pocket-ui: p1 stays in BaseOS's place, read-only. When it can't be turned
            # read-only there it comes off and is mounted again so, or an empty folder covers it.
            empty_tf1 = tmp / "cards-tf1-empty"
            empty_tf1.mkdir(exist_ok=True)
            for card1, dead in ((tf1, True), (empty_tf1, False)) if not corrupt and not fail_move else ():
                for stuck, busy in ((False, True), (True, False), (True, True)):
                    case = (what, card1.name, stuck, busy)
                    res, sd, tf2_dir, mark = run_cards_hook(tmp / f"rk-early-{n}-{card1.name}-{stuck}-{busy}",
                                                            "/dev/mmcblk1p1", card1, rk_p1, p2_corrupt=corrupt, fail_tf1=dead,
                                                            fail_remount=stuck, sd_busy=busy, shell=shell)
                    assert res.returncode == 0 and res.mount_log[0] == f"MOUNT -o remount,ro {sd}", (case, res.mount_log)
                    again = [l for l in res.mount_log if "/dev/mmcblk1p1" in l]
                    if stuck and busy:
                        assert not sd.is_symlink() and not any(sd.iterdir()), (case, res.mount_log)
                    else:
                        assert sd.resolve() == rk_p1.resolve(), (case, res.mount_log)
                        assert bool(again) == stuck and all(" -o ro," in l for l in again), (case, res.mount_log)
                    assert not mark.exists() and not res.rocknix_mark.exists() and not tf2_dir.is_symlink(), case
            # Busy writable p1 stays covered, even if TF1 cannot take its place.
            res, sd, tf2_dir, mark = run_cards_hook(tmp / f"rk-stuck-{n}", "/dev/mmcblk1p1", tf1, rk_p1,
                                                    p2_corrupt=corrupt, fail_move=fail_move, sd_busy=True,
                                                    fail_remount=True, shell=shell)
            assert res.returncode == 0 and sd.resolve() == tf1.resolve(), (what, res.mount_log)
            assert f"UMOUNT -l {sd}" not in res.mount_log, (what, res.mount_log)
            assert not mark.exists() and not tf2_dir.is_symlink(), what
            # And TF1 does not mount: p1 is there read-only, or covered by an empty folder.
            res, sd, tf2_dir, mark = run_cards_hook(tmp / f"rk-stuck-notf1-{n}", "/dev/mmcblk1p1", tf1, rk_p1,
                                                    p2_corrupt=corrupt, fail_move="all", fail_tf1_on_sd=True, sd_busy=True,
                                                    fail_remount=True, shell=shell)
            again = [l for l in res.mount_log if "/dev/mmcblk1p1" in l]
            assert res.returncode == 0 and all(" -o ro," in l for l in again), (what, again)
            assert not sd.is_symlink() and not any(sd.iterdir())
            assert {p.name: p.read_bytes() for p in rk_p1.iterdir()} == before, what
        # Normal 1-partition ROM TF2 card stays 100% unchanged even if mmcblk1p2 is absent.
        plain_tf2 = tmp / "plain-tf2"
        (plain_tf2 / "Roms" / "nes").mkdir(parents=True)
        res, sd, tf2_dir, mark = run_cards_hook(tmp / "plain-run", "/dev/mmcblk1p1", tf1, plain_tf2)
        assert res.returncode == 0 and sd.resolve() == tf1.resolve() and tf2_dir.resolve() == plain_tf2.resolve()
        assert mark.exists() and not res.rocknix_mark.exists()

        # 5. BaseOS PortMaster device-env.sh & portmaster-run.sh
        dev_env_sh = DEPLOY / "portmaster" / "device-env.sh"
        pm_run_sh = DEPLOY / "portmaster-run.sh"
        for shell in shells:
            subprocess.run([*shell, "-n", str(dev_env_sh)], check=True)
            subprocess.run([*shell, "-n", str(pm_run_sh)], check=True)
        for dev, expect_sticks, expect_res in (
            ("rg40xx-v", "1", "640x480"),
            ("rg35xx-sp", "0", "640x480"),
            ("rg35xx-h", "2", "640x480"),
            ("rgcubexx", "2", "720x720"),
            ("rg34xx", "0", "720x480"),
            ("rg34xx-sp", "2", "720x480"),
            ("rg28xx", "0", "640x480"),
        ):
            r = subprocess.run(
                ["/bin/sh", "-c", f'. "{dev_env_sh}"; printf "%s|%s|%s|%s|%s\\n" "$ANALOG_STICKS" "${{DISPLAY_WIDTH}}x${{DISPLAY_HEIGHT}}" "$CFW_GLIBC" "$DEVICE_HAS_ARMHF" "$DEVICE_NAME"'],
                env={**os.environ, "POCKETUI_DEVICE": dev},
                capture_output=True, text=True, check=True,
            )
            assert r.stdout.strip().startswith(f"{expect_sticks}|{expect_res}|235|Y|"), (dev, r.stdout)

        # Exercise portmaster-run.sh end-to-end with mock pocket-fb & portmaster-exec across audiocodec & HDMI routes
        pm_dir = tmp / "pm-run"
        pm_app = pm_dir / "app"
        (pm_app / "bin").mkdir(parents=True)
        (pm_app / "portmaster" / "lib").mkdir(parents=True)
        shutil.copy2(DEPLOY / "portmaster" / "device-env.sh", pm_app / "portmaster" / "device-env.sh")
        shutil.copy2(DEPLOY / "portmaster" / "asound.conf", pm_app / "portmaster" / "asound.conf")
        shutil.copy2(DEPLOY / "portmaster" / "session-asound.sh", pm_app / "portmaster" / "session-asound.sh")
        pm_root = pm_dir / "runtime"
        pm_root.mkdir()
        pm_run_dir = pm_dir / "run"
        pm_run_dir.mkdir()
        events = pm_dir / "events.log"
        captured_asound = pm_dir / "captured-asound.conf"
        captured_env = pm_dir / "captured-env.txt"
        make_exec(pm_app / "bin" / "pocket-fb", f'#!/bin/sh\necho "FB $*" >>"{events}"\nexit 0\n')
        pm_amixer = pm_dir / "amixer"
        make_exec(pm_amixer, "#!/bin/sh\nexit 0\n")
        pm_cards = pm_dir / "cards"
        pm_cards.write_text(" 0 [audiocodec ]: audiocodec\n 2 [ahubhdmi ]: ahubhdmi\n", encoding="utf-8")
        pm_state = pm_dir / "state"
        pm_state.mkdir()
        make_exec(
            pm_app / "bin" / "portmaster-exec",
            f"""#!/bin/sh
echo "EXEC $*" >>"{events}"
cp -f "${{BRICK_PORTMASTER_ASOUND:-$BRICK_APP/portmaster/asound.conf}}" "{captured_asound}"
env >"{captured_env}"
exit 0
""",
        )
        launcher = pm_dir / "Celeste.sh"
        launcher.write_text("#!/bin/sh\necho ok\n", encoding="utf-8")
        for route, bt, want_pcm in (
            ("audiocodec", "", "card audiocodec"),
            ("ahubhdmi", "", "card ahubhdmi"),
            ("audiocodec", "AA:BB:CC:DD:EE:FF", "type bluealsa"),
        ):
            (pm_run_dir / "audio-route").write_text(f"{route}\n", encoding="utf-8")
            if bt:
                (pm_run_dir / "bt-audio").write_text(f"{bt}\n", encoding="utf-8")
            else:
                (pm_run_dir / "bt-audio").unlink(missing_ok=True)
            events.write_text("", encoding="utf-8")
            captured_asound.unlink(missing_ok=True)
            p_env = os.environ.copy()
            p_env.update({
                "BRICK_APP": str(pm_app),
                "BRICK_RUN": str(pm_run_dir),
                "BRICK_PORTMASTER_HOME": str(pm_dir / "PortMaster"),
                "BRICK_PORTMASTER_RUNTIME": str(pm_root),
                "SWAYSOCK": str(pm_dir / "sway.sock"),
                "POCKETUI_DEVICE": "rg35xx-sp",
                "BASEOS_SYS_SOUND": str(pm_dir / "no-usb-sys"),
                "BASEOS_PROC_ASOUND": str(pm_dir / "no-usb-proc"),
                "BASEOS_AMIXER": str(pm_amixer),
                "BASEOS_ASOUND_CARDS": str(pm_cards),
                "BASEOS_STATE": str(pm_state),
            })
            r = subprocess.run(["/bin/sh", str(pm_run_sh), str(launcher)], env=p_env, capture_output=True, text=True, timeout=15)
            assert r.returncode == 0, (route, bt, r.stderr)
            ev = events.read_text(encoding="utf-8").splitlines()
            assert any("pocket_port begin" in l for l in ev) and any("pocket_port end" in l for l in ev), ev
            asound_uncommented = "\n".join(l.split("#", 1)[0] for l in captured_asound.read_text(encoding="utf-8").splitlines())
            assert "dmix" not in asound_uncommented and want_pcm in asound_uncommented, (route, bt, asound_uncommented)
            cenv = captured_env.read_text(encoding="utf-8")
            for k in ("SDL_VIDEODRIVER=mali", "SDL_AUDIODRIVER=alsa", "ANBERNIC-keys", "BRICK_PORTMASTER_REPLACE_ASOUND=1", "BRICK_PORTMASTER_BIND_STORAGE=1"):
                assert k in cenv, (route, bt, k)

        # 6. es_systems.cfg contains the 3 newly wired ARM64 cores in exact default order
        es_cfg = (DEPLOY / "es_systems.cfg").read_text(encoding="utf-8")
        assert '<core default="true">yabasanshiro</core>' in es_cfg and '<core>yabause</core>' in es_cfg
        assert '<core default="true">mupen64plus_next</core>' in es_cfg and '<core>parallel_n64</core>' in es_cfg
        assert '<core default="true">pcsx_rearmed</core>' in es_cfg and '<core>swanstation</core>' in es_cfg

        # 7. Bluetooth headset volume via BlueALSA A2DP mixer controls + built-in speaker muted while bt-audio is active
        vol_bin = str(DEPLOY / "hwroot" / "usr" / "bin" / "volume")
        for idx, shell in enumerate(shells):
            vdir = tmp / f"btvol-{idx}"
            vstate = vdir / "state"
            vrun = vdir / "run"
            vstate.mkdir(parents=True)
            vrun.mkdir(parents=True)
            vcards = vdir / "cards"
            vcards.write_text(" 0 [audiocodec     ]: audiocodec - audiocodec\n", encoding="utf-8")
            vlog = vdir / "amixer.log"
            fake_amixer = vdir / "amixer"
            make_exec(
                fake_amixer,
                f"""#!/bin/sh
echo "AMIXER $*" >>"{vlog}"
if [ "${{1:-}}" = "-D" ] && [ "${{2:-}}" = "bluealsa" ] && [ "${{3:-}}" = "scontrols" ]; then
  printf "Simple mixer control 'Sony WH-1000XM4 A2DP',0\\n"
  printf "Simple mixer control 'Sony WH-1000XM4 SCO',0\\n"
  exit 0
fi
exit 0
""",
            )
            venv = os.environ.copy()
            venv.update({
                "BASEOS_AMIXER": str(fake_amixer),
                "BASEOS_STATE": str(vstate),
                "BASEOS_RUN": str(vrun),
                "BASEOS_ASOUND_CARDS": str(vcards),
            })
            # 7a. Connected Bluetooth headset: volume 40 updates the BlueALSA A2DP control and keeps the speaker silent.
            (vrun / "bt-audio").write_text("AA:BB:CC:DD:EE:FF\n", encoding="utf-8")
            vlog.write_text("", encoding="utf-8")
            subprocess.run([*shell, vol_bin, "40"], env=venv, check=True)
            out_40 = vlog.read_text(encoding="utf-8")
            assert "AMIXER -q -D bluealsa sset Sony WH-1000XM4 A2DP unmute 40%" in out_40, (shell, out_40)
            assert "SCO" not in out_40, (shell, out_40)
            assert "BT Volume" not in out_40, (shell, out_40)
            assert "sset SPK off" in out_40 and "sset LINEOUT off" not in out_40 and "sset lineout volume 0" in out_40, (shell, out_40)
            assert "sset SPK on" not in out_40, (shell, out_40)

            # 7b. Muting while on Bluetooth sets 0% mute on the BlueALSA A2DP control and keeps speaker off.
            vlog.write_text("", encoding="utf-8")
            subprocess.run([*shell, vol_bin, "mute"], env=venv, check=True)
            out_mute = vlog.read_text(encoding="utf-8")
            assert "AMIXER -q -D bluealsa sset Sony WH-1000XM4 A2DP 0% mute" in out_mute, (shell, out_mute)
            assert "sset SPK off" in out_mute and "sset SPK on" not in out_mute, (shell, out_mute)

            # 7c. Unmuting restores saved 40% on BlueALSA A2DP while speaker remains off.
            vlog.write_text("", encoding="utf-8")
            subprocess.run([*shell, vol_bin, "unmute"], env=venv, check=True)
            out_unmute = vlog.read_text(encoding="utf-8")
            assert "AMIXER -q -D bluealsa sset Sony WH-1000XM4 A2DP unmute 40%" in out_unmute, (shell, out_unmute)
            assert "sset SPK off" in out_unmute and "sset SPK on" not in out_unmute, (shell, out_unmute)

            # 7d. Disconnecting Bluetooth and running restore brings the internal speaker back on.
            (vrun / "bt-audio").unlink()
            vlog.write_text("", encoding="utf-8")
            subprocess.run([*shell, vol_bin, "restore"], env=venv, check=True)
            out_spk = vlog.read_text(encoding="utf-8")
            assert "sset SPK on" in out_spk and "sset LINEOUT on" in out_spk, (shell, out_spk)
            assert "bluealsa" not in out_spk, (shell, out_spk)


def _shells() -> list:
    return [["/bin/sh"]] + ([[shutil.which("busybox"), "sh"]] if shutil.which("busybox") else [])


def test_p0_ntp_sync_now_is_one_bounded_ask() -> None:
    """Sync time now (`systemctl restart systemd-timesyncd`): one bounded ntpd -q ask with its result as the exit code;
    the network time switch is respected (no service started when it is off, none twice when it runs)."""
    systemctl = str(DEPLOY / "hwroot" / "usr" / "bin" / "systemctl")
    for shell in _shells():
        with tempfile.TemporaryDirectory(prefix="baseos-ntp-") as td:
            tmp = Path(td)
            log = tmp / "calls.log"
            mode = tmp / "ntpd-mode"
            make_exec(tmp / "ntpd", f"""#!/bin/sh
echo "NTPD $*" >>"{log}"
case "$(cat "{mode}" 2>/dev/null)" in
  hang) exec sleep 30 ;;
  fail) exit 1 ;;
esac
exit 0
""")
            make_exec(tmp / "notify", f'#!/bin/sh\necho "NOTIFY" >>"{log}"\n')
            pidf = tmp / "baseos-ntp.pid"
            # BaseOS's supervisor: `run` stays in the foreground while network time is on (as the real one does).
            make_exec(tmp / "baseos-ntp", f"""#!/bin/sh
echo "SUPERVISOR $*" >>"{log}"
[ "$1" = run ] || exit 0
echo $$ >"{pidf}"
n=0; while [ "$n" -lt 100 ]; do sleep 0.1; n=$((n + 1)); done
""")
            state = tmp / "ntp-enabled"
            env = dict(os.environ, BASEOS_NTPD=str(tmp / "ntpd"), BASEOS_NTP_NOTIFY=str(tmp / "notify"),
                       BASEOS_NTP=str(tmp / "baseos-ntp"), BASEOS_NTP_STATE_FILE=str(state), BASEOS_NTP_PID_FILE=str(pidf),
                       BASEOS_NTP_LOG=str(tmp / "ntp.log"), BASEOS_NTP_ONESHOT_SECS="1",
                       BASEOS_NTP_SERVERS="0.pool.ntp.org 1.pool.ntp.org")

            def calls() -> list:
                return log.read_text(encoding="utf-8").splitlines() if log.exists() else []

            def sync_now() -> "tuple[int, float]":
                t0 = time.monotonic()
                r = subprocess.run([*shell, systemctl, "restart", "systemd-timesyncd"], env=env, capture_output=True,
                                   text=True, timeout=8)
                return r.returncode, time.monotonic() - t0

            def stop_supervisor() -> None:
                if pidf.exists():
                    try:
                        os.kill(int(pidf.read_text().strip()), signal.SIGKILL)
                    except (ProcessLookupError, ValueError):
                        pass
                    pidf.unlink()

            try:
                # a) No network (ntpd never answers), network time on, its service not running: the ask ends after its
                #    limit with a failure, and the service is started again in the background, once.
                state.write_text("yes\n", encoding="utf-8")
                mode.write_text("hang", encoding="utf-8")
                rc, took = sync_now()
                assert rc != 0 and took < 5, (shell, rc, took, calls())
                assert "NTPD -n -q -p 0.pool.ntp.org -p 1.pool.ntp.org" in calls(), calls()
                assert "NOTIFY" not in calls(), calls()
                assert wait_until(lambda: "SUPERVISOR run" in calls(), 5), calls()
                assert wait_until(pidf.exists, 5)
                # b) The service runs: an answer sets the clock (notify marks it synchronized), nothing starts twice.
                log.write_text("", encoding="utf-8")
                mode.write_text("ok", encoding="utf-8")
                rc, _ = sync_now()
                assert rc == 0 and "NOTIFY" in calls(), (rc, calls())
                time.sleep(0.3)
                assert "SUPERVISOR run" not in calls(), calls()
                stop_supervisor()
                # c) Network time off: the ask still sets the clock once, but no service is left running.
                state.write_text("no\n", encoding="utf-8")
                log.write_text("", encoding="utf-8")
                rc, _ = sync_now()
                assert rc == 0 and "NOTIFY" in calls(), (rc, calls())
                time.sleep(0.3)
                assert not [c for c in calls() if c.startswith("SUPERVISOR")], calls()
                # d) A server that refuses: the failure comes back as the exit code.
                mode.write_text("fail", encoding="utf-8")
                assert sync_now()[0] != 0
            finally:
                stop_supervisor()


def _suspend_env(tmp: Path, shell: "list | None" = None) -> "tuple[dict, Path, Path]":
    run_dir = tmp / "run"
    run_dir.mkdir()
    power_state = tmp / "state"
    power_state.write_text("freeze mem\n", encoding="utf-8")
    (tmp / "suspend_stats").write_text("success: 3\n", encoding="utf-8")
    hw_log = tmp / "hw.log"
    make_exec(tmp / "brick-hw", f'#!/bin/sh\necho "HW $*" >>"{hw_log}"\n[ "${{1:-}}" = bl-get ] && echo 88\nexit 0\n')
    env = dict(os.environ, BASEOS_HW=str(tmp / "brick-hw"), BASEOS_RUN=str(run_dir), BASEOS_LOG=str(tmp / "suspend.log"),
               BASEOS_SYS_POWER=str(power_state), BASEOS_SUSPEND_STATS=str(tmp / "suspend_stats"),
               BASEOS_FB_BLANK=str(tmp / "blank"), BASEOS_WORK_LED=str(tmp / "led"), BASEOS_MCU_PWR=str(tmp / "mcu"),
               BASEOS_HDMI_CMD=str(tmp / "no-hdmi"), BASEOS_VOLUME_CMD=str(tmp / "no-volume"),
               BASEOS_BT_SERVICE=str(tmp / "no-bt"), BASEOS_SYNC_SERVICE=str(tmp / "no-sync"),
               BASEOS_MDNS=str(tmp / "no-mdns"), BASEOS_SYSTEMCTL=str(tmp / "no-systemctl"),
               BASEOS_SELF_SH=" ".join(shell or []))
    return env, power_state, hw_log


def test_p0_suspend_lock_survives_sigkill_and_old_wakes_stand_down() -> None:
    """baseos-suspend: a suspend killed with SIGKILL (pocket-ui's timeout, no EXIT trap) never blocks the next suspend or
    the HDMI watcher, also when a program it started keeps running; a background job of an earlier wake stands down
    once a newer suspend published its number."""
    suspend = str(DEPLOY / "hwroot" / "usr" / "bin" / "baseos-suspend")
    for shell in _shells():
        with tempfile.TemporaryDirectory(prefix="baseos-slock-") as td:
            tmp = Path(td)
            env, power_state, hw_log = _suspend_env(tmp, shell)
            hang = tmp / "alsactl-hangs"
            escaped = tmp / "escaped.pid"
            # alsactl that hangs on store and leaves a helper behind outside the process group (a daemon).
            make_exec(tmp / "alsactl", f"""#!/bin/sh
echo "ALSA $*" >>"{hw_log}"
if [ "$1" = store ] && [ -e "{hang}" ]; then
  setsid sleep 30 </dev/null >/dev/null 2>&1 &
  echo $! >"{escaped}"
  exec sleep 30
fi
[ "$1" = store ] && : >"$3"
exit 0
""")
            env["BASEOS_ALSACTL"] = str(tmp / "alsactl")
            env["BASEOS_PIDOF"] = str(tmp / "pidof-none")
            make_exec(tmp / "pidof-none", "#!/bin/sh\nexit 1\n")

            def busy() -> bool:
                return subprocess.run([*shell, suspend, "busy"], env=env, timeout=10).returncode == 0

            # Whatever a check here leaves running, the helper in its own session too, ends with its block.
            hang.write_text("", encoding="utf-8")
            with spawn_group([*shell, suspend], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as p:
                assert wait_until(lambda: hw_log.exists() and "ALSA store" in hw_log.read_text(), 10), "suspend never reached alsactl"
                # A second suspend meanwhile is refused (one at a time).
                r = subprocess.run([*shell, suspend], env=env, capture_output=True, text=True, timeout=10)
                assert r.returncode == 1 and "already suspending" in r.stderr, (shell, r.returncode, r.stderr)
                os.killpg(p.pid, signal.SIGKILL)
                p.wait(timeout=5)
                assert wait_until(escaped.exists, 5)
                # The kernel let the lock go with the killed shell; the helper left running never had it.
                assert not busy(), (shell, "a killed suspend must not keep the lock (HDMI watcher would wait forever)")
            escaped.unlink()
            hang.unlink()
            power_state.write_text("freeze mem\n", encoding="utf-8")
            r = subprocess.run([*shell, suspend], env=env, capture_output=True, text=True, timeout=20)
            assert r.returncode == 0, (shell, r.returncode, r.stderr)
            assert power_state.read_text(encoding="utf-8").strip() == "mem", "the next suspend sleeps again"
            assert not busy()
            # The HDMI watcher's question: busy while a suspend holds the lock, free once it is killed.
            hang.write_text("", encoding="utf-8")
            hw_log.write_text("", encoding="utf-8")
            power_state.write_text("freeze mem\n", encoding="utf-8")
            with spawn_group([*shell, suspend], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as p:
                assert wait_until(lambda: "ALSA store" in hw_log.read_text() and escaped.exists(), 10)
                assert busy(), (shell, "a suspend under way holds the lock")
                os.killpg(p.pid, signal.SIGKILL)
                p.wait(timeout=5)
                assert not busy(), shell

        # The radios of a wake come back in the background; a newer suspend (its number published, with or without a
        # trailing newline, plus its own note of the radios) makes that job stand down before its next step: it neither
        # starts Bluetooth nor drops the new note.
        for gen_end in ("\n", ""):
            with tempfile.TemporaryDirectory(prefix="baseos-sgen-") as td:
                tmp = Path(td)
                env, power_state, hw_log = _suspend_env(tmp, shell)
                make_exec(tmp / "alsactl", f'#!/bin/sh\necho "ALSA $*" >>"{hw_log}"\n[ "$1" = store ] && : >"$3"\nexit 0\n')
                make_exec(tmp / "pidof", "#!/bin/sh\n[ \"$1\" = wpa_supplicant ]\n")
                make_exec(tmp / "ifconfig", f'#!/bin/sh\necho "IFCONFIG $*" >>"{hw_log}"\n[ "$2" = up ] && sleep 1\nexit 0\n')
                make_exec(tmp / "bt", f'#!/bin/sh\necho "BT $*" >>"{hw_log}"\n[ "$1" = status ] && exit 0\nexit 0\n')
                for name in ("systemctl", "killall"):
                    make_exec(tmp / name, "#!/bin/sh\nexit 0\n")
                env.update(BASEOS_ALSACTL=str(tmp / "alsactl"), BASEOS_PIDOF=str(tmp / "pidof"),
                           BASEOS_IFCONFIG=str(tmp / "ifconfig"), BASEOS_BT_SERVICE=str(tmp / "bt"),
                           BASEOS_SYSTEMCTL=str(tmp / "systemctl"), BASEOS_KILLALL=str(tmp / "killall"))
                run_dir = Path(env["BASEOS_RUN"])
                r = subprocess.run([*shell, suspend], env=env, capture_output=True, text=True, timeout=20)
                assert r.returncode == 0, (shell, r.stderr)
                want = run_dir / "restore-radios.want"
                assert {"wifi=1", "bt=1"} <= set(want.read_text(encoding="utf-8").split()), "the wake's radios are noted before the lock goes"
                assert wait_until(lambda: "IFCONFIG wlan0 up" in hw_log.read_text(), 5)
                gen = run_dir / "restore-radios.gen"
                n = int(gen.read_text().strip()) if gen.exists() else 0
                # What a newer suspend publishes while this job still waits on the interface.
                gen.write_text(f"{n + 1}{gen_end}", encoding="utf-8")
                want.write_text("wifi=1\nbt=1\n", encoding="utf-8")
                time.sleep(2.0)
                assert "BT start" not in hw_log.read_text(), (shell, repr(gen_end), hw_log.read_text())
                assert want.exists(), (shell, repr(gen_end), "an older wake's job never drops a newer suspend's note")
                # The job of the newest wake does its work and drops its own note.
                r = subprocess.run([*shell, suspend], env=env, capture_output=True, text=True, timeout=20)
                assert r.returncode == 0, (shell, r.stderr)
                assert wait_until(lambda: "BT start" in hw_log.read_text(), 8), hw_log.read_text()
                assert wait_until(lambda: not want.exists(), 5)


def _radio_mocks(tmp: Path, env: dict, hw_log: Path) -> None:
    """A Pocket with Wi-Fi and Bluetooth on: every call logged. `<tmp>/<name>-hangs` makes that step hang, `bt-starting` the
    start of Bluetooth."""
    make_exec(tmp / "alsactl", f"""#!/bin/sh
echo "ALSA $*" >>"{hw_log}"
if [ "$1" = store ]; then echo half >"$3"; [ -e "{tmp}/alsa-hangs" ] && exec sleep 30; fi
exit 0
""")
    make_exec(tmp / "pidof", "#!/bin/sh\n[ \"$1\" = wpa_supplicant ]\n")
    make_exec(tmp / "ifconfig", f"""#!/bin/sh
echo "IFCONFIG $*" >>"{hw_log}"
[ "$2" = up ] && [ -e "{tmp}/wifi-slow" ] && sleep 1
exit 0
""")
    make_exec(tmp / "bt", f"""#!/bin/sh
echo "BT $*" >>"{hw_log}"
[ "$1" = sleep ] && [ -e "{tmp}/bt-hangs" ] && exec sleep 30
[ "$1" = start ] && [ -e "{tmp}/bt-starting" ] && exec sleep 5
exit 0
""")
    make_exec(tmp / "killall", "#!/bin/sh\nexit 0\n")
    make_exec(tmp / "host-systemctl", f'#!/bin/sh\necho "HOST $*" >>"{hw_log}"\nexit 0\n')
    env.update(BASEOS_ALSACTL=str(tmp / "alsactl"), BASEOS_PIDOF=str(tmp / "pidof"), BASEOS_IFCONFIG=str(tmp / "ifconfig"),
               BASEOS_BT_SERVICE=str(tmp / "bt"), BASEOS_SYSTEMCTL=str(tmp / "host-systemctl"),
               BASEOS_KILLALL=str(tmp / "killall"))
    (tmp / "blank").write_text("0\n", encoding="utf-8")
    (tmp / "led").write_text("1\n", encoding="utf-8")
    (tmp / "mcu").write_text("1\n", encoding="utf-8")


def test_suspend_killed_on_its_way_down_is_recovered() -> None:
    """pocket-ui's time limit ends a suspend with SIGKILL wherever it is: `baseos-suspend --recover` brings the screen, the
    lights, the sound and the radios back, a second one changes nothing, and without it the next suspend still knows how
    things were."""
    suspend = str(DEPLOY / "hwroot" / "usr" / "bin" / "baseos-suspend")
    for shell in _shells():
        for hang, reached in (("alsa", "ALSA store"), ("bt", "BT sleep")):
            for recover in (True, False):
                case = (shell, hang, recover)
                with tempfile.TemporaryDirectory(prefix="baseos-rec-") as td:
                    tmp = Path(td)
                    env, power_state, hw_log = _suspend_env(tmp, shell)
                    _radio_mocks(tmp, env, hw_log)
                    run_dir = Path(env["BASEOS_RUN"])
                    note = run_dir / "suspend-recovery.env"

                    def value(name: str) -> str:
                        return (tmp / name).read_text(encoding="utf-8").strip()

                    def calls() -> list:
                        return hw_log.read_text(encoding="utf-8").splitlines() if hw_log.exists() else []

                    def run(*args: str) -> subprocess.CompletedProcess:
                        return subprocess.run([*shell, suspend, *args], env=env, capture_output=True, text=True, timeout=20)

                    # Nothing to recover: no step is taken.
                    assert run("--recover").returncode == 0 and not calls(), (case, calls())
                    # The mixer of an earlier sleep must not come back as this one's.
                    (run_dir / "mixer.1.state").write_text("old\n", encoding="utf-8")
                    (tmp / f"{hang}-hangs").write_text("", encoding="utf-8")
                    _kill_once([*shell, suspend], env, lambda: any(c.startswith(reached) for c in calls()))
                    (tmp / f"{hang}-hangs").unlink()
                    assert (value("blank"), value("led"), value("mcu")) == ("1", "0", "0"), (case, "dark, as the kill left it")
                    assert note.exists() and value("state") == "freeze mem", case
                    hw_log.write_text("", encoding="utf-8")
                    if recover:
                        r = run("--recover")
                        assert r.returncode == 0, (case, r.stderr)
                        assert value("state") == "freeze mem", (case, "a recovery never sleeps")
                    else:
                        r = run()
                        assert r.returncode == 0 and value("state") == "mem", (case, r.stderr)
                    assert (value("blank"), value("led"), value("mcu")) == ("0", "1", "1"), (case, calls())
                    assert [c for c in calls() if c.startswith("HW bl-set")][-1] == "HW bl-set 88", (case, calls())
                    restored = [c for c in calls() if c.startswith("ALSA restore")]
                    # Killed while the mixer was being saved: half a file (or an old one) is not put back.
                    assert bool(restored) == (hang == "bt" or not recover), (case, calls())
                    # Saved before the kill: that one counts, a second look would save what the half-way sleep left.
                    assert any(c.startswith("ALSA store") for c in calls()) == (not recover and hang == "alsa"), (case, calls())
                    assert wait_until(lambda: "BT start" in calls(), 8), (case, calls())
                    assert "IFCONFIG wlan0 up" in calls(), (case, calls())
                    assert not note.exists(), case
                    assert run("busy").returncode == 1, (case, "the lock is free")
                    assert wait_until(lambda: not (run_dir / "restore-radios.want").exists(), 5), case
                    hw_log.write_text("", encoding="utf-8")
                    assert run("--recover").returncode == 0 and not calls(), (case, "recovered once", calls())


def _card_that_hangs(path: Path) -> None:
    """A pipe nobody reads in a log's place: opening it for writing waits, as a write to a card that hangs does."""
    path.unlink(missing_ok=True)
    os.mkfifo(path)


def _card_is_back(path: Path) -> None:
    """Whatever still waits for that card writes its line and ends: nothing of a test stays behind."""
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
    time.sleep(0.5)
    os.close(fd)


def test_recovery_brings_the_screen_back_while_the_card_hangs() -> None:
    """The log is on the card, and a card that hangs is one reason a sleep is stopped: the recovery lights the screen first, and
    lights, sound and radios come back too, without waiting for a line in the log or for the lock."""
    suspend = str(DEPLOY / "hwroot" / "usr" / "bin" / "baseos-suspend")
    for shell in _shells():
        with tempfile.TemporaryDirectory(prefix="baseos-hang-") as td:
            tmp = Path(td)
            env, power_state, hw_log = _suspend_env(tmp, shell)
            _radio_mocks(tmp, env, hw_log)
            run_dir = Path(env["BASEOS_RUN"])

            def calls() -> list:
                return hw_log.read_text(encoding="utf-8").splitlines() if hw_log.exists() else []

            (tmp / "bt-hangs").write_text("", encoding="utf-8")
            _kill_once([*shell, suspend], env, lambda: "BT sleep" in calls())
            (tmp / "bt-hangs").unlink()
            assert (tmp / "blank").read_text().strip() == "1", shell
            _card_that_hangs(Path(env["BASEOS_LOG"]))
            hw_log.write_text("", encoding="utf-8")
            # The lock is still held as well (the killed suspend on its way out of the kernel).
            holder = subprocess.Popen(["flock", str(run_dir / "suspend.flock"), "sleep", "30"], start_new_session=True)
            try:
                assert wait_until(lambda: subprocess.run([*shell, suspend, "busy"], env=env).returncode == 0, 5)
                with spawn_group([*shell, suspend, "--recover"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as p:
                    assert wait_until(lambda: calls()[:1] == ["HW bl-set 88"], 2), (shell, "the screen comes first", calls())
                    assert (tmp / "blank").read_text().strip() == "0", shell
                    assert p.wait(timeout=10) == 0, shell
                    assert ((tmp / "led").read_text().strip(), (tmp / "mcu").read_text().strip()) == ("1", "1"), shell
                    assert wait_until(lambda: "BT start" in calls() and "IFCONFIG wlan0 up" in calls(), 5), (shell, calls())
                    assert power_state.read_text(encoding="utf-8").strip() == "freeze mem", shell
            finally:
                os.killpg(holder.pid, signal.SIGKILL)
                holder.wait()
                _end_own(str(tmp))
                _card_is_back(Path(env["BASEOS_LOG"]))


def test_recovery_leaves_a_suspend_at_work_alone() -> None:
    """A second suspend that is refused also asks for the recovery: the one at work goes on. One with SIGKILL waiting for it (stuck
    in the kernel) brings nothing back any more."""
    suspend = str(DEPLOY / "hwroot" / "usr" / "bin" / "baseos-suspend")
    for shell in _shells():
        with tempfile.TemporaryDirectory(prefix="baseos-atwork-") as td:
            tmp = Path(td)
            env, _, hw_log = _suspend_env(tmp, shell)
            _radio_mocks(tmp, env, hw_log)
            env["BASEOS_RECOVER_LOCK_TRIES"] = "2"
            (tmp / "bt-hangs").write_text("", encoding="utf-8")
            p = subprocess.Popen([*shell, suspend], env=env, start_new_session=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            try:
                assert wait_until(lambda: hw_log.exists() and "BT sleep" in hw_log.read_text(), 10), shell
                recover = [*shell, suspend, "--recover"]
                assert subprocess.run(recover, env=env, timeout=10).returncode == 0
                assert (tmp / "blank").read_text().strip() == "1", (shell, "still on its way down")
                # The same process as the kernel shows one that was killed and cannot die yet.
                proc = tmp / "proc" / str(p.pid)
                proc.mkdir(parents=True)
                (proc / "cmdline").write_bytes(Path("/proc", str(p.pid), "cmdline").read_bytes())
                (proc / "status").write_text("State:\tD (disk sleep)\nSigPnd:\t0000000000000100\nShdPnd:\t0000000000000100\n", encoding="utf-8")
                assert subprocess.run(recover, env=dict(env, BASEOS_PROC=str(tmp / "proc")), timeout=10).returncode == 0
                assert (tmp / "blank").read_text().strip() == "0", (shell, "it never comes back by itself")
            finally:
                os.killpg(p.pid, signal.SIGKILL)
                p.wait()
                _end_own(str(tmp))


def test_no_note_no_teardown() -> None:
    """Without the note nothing could be brought back: a suspend that cannot write it (a full /tmp) ends before anything goes off,
    and the radios of the wake before are still brought back."""
    suspend = str(DEPLOY / "hwroot" / "usr" / "bin" / "baseos-suspend")
    for shell in _shells():
        with tempfile.TemporaryDirectory(prefix="baseos-nonote-") as td:
            tmp = Path(td)
            env, power_state, hw_log = _suspend_env(tmp, shell)
            _radio_mocks(tmp, env, hw_log)
            run_dir = Path(env["BASEOS_RUN"])
            (tmp / "wifi-slow").write_text("", encoding="utf-8")
            assert subprocess.run([*shell, suspend], env=env, timeout=20).returncode == 0
            power_state.write_text("freeze mem\n", encoding="utf-8")
            hw_log.write_text("", encoding="utf-8")
            full = run_dir / "suspend-recovery.env.tmp"
            full.symlink_to("/dev/full")
            r = subprocess.run([*shell, suspend], env=env, capture_output=True, text=True, timeout=20)
            assert r.returncode == 1 and "not suspending" in r.stderr, (shell, r.returncode, r.stderr)
            assert [(tmp / n).read_text().strip() for n in ("blank", "led", "mcu")] == ["0", "1", "1"], shell
            calls = hw_log.read_text(encoding="utf-8").splitlines()
            assert power_state.read_text(encoding="utf-8") == "freeze mem\n" and "HW bl-set 0" not in calls, (shell, calls)
            assert wait_until(lambda: "BT start" in hw_log.read_text(), 5), (shell, "the wake before finishes", hw_log.read_text())
            _end_own(str(tmp))


def test_radios_are_never_lost_between_two_sleeps() -> None:
    """A suspend killed at any step, also right after the wake before it handed its radios on: they are in one of the two notes, and
    the recovery (or the next sleep) brings them back."""
    suspend = str(DEPLOY / "hwroot" / "usr" / "bin" / "baseos-suspend")
    for shell in _shells():
        with tempfile.TemporaryDirectory(prefix="baseos-twice-") as td:
            tmp = Path(td)
            env, power_state, hw_log = _suspend_env(tmp, shell)
            _radio_mocks(tmp, env, hw_log)
            run_dir = Path(env["BASEOS_RUN"])
            note, want = run_dir / "suspend-recovery.env", run_dir / "restore-radios.want"

            def calls() -> list:
                return hw_log.read_text(encoding="utf-8").splitlines()

            # Asleep and awake, Wi-Fi still on its way; then asleep again at once. Nothing answers as "on" any more.
            (tmp / "wifi-slow").write_text("", encoding="utf-8")
            assert subprocess.run([*shell, suspend], env=env, timeout=20).returncode == 0
            assert not note.exists() and want.exists(), shell
            make_exec(tmp / "pidof", "#!/bin/sh\nexit 1\n")
            bt = (tmp / "bt").read_text(encoding="utf-8")
            make_exec(tmp / "bt", bt.replace("exit 0\n", "") + '[ "$1" != status ]\n')
            power_state.write_text("freeze mem\n", encoding="utf-8")
            (tmp / "alsa-hangs").write_text("", encoding="utf-8")
            hw_log.write_text("", encoding="utf-8")
            _kill_once([*shell, suspend], env, lambda: any(c.startswith("ALSA store") for c in calls()))
            (tmp / "alsa-hangs").unlink()
            assert {"wifi=1", "bt=1"} <= set(note.read_text(encoding="utf-8").split()), (shell, note.read_text())
            hw_log.write_text("", encoding="utf-8")
            assert subprocess.run([*shell, suspend, "--recover"], env=env, timeout=20).returncode == 0
            assert wait_until(lambda: "BT start" in calls() and "IFCONFIG wlan0 up" in calls(), 8), (shell, calls())
            assert wait_until(lambda: not want.exists(), 5), shell
            # Killed with the screen on again and before the radios' job started: only they are missing. The last line of a note
            # counts without its newline too.
            for end in ("\n", ""):
                want.write_text(f"wifi=1\nbt=1{end}", encoding="utf-8")
                hw_log.write_text("", encoding="utf-8")
                assert subprocess.run([*shell, suspend, "--recover"], env=env, timeout=20).returncode == 0
                assert wait_until(lambda: "BT start" in calls(), 8), (shell, repr(end), calls())
                assert not any(c.startswith("HW ") for c in calls()), (shell, "the screen is left alone", calls())
                _end_own(str(tmp))
            want.unlink(missing_ok=True)
            note.write_text("bl=88\nled=1\nmcu=1\nhdmi=0\nwifi=0\nbt=1", encoding="utf-8")
            hw_log.write_text("", encoding="utf-8")
            assert subprocess.run([*shell, suspend, "--recover"], env=env, timeout=20).returncode == 0
            assert wait_until(lambda: "BT start" in calls(), 8), (shell, "the note's unfinished last line", calls())
            _end_own(str(tmp))

            # If publishing the generation file fails, normal suspend must abort before teardown,
            # while --recover must still bring radios back instead of skipping them.
            gen_blocker = run_dir / "restore-radios.gen.tmp"
            gen_blocker.mkdir(exist_ok=True)
            try:
                hw_log.write_text("", encoding="utf-8")
                r = subprocess.run([*shell, suspend], env=env, capture_output=True, text=True, timeout=20)
                assert r.returncode == 1, (shell, r.returncode, r.stderr)
                assert "could not publish" in r.stderr, (shell, r.stderr)
                assert "HW bl-set 0" not in calls() and (tmp / "blank").read_text().strip() == "0", (shell, calls())
                want.write_text("wifi=0\nbt=1\n", encoding="utf-8")
                hw_log.write_text("", encoding="utf-8")
                assert subprocess.run([*shell, suspend, "--recover"], env=env, timeout=20).returncode == 0
                assert wait_until(lambda: "BT start" in calls(), 8), (shell, "recover skipped radios when publish_gen failed", calls())
            finally:
                _end_own(str(tmp))
                shutil.rmtree(gen_blocker, ignore_errors=True)


def test_power_off_stops_radios_still_coming_back_from_sleep() -> None:
    """Power off right after a wake: the radios still on their way back stay down (no Bluetooth start after the cards are let
    go); one already starting is stopped before the power goes, with Settings' "on" kept (`sleep`, not `stop`)."""
    bin_dir = DEPLOY / "hwroot" / "usr" / "bin"
    for shell in _shells():
        for starting in (False, True):
            case = (shell, starting)
            with tempfile.TemporaryDirectory(prefix="baseos-offradio-") as td:
                tmp = Path(td)
                env, _, hw_log = _suspend_env(tmp, shell)
                _radio_mocks(tmp, env, hw_log)
                make_exec(tmp / "poweroff", f'#!/bin/sh\necho POWEROFF >>"{hw_log}"\n')
                env.update(BASEOS_POWEROFF=str(tmp / "poweroff"), BASEOS_TS_SERVICE=str(tmp / "no-ts"),
                           BASEOS_PROC_MOUNTS=str(tmp / "no-mounts"))
                (tmp / ("bt-starting" if starting else "wifi-slow")).write_text("", encoding="utf-8")

                def calls() -> list:
                    return hw_log.read_text(encoding="utf-8").splitlines()

                def off() -> list:
                    hw_log.write_text("", encoding="utf-8")
                    subprocess.run([*shell, str(bin_dir / "systemctl"), "poweroff"], env=env, check=True, timeout=20)
                    return calls()

                subprocess.run([*shell, str(bin_dir / "baseos-suspend")], env=env, check=True, timeout=20)
                step = "BT start" if starting else "IFCONFIG wlan0 up"
                assert wait_until(lambda: step in calls(), 5), (case, calls())
                after = off()
                assert "BT halt" in after and after.index("BT halt") < after.index("POWEROFF"), (case, after)
                assert "BT stop" not in after, (case, after)
                time.sleep(1.5)
                assert "BT start" not in calls(), (case, "Bluetooth started after the power off", calls())
                assert not own_processes(str(tmp)), (case, own_processes(str(tmp)))
                assert off() == ["BT halt", "POWEROFF"], (case, calls())
                # A wake that ends now leaves the radios off as well.
                subprocess.run([*shell, str(bin_dir / "baseos-suspend")], env=env, check=True, timeout=20)
                time.sleep(0.5)
                assert "BT start" not in calls() and "IFCONFIG wlan0 up" not in calls(), (case, calls())
                # A power off that failed leaves a Pocket that is on: its radios may start again.
                make_exec(tmp / "poweroff", "#!/bin/sh\nexit 1\n")
                r = subprocess.run([*shell, str(bin_dir / "systemctl"), "poweroff"], env=env, timeout=20)
                assert r.returncode == 1 and not (Path(env["BASEOS_RUN"]) / "power-off").exists(), case


def _bluetooth_service(tmp: Path, shell: list) -> "tuple[Path, dict]":
    """`brick-bluetooth` under `shell` with stand-ins for BaseOS's programs that work at once. `<tmp>/slow-end`: bluetoothd takes a
    second to end; `<tmp>/slow-chip`: the chip's attach takes long and does not listen to TERM."""
    svc = tmp / "brick-bluetooth"
    body = (DEPLOY / "hwroot" / "usr" / "bin" / "brick-bluetooth").read_text(encoding="utf-8")
    make_exec(svc, "#!" + " ".join(shell) + "\n" + body.split("\n", 1)[1])
    (tmp / "hci0").mkdir()
    for name in ("systemctl", "rfkill", "hciconfig", "volume"):
        make_exec(tmp / name, "#!/bin/sh\nexit 0\n")
    make_exec(tmp / "ctrl", f"""#!/bin/sh
[ -e "{tmp}/slow-chip" ] || {{ mkdir -p "{tmp}/hci0"; exit 0; }}
trap '' TERM
: >"{tmp}/attaching"
n=0; while [ "$n" -lt 100 ]; do sleep 0.1; n=$((n + 1)); done
""")
    make_exec(tmp / "pidof", f"""#!/bin/sh
case "$1" in bluetoothd) [ -e "{tmp}/daemon-up" ] ;; dbus-daemon) exit 0 ;; *) exit 1 ;; esac
""")
    make_exec(tmp / "bluetoothd", f"""#!/bin/sh
: >"{tmp}/daemon-up"
trap '[ -e "{tmp}/slow-end" ] && sleep 1; rm -f "{tmp}/daemon-up"; exit 0' TERM
while :; do sleep 0.05; done
""")
    make_exec(tmp / "bluetoothctl", """#!/bin/sh
case "$1" in
  --agent) while IFS= read -r l; do [ "$l" = default-agent ] && echo "Default agent request successful"; done ;;
  power) echo "Changing power $2 succeeded" ;;
  show) echo "Powered: yes" ;;
esac
exit 0
""")
    make_exec(tmp / "bluealsa", "#!/bin/sh\nwhile :; do sleep 0.05; done\n")
    bus = tmp / "bus"
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.bind(str(bus))
    sock.close()
    env = dict(os.environ, BASEOS_RUN=str(tmp / "run"), BASEOS_STATE=str(tmp / "state"), BASEOS_BT_HCI=str(tmp / "hci0"),
               BASEOS_BT_CTRL=str(tmp / "ctrl"), BASEOS_SYSTEMCTL=str(tmp / "systemctl"),
               BASEOS_BT_CTL=str(tmp / "bluetoothctl"), BASEOS_BLUEALSA=str(tmp / "bluealsa"),
               BASEOS_BT_DAEMON=str(tmp / "bluetoothd"), BASEOS_RFKILL=str(tmp / "rfkill"),
               BASEOS_HCICONFIG=str(tmp / "hciconfig"), BASEOS_BT_BUS=str(bus), BASEOS_PIDOF=str(tmp / "pidof"),
               BASEOS_VOLUME_CMD=str(tmp / "volume"), POCKETUI_DEVICE="rg40xx-v", BASEOS_BLUETOOTH="1")
    return svc, env


def test_bluetooth_goes_down_fast_and_a_start_right_after_waits_for_it() -> None:
    """Every sleep waits for `brick-bluetooth sleep`: its three programs end within milliseconds, and it notices. A start that
    comes while a sleep's stop is still under way (the sleep was killed while it waited) comes up after it."""
    for shell in _shells():
        with tempfile.TemporaryDirectory(prefix="baseos-btfast-") as td:
            tmp = Path(td)
            svc, env = _bluetooth_service(tmp, shell)

            def bt(verb: str) -> int:
                return subprocess.run([str(svc), verb], env=env, capture_output=True, text=True, timeout=60).returncode

            try:
                took = []
                for _ in range(2):  # the better of two: a busy computer is no slow script
                    assert bt("start") == 0 and bt("status") == 0, shell
                    t = time.monotonic()
                    assert bt("sleep") == 0, shell
                    took.append(time.monotonic() - t)
                    assert bt("status") != 0, shell
                assert min(took) < 2.0, (shell, took, "one second a program again")
                # The sleep is killed while bluetoothd takes its time, and the recovery starts Bluetooth at once.
                assert bt("start") == 0, shell
                (tmp / "slow-end").write_text("", encoding="utf-8")
                _kill_once([str(svc), "sleep"], env, (tmp / "run" / "bluetooth" / "stopping").exists)
                assert bt("start") == 0, shell
                (tmp / "slow-end").unlink()
                time.sleep(1.5)
                assert bt("status") == 0, (shell, "the start took the service that was ending for its own")
            finally:
                _stop_and_end(lambda: bt("stop"), str(tmp))


def test_power_off_and_a_bluetooth_start_never_overlap() -> None:
    """Bluetooth on its way up (from Settings, or after a wake) when the power goes: it ends with everything it started before the
    cards are let go, also in the middle of the chip's attach, which takes no TERM; and from then on nothing starts and nothing is
    written to the card's logs. A Bluetooth that runs is stopped the same way."""
    systemctl = str(DEPLOY / "hwroot" / "usr" / "bin" / "systemctl")
    for shell in _shells():
        for when in ("attaching", "ready", "just called"):
            case = (shell, when)
            with tempfile.TemporaryDirectory(prefix="baseos-btoff-") as td:
                tmp = Path(td)
                svc, env = _bluetooth_service(tmp, shell)
                order = tmp / "order"
                card = tmp / "card"
                card.mkdir()
                logs = card / "bluetooth.log", card / "boot.log"
                # What still runs of Bluetooth when the cards are let go, and when the power goes.
                look = f"""#!/bin/sh
echo "$(basename "$0") $(ls /proc | grep '^[0-9]*$' | while read -r p; do
  tr '\\000' ' ' <"/proc/$p/cmdline" 2>/dev/null | grep -E '{tmp}/(brick-bluetooth|ctrl|bluetoothd|bluetoothctl|bluealsa)' | grep -v grep
done 2>/dev/null | wc -l)" >>"{order}"
"""
                for name in ("umount", "poweroff"):
                    make_exec(tmp / name, look)
                (tmp / "mounts").write_text("x /run/pocket-tf2 x rw 0 0\n", encoding="utf-8")
                env.update(BASEOS_BT_SERVICE=str(svc), BASEOS_BT_LOG=str(logs[0]), BASEOS_LOG=str(logs[1]),
                           BASEOS_POWEROFF=str(tmp / "poweroff"), BASEOS_UMOUNT=str(tmp / "umount"), BASEOS_PROC_MOUNTS=str(tmp / "mounts"),
                           BASEOS_SYNC_SERVICE=str(tmp / "no-sync"), BASEOS_TS_SERVICE=str(tmp / "no-ts"), BASEOS_BT_HALT_WAIT="10")
                if when == "attaching":
                    (tmp / "hci0").rmdir()
                    (tmp / "slow-chip").write_text("", encoding="utf-8")
                p = subprocess.Popen([str(svc), "start"], env=env, start_new_session=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                try:
                    if when == "attaching":
                        assert wait_until((tmp / "attaching").exists, 10), case
                    elif when == "ready":
                        assert p.wait(timeout=20) == 0, case
                    t = time.monotonic()
                    assert subprocess.run([*shell, systemctl, "poweroff"], env=env, timeout=30).returncode == 0, case
                    assert time.monotonic() - t < 8, case
                    p.wait(timeout=5)
                    assert order.read_text(encoding="utf-8").split("\n")[:-1] == ["umount 0", "poweroff 0"], (case, order.read_text())
                    said = [f.read_text(encoding="utf-8") if f.exists() else "" for f in logs]
                    # Too late: Settings, or a wake's job that was just about to.
                    assert subprocess.run([str(svc), "start"], env=env, capture_output=True, timeout=20).returncode != 0, case
                    time.sleep(1.2)
                    left = [x for x in own_processes(str(tmp)) if "brick-bluetooth" in x or "/ctrl" in x]
                    assert not left, (case, left)
                    assert [f.read_text(encoding="utf-8") if f.exists() else "" for f in logs] == said, (case, "written after the cards were let go")
                finally:
                    _end_own(str(tmp))
                    if p.poll() is None:
                        os.killpg(p.pid, signal.SIGKILL)
                        p.wait()


def test_start_keeps_when_the_boot_before_last_wrote() -> None:
    """A start keeps the times of the card's logs before it adds its first line (they date a boot that ended without a clean
    shutdown), hands them to pocket-ui, and a second start in the same boot leaves them alone."""
    with tempfile.TemporaryDirectory(prefix="baseos-lastlogs-") as td:
        tmp = Path(td)
        card, mock_bin, rootfs, _ = setup_mock_card(tmp)
        logs = card / "pocket-ui" / "logs"
        logs.mkdir(parents=True, exist_ok=True)
        old = {"boot.log": 1_791_900_760, "bluetooth.log": 1_791_900_300}
        for name, at in old.items():
            (logs / name).write_text("the boot before\n", encoding="utf-8")
            os.utime(logs / name, (at, at))
        env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "lastlogs")
        for start in ("first", "second"):
            assert boot(card, env).returncode == 0, start
            assert (logs / "boot.log").stat().st_mtime > old["boot.log"] + 1000, "the start wrote to boot.log"
            marks = Path(json.loads(Path(env["MOCK_ENV_OUT"]).read_text(encoding="utf-8"))["POCKETUI_LAST_LOGS"])
            assert {f.name: int(f.stat().st_mtime) for f in marks.iterdir()} == old, start
        # A log without a word in it (a card that lost its last writes) says nothing: the half before it counts, or none.
        (logs / "boot.log").write_text("", encoding="utf-8")
        (logs / "bluetooth.log").write_text("", encoding="utf-8")
        (logs / "boot.log.old").write_text("the boot before\n", encoding="utf-8")
        os.utime(logs / "boot.log.old", (old["boot.log"], old["boot.log"]))
        env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "emptylog")
        assert boot(card, env).returncode == 0
        marks = tmp / "run-emptylog" / "last-logs"
        assert {f.name: int(f.stat().st_mtime) for f in marks.iterdir()} == {"boot.log": old["boot.log"]}
        # The very first start of a card has no boot before it: nothing kept, also not at its second start.
        for f in logs.iterdir():
            f.unlink()
        env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "firstever")
        for _ in range(2):
            assert boot(card, env).returncode == 0
            assert not list((tmp / "run-firstever" / "last-logs").iterdir())


def test_forced_power_off_leaves_a_line_and_never_waits_for_it() -> None:
    """brick-hw power-watch: the long hold is said in the log before the power goes, and a log that takes no more bytes (a card
    that hangs) does not hold up the power off."""
    cc = shutil.which("cc")
    if not cc:
        print("test-baseos.py: no cc on this computer, power-watch skipped")
        return
    with tempfile.TemporaryDirectory(prefix="baseos-pwatch-") as td:
        tmp = Path(td)
        subprocess.run([cc, "-O2", str(ROOT / "deploy" / "brick" / "brick-hw.c"), "-o", str(tmp / "brick-hw")], check=True, timeout=120)
        for stuck in (False, True):
            keys, fired, log = tmp / f"keys-{stuck}", tmp / f"fired-{stuck}", tmp / f"log-{stuck}"
            os.mkfifo(keys)
            r, w = os.pipe()
            if stuck:
                os.set_blocking(w, False)
                try:
                    while True:
                        os.write(w, b"x" * 4096)
                except BlockingIOError:
                    os.set_blocking(w, True)
            err = w if stuck else os.open(log, os.O_WRONLY | os.O_CREAT | os.O_APPEND)
            # The command notes what the log said when it ran.
            env = dict(os.environ, BRICK_POWER_DEV=str(keys), BRICK_POWER_CMD=f'cat "{log}" >"{fired}.part" 2>/dev/null; mv "{fired}.part" "{fired}"; exit 1')
            p = subprocess.Popen([str(tmp / "brick-hw"), "power-watch", "1"], env=env, stderr=err, start_new_session=True)
            try:
                with open(keys, "wb", buffering=0) as k:
                    k.write(struct.pack("qqHHi", 0, 0, 1, 116, 1))
                    t = time.monotonic()
                    assert wait_until(fired.exists, 8), (stuck, "the power off never came")
                    took = time.monotonic() - t
                    assert took < 5, (stuck, took)
                    # The power stayed on: nothing of the line's writer is left, and the next hold works.
                    children = Path("/proc", str(p.pid), "task", str(p.pid), "children")
                    assert wait_until(lambda: not children.read_text().split(), 3), (stuck, children.read_text())
                    fired.unlink()
                    k.write(struct.pack("qqHHi", 0, 0, 1, 116, 0) + struct.pack("qqHHi", 0, 0, 1, 116, 1))
                    assert wait_until(fired.exists, 8), (stuck, "the second hold did nothing")
                if not stuck:
                    assert "Power held for 1 s: forced power off" in fired.read_text(encoding="utf-8"), "said before the power goes"
            finally:
                os.killpg(p.pid, signal.SIGKILL)
                p.wait()
                for fd in {r, w, err}:
                    os.close(fd)


def test_p0_bluetooth_attach_mark_and_lock() -> None:
    """brick-bluetooth: BaseOS's /tmp/.init_bt left by an attach that died (no hci0, no rtk_hciattach) is removed and the
    chip attached once more; an attach still loading its firmware is waited for instead."""
    for shell in _shells():
        with tempfile.TemporaryDirectory(prefix="baseos-btattach-") as td:
            tmp = Path(td)
            log = tmp / "calls.log"
            svc = tmp / "app" / "brick-bluetooth"
            svc.parent.mkdir()
            body = (DEPLOY / "hwroot" / "usr" / "bin" / "brick-bluetooth").read_text(encoding="utf-8")
            make_exec(svc, "#!" + " ".join(shell) + "\n" + body.split("\n", 1)[1])
            hci = tmp / "hci0"
            mark = tmp / "init_bt"
            attacher = tmp / "attacher"
            # BaseOS's helper as it is: once the mark is there it never attaches again.
            make_exec(tmp / "setBluetooth.sh", f"""#!/bin/sh
if [ ! -f "{mark}" ]; then
  touch "{mark}"
  echo "ATTACH" >>"{log}"
  if [ -e "{tmp}/attach-dies" ]; then rm -f "{tmp}/attach-dies"
  else : >"{attacher}"; (sleep 0.3; mkdir -p "{hci}") </dev/null >/dev/null 2>&1 &
  fi
fi
""")
            make_exec(tmp / "pidof", f"""#!/bin/sh
case "$1" in
  bluetoothd) [ -e "{tmp}/daemon-up" ] ;;
  dbus-daemon) [ -e "{tmp}/dbus-up" ] ;;
  rtk_hciattach) [ -e "{attacher}" ] ;;
  *) exit 1 ;;
esac
""")
            for name in ("systemctl", "rfkill", "hciconfig", "volume"):
                make_exec(tmp / name, "#!/bin/sh\nexit 0\n")
            make_exec(tmp / "dbus-daemon", f'#!/bin/sh\n: >"{tmp}/dbus-up"\n')
            make_exec(tmp / "bluetoothd", f"""#!/bin/sh
: >"{tmp}/daemon-up"
trap 'rm -f "{tmp}/daemon-up"; exit 0' TERM
while :; do sleep 1; done
""")
            make_exec(tmp / "bluetoothctl", """#!/bin/sh
case "$1" in
  --agent) while IFS= read -r l; do [ "$l" = default-agent ] && echo "Default agent request successful"; done; exit 0 ;;
  power) echo "Changing power $2 succeeded" ;;
  show) echo "Powered: yes" ;;
esac
exit 0
""")
            make_exec(tmp / "bluealsa", "#!/bin/sh\nwhile :; do sleep 1; done\n")
            bus = tmp / "system_bus_socket"
            sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            sock.bind(str(bus))
            sock.close()
            btlog = tmp / "bluetooth.log"
            env = dict(os.environ, BASEOS_RUN=str(tmp / "run"), BASEOS_STATE=str(tmp / "state"), BASEOS_BT_HCI=str(hci),
                       BASEOS_BT_CTRL=str(tmp / "setBluetooth.sh"), BASEOS_SYSTEMCTL=str(tmp / "systemctl"),
                       BASEOS_BT_CTL=str(tmp / "bluetoothctl"), BASEOS_BLUEALSA=str(tmp / "bluealsa"),
                       BASEOS_BT_DAEMON=str(tmp / "bluetoothd"), BASEOS_DBUS_DAEMON=str(tmp / "dbus-daemon"),
                       BASEOS_DBUS_PIDFILE=str(tmp / "dbus.pid"), BASEOS_RFKILL=str(tmp / "rfkill"),
                       BASEOS_HCICONFIG=str(tmp / "hciconfig"), BASEOS_BT_BUS=str(bus), BASEOS_PIDOF=str(tmp / "pidof"),
                       BASEOS_VOLUME_CMD=str(tmp / "volume"), BASEOS_BT_HCI_WAIT="3", POCKETUI_DEVICE="rg40xx-v",
                       BASEOS_BLUETOOTH="1", BASEOS_BT_LOG=str(btlog), BASEOS_BT_INIT_MARK=str(mark))

            def attaches() -> int:
                return log.read_text(encoding="utf-8").splitlines().count("ATTACH") if log.exists() else 0

            def start_and_stop() -> subprocess.CompletedProcess:
                r = subprocess.run([str(svc), "start"], env=env, capture_output=True, text=True, timeout=60)
                subprocess.run([str(svc), "stop"], env=env, capture_output=True, text=True, timeout=60)
                assert wait_until(lambda: not own_processes(str(tmp)), 10), own_processes(str(tmp))
                return r

            def reset() -> None:
                for f in (mark, attacher, log, btlog):
                    f.unlink(missing_ok=True)
                if hci.exists():
                    hci.rmdir()

            # 1. The mark of an attach that died earlier (no hci0, no rtk_hciattach): removed, attached once, started.
            reset()
            mark.write_text("", encoding="utf-8")
            r = start_and_stop()
            assert r.returncode == 0, (shell, r.stdout, r.stderr, btlog.read_text() if btlog.exists() else "")
            assert attaches() == 1, log.read_text() if log.exists() else ""
            assert "removing the attach mark" in btlog.read_text(), btlog.read_text()
            # 2. The first attach of this start dies: the mark it left goes and the chip is attached a second time.
            reset()
            (tmp / "attach-dies").write_text("", encoding="utf-8")
            r = start_and_stop()
            assert r.returncode == 0, (shell, r.stdout, r.stderr, btlog.read_text())
            assert attaches() == 2, log.read_text()
            # 3. An attach still loading its firmware (rtk_hciattach running, the mark there): waited for, nothing doubled.
            reset()
            mark.write_text("", encoding="utf-8")
            attacher.write_text("", encoding="utf-8")
            later = threading.Timer(1.5, lambda: hci.mkdir())
            later.start()
            try:
                r = start_and_stop()
            finally:
                later.join()
            assert r.returncode == 0, (shell, r.stdout, r.stderr, btlog.read_text())
            assert attaches() == 0 and mark.exists(), log.read_text() if log.exists() else ""
            assert "still loading its firmware" in btlog.read_text(), btlog.read_text()


WPA_FAKE = r'''#!/usr/bin/env python3
"""wpa_cli as pocket-ui meets it: networks with their disabled flags, select_network turning the others off, FAIL for a
passphrase wpa_supplicant refuses, and a join that takes a few polls (the network before stays COMPLETED meanwhile)."""
import hashlib
import json, os, sys
path = os.environ["MOCK_WPA"]
st = json.load(open(path))
args = sys.argv[1:]
while args and args[0] in ("-p", "-i"):
    args = args[2:]
cmd, rest = args[0], args[1:]
def save():
    json.dump(st, open(path, "w"))
def net(i):
    return next(n for n in st["nets"] if n["id"] == int(i))
st.setdefault("log", []).append(" ".join(args))
out = "OK"
if cmd == "status":
    p = st.get("pending")
    if p is not None:
        st["polls"] = st.get("polls", 0) + 1
        target = net(p)
        if target["ssid"] in st.get("reach", []) and st["polls"] >= 3:
            st["cur"] = p; st["state"] = "COMPLETED"; st["pending"] = None
        elif target["ssid"] in st.get("badpsk", []) and st["polls"] >= 2:
            st["cur"] = None; st["state"] = "4WAY_HANDSHAKE"
    lines = ["wpa_state=" + st["state"]]
    if st["state"] == "COMPLETED" and st.get("cur") is not None:
        lines += ["ssid=" + net(st["cur"])["ssid"], "id=%d" % st["cur"]]
    out = "\n".join(lines)
elif cmd == "list_networks":
    out = "network id / ssid / bssid / flags\n" + "\n".join(
        "%d\t%s\tany\t%s" % (n["id"], n["ssid"], "[DISABLED]" if n["disabled"] else "") for n in st["nets"])
elif cmd == "scan_results":
    out = "bssid / frequency / signal level / flags / ssid\n" + "\n".join(
        "aa:bb:cc:dd:ee:%02x\t2412\t-45\t[WPA2-PSK-CCMP]\t%s" % (i, s) for i, s in enumerate(st["scan"]))
elif cmd == "add_network":
    i = max([n["id"] for n in st["nets"]] + [-1]) + 1
    st["nets"].append({"id": i, "ssid": "", "disabled": 1})
    out = str(i)
elif cmd == "set_network":
    n, key, val = net(rest[0]), rest[1], " ".join(rest[2:])
    if key == "psk":
        pw = val[1:-1] if val.startswith('"') else val
        if not 8 <= len(pw) <= 63:
            out = "FAIL"
    elif key == "ssid":
        n["ssid"] = val[1:-1] if val.startswith('"') else bytes.fromhex(val).decode()
elif cmd == "select_network":
    for n in st["nets"]:
        n["disabled"] = 0 if n["id"] == int(rest[0]) else 1
    st["pending"] = int(rest[0]); st["polls"] = 0
elif cmd == "enable_network":
    for n in st["nets"]:
        if rest[0] == "all" or n["id"] == int(rest[0]):
            n["disabled"] = 0
elif cmd == "remove_network":
    st["nets"] = [n for n in st["nets"] if n["id"] != int(rest[0])]
elif cmd == "save_config":
    st["saved"] = json.loads(json.dumps(st["nets"]))
save()
print(out)
'''


def test_p0_nmcli_columns_saved_networks_fail_answers_and_lease(cases: "set | None" = None) -> None:
    """nmcli on BaseOS: the scan list keeps its columns when IN-USE is empty; a join never leaves the other saved networks
    disabled (also not in the saved config); a refused passphrase is a failure; the network before's COMPLETED is no
    success; success only with a DHCP address."""
    nmcli = str(DEPLOY / "hwroot" / "usr" / "bin" / "nmcli")
    case = lambda n: cases is None or n in cases  # noqa: E731 (one case alone: revert proofs)
    for shell in _shells():
        with tempfile.TemporaryDirectory(prefix="baseos-nmcli-") as td:
            tmp = Path(td)
            wpa_state = tmp / "wpa.json"
            make_exec(tmp / "wpa_cli", WPA_FAKE)
            lease = tmp / "lease"
            calls = tmp / "calls.log"
            make_exec(tmp / "udhcpc", f'#!/bin/sh\necho "UDHCPC $*" >>"{calls}"\n[ -e "{tmp}/dhcp-ok" ] && : >"{lease}"\nexit 0\n')
            make_exec(tmp / "ip", f"""#!/bin/sh
case "$*" in
  *"addr show"*) [ -e "{lease}" ] && echo "3: wlan0    inet 198.51.100.50/24 scope global wlan0" ;;
  *"addr flush"*) echo "IP_FLUSH" >>"{calls}"; rm -f "{lease}" ;;
esac
exit 0
""")
            make_exec(tmp / "pidof", "#!/bin/sh\nexit 1\n")
            rfk = tmp / "rfkill" / "rfkill0"
            rfk.mkdir(parents=True)
            (rfk / "type").write_text("wlan\n", encoding="utf-8")
            (rfk / "soft").write_text("0\n", encoding="utf-8")
            (rfk / "hard").write_text("0\n", encoding="utf-8")
            (tmp / "net" / "wlan0").mkdir(parents=True)
            env = dict(os.environ, MOCK_WPA=str(wpa_state), BRICK_WPA_CLI=str(tmp / "wpa_cli"),
                       BRICK_WPA_SOCKETS=str(tmp / "sock"), BRICK_RFKILL=str(tmp / "rfkill"), BRICK_SCAN_WAIT="0",
                       BRICK_CONNECT_POLL="0.05", BASEOS_STATE=str(tmp / "state"), BASEOS_RUN=str(tmp / "run"),
                       BASEOS_NET_CLASS=str(tmp / "net"), BASEOS_UDHCPC=str(tmp / "udhcpc"), BASEOS_IP=str(tmp / "ip"),
                       BASEOS_PIDOF=str(tmp / "pidof"), BASEOS_WIFICTL=str(tmp / "no-wifictl"))

            def fresh(**extra) -> None:
                st = {"state": "COMPLETED", "cur": 0, "pending": None,
                      "nets": [{"id": 0, "ssid": "HomeNet", "disabled": 0}, {"id": 1, "ssid": "Office", "disabled": 0}],
                      "scan": ["HomeNet", "Cafe", "Cafe2"], "reach": ["HomeNet", "Office", "Cafe", "Cafe2"]}
                st.update(extra)
                wpa_state.write_text(json.dumps(st), encoding="utf-8")
                lease.write_text("", encoding="utf-8")  # HomeNet's address
                (tmp / "dhcp-ok").write_text("", encoding="utf-8")
                calls.write_text("", encoding="utf-8")

            def nm(*args: str) -> subprocess.CompletedProcess:
                return subprocess.run([*shell, nmcli, *args], env=env, capture_output=True, text=True, timeout=30)

            def wpa() -> dict:
                return json.loads(wpa_state.read_text(encoding="utf-8"))

            if case(1):
                # 1. Columns: a network that is not the connected one has an empty IN-USE, and still four fields.
                fresh()
                r = nm("-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "device", "wifi", "list")
                assert r.returncode == 0, r
                rows = r.stdout.splitlines()
                assert rows == ["*:HomeNet:100:WPA2", ":Cafe:100:WPA2", ":Cafe2:100:WPA2"], (shell, rows)
            if case(2):
                # 2. A new network joined: the other saved networks stay on, in wpa_supplicant and in the saved config.
                fresh()
                r = nm("-w", "5", "device", "wifi", "connect", "Cafe", "password", "goodpass1")
                assert r.returncode == 0 and "successfully activated" in r.stdout, (shell, r)
                st = wpa()
                assert st["cur"] == 2 and {n["ssid"]: n["disabled"] for n in st["saved"]} == {"HomeNet": 0, "Office": 0, "Cafe": 0}, st
                assert "IP_FLUSH" in calls.read_text(), "HomeNet's address must not stand in for Cafe's lease"
            if case(3):
                # 3. A passphrase wpa_supplicant refuses (FAIL): a failure at once, the half-made network gone, the rest on.
                fresh()
                r = nm("-w", "5", "device", "wifi", "connect", "Cafe2", "password", "short")
                assert r.returncode == 4 and "Secrets were required" in r.stderr, (shell, r)
                st = wpa()
                assert [n["ssid"] for n in st["nets"]] == ["HomeNet", "Office"] and all(n["disabled"] == 0 for n in st["nets"]), st
            if case(4):
                # 4. A network that never answers while the one before is still COMPLETED: no success, the others back on.
                fresh(reach=["HomeNet"])
                r = nm("-w", "1", "device", "wifi", "connect", "Cafe", "password", "goodpass1")
                assert r.returncode == 3 and "successfully" not in r.stdout, (shell, r)
                assert all(n["disabled"] == 0 for n in wpa()["nets"]), wpa()
            if case(5):
                # 5. Joined, but DHCP gives no address: a failure that says so (the network stays saved).
                fresh()
                (tmp / "dhcp-ok").unlink()
                r = nm("-w", "1", "device", "wifi", "connect", "Cafe", "password", "goodpass1")
                assert r.returncode == 3 and "no DHCP lease" in r.stderr, (shell, r)
                assert "Cafe" in [n["ssid"] for n in wpa()["saved"]]
            if case(6):
                # 6. connection up of a saved network: the same join (others on afterwards, address awaited).
                fresh()
                r = nm("-w", "5", "connection", "up", "uuid", "baseos-net-1")
                assert r.returncode == 0, (shell, r)
                assert wpa()["cur"] == 1 and all(n["disabled"] == 0 for n in wpa()["nets"]), wpa()
            if case(7):
                # 7. An SSID with quotes and a backslash reaches wpa_supplicant unchanged (hex).
                name = 'My "Net"\\'
                fresh(reach=[name])
                r = nm("-w", "5", "device", "wifi", "connect", name, "password", "goodpass1", "hidden", "yes")
                assert r.returncode == 0 and any(n["ssid"] == name for n in wpa()["nets"]), (shell, wpa()["nets"], r)


def test_p0_wifi_off_holds_after_a_late_radio(cases: "set | None" = None) -> None:
    """wifictl boot: Wi-Fi off stays off when wlan0 appears late (BaseOS can bring the radio up itself), also when the
    player switched it off while boot was waiting."""
    wifictl = str(DEPLOY / "hwroot" / "usr" / "bin" / "wifictl")
    case = lambda n: cases is None or n in cases  # noqa: E731 (one case alone: revert proofs)
    for shell in _shells():
        with tempfile.TemporaryDirectory(prefix="baseos-wifioff-") as td:
            tmp = Path(td)
            log = tmp / "calls.log"
            for name, tag in (("wpa_supplicant", "WPA_START"), ("udhcpc", "UDHCPC"), ("ifconfig", "IFCONFIG"),
                              ("systemctl", "HOSTCTL"), ("killall", "KILLALL"), ("baseos-mdns", "MDNS")):
                make_exec(tmp / name, f'#!/bin/sh\necho "{tag} $*" >>"{log}"\nexit 0\n')
            make_exec(tmp / "wpa_cli", "#!/bin/sh\nexit 1\n")
            make_exec(tmp / "pidof", "#!/bin/sh\nexit 1\n")
            rfk = tmp / "rfkill" / "rfkill0"
            rfk.mkdir(parents=True)
            (rfk / "type").write_text("wlan\n", encoding="utf-8")
            (rfk / "hard").write_text("0\n", encoding="utf-8")
            net = tmp / "net"
            net.mkdir()
            state = tmp / "state"
            env = dict(os.environ, BASEOS_STATE=str(state), BASEOS_RUN=str(tmp / "run"), BASEOS_NET_CLASS=str(net),
                       BRICK_RFKILL=str(tmp / "rfkill"), BRICK_WPA_SOCKETS=str(tmp / "sock"),
                       BRICK_WPA_CLI=str(tmp / "wpa_cli"), BASEOS_WPA_SUPPLICANT=str(tmp / "wpa_supplicant"),
                       BASEOS_UDHCPC=str(tmp / "udhcpc"), BASEOS_IFCONFIG=str(tmp / "ifconfig"),
                       BASEOS_SYSTEMCTL=str(tmp / "systemctl"), BASEOS_KILLALL=str(tmp / "killall"),
                       BASEOS_MDNS=str(tmp / "baseos-mdns"), BASEOS_PIDOF=str(tmp / "pidof"),
                       BASEOS_WIFI_WAIT_BOOT="20", BASEOS_WPA_WAIT="2", BASEOS_WPA_POLL="0.05")

            def text() -> str:
                return log.read_text(encoding="utf-8") if log.exists() else ""

            def reset(off: bool) -> None:
                if (net / "wlan0").exists():
                    (net / "wlan0").rmdir()
                state.mkdir(exist_ok=True)
                (state / "wifi-off").unlink(missing_ok=True)
                if off:
                    (state / "wifi-off").write_text("", encoding="utf-8")
                (rfk / "soft").write_text("0\n", encoding="utf-8")
                log.write_text("", encoding="utf-8")

            if case(1):
                # 1. Booted with Wi-Fi off, the radio appears late and unblocked: it is blocked and kept down.
                reset(off=True)
                with spawn_group([*shell, wifictl, "boot"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as p:
                    time.sleep(0.6)
                    (net / "wlan0").mkdir()
                    p.wait(timeout=20)
                assert (rfk / "soft").read_text().strip() == "1", (shell, "late radio with Wi-Fi off must be blocked", text())
                assert "IFCONFIG wlan0 down" in text() and "WPA_START" not in text(), text()
            if case(2):
                # 2. Off while boot waits for the radio: boot reads the choice again and keeps it off.
                reset(off=False)
                with spawn_group([*shell, wifictl, "boot"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as p:
                    time.sleep(0.4)
                    assert subprocess.run([*shell, wifictl, "disable"], env=env, timeout=10).returncode == 0
                    (rfk / "soft").write_text("0\n", encoding="utf-8")  # BaseOS's own start unblocks it again
                    (net / "wlan0").mkdir()
                    p.wait(timeout=20)
                assert (rfk / "soft").read_text().strip() == "1", (shell, text())
                assert "WPA_START" not in text(), text()
            if case(3):
                # 3. On as before: a late radio with Wi-Fi on comes up.
                reset(off=False)
                with spawn_group([*shell, wifictl, "boot"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as p:
                    time.sleep(0.4)
                    (net / "wlan0").mkdir()
                    p.wait(timeout=30)
                assert (rfk / "soft").read_text().strip() == "0" and "WPA_START" in text(), text()


def test_p0_update_restart_before_screen_change_and_syncthing_stops() -> None:
    """start.sh: pocket-ui ends with 75 (an update installed) while a screen switch was asked: the update restart wins
    (the new version starts), and Syncthing, which writes to /storage from this start's view, is stopped first."""
    with tempfile.TemporaryDirectory(prefix="baseos-ota75-") as td:
        tmp = Path(td)
        card, mock_bin, rootfs, app = setup_mock_card(tmp)
        try:
            make_exec(app / "bin" / "syncthing", "#!/bin/sh\nexit 0\n")
            make_exec(app / "hwroot" / "usr" / "bin" / "brick-syncthing", '#!/bin/sh\necho "SYNCTHING $*" >>"$MOCK_LOG"\nexit 0\n')
            make_exec(app / "hwroot" / "usr" / "bin" / "wifictl", "#!/bin/sh\nexit 0\n")
            once = tmp / "once"
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "ota75", MOCK_UI_RC_ONCE=str(once), BASEOS_WIFI="1",
                           MOCK_UI_SWITCH="lcd")
            r = boot(card, env)
            assert r.returncode == 0, (r.stdout, r.stderr)
            log = boot_log(card)
            assert "pocket-ui installed an update: restarting from the program folder" in log, log
            assert "the HDMI switch (lcd) waits for the new version" in log, log
            assert "pocket-ui stopped for HDMI switch" not in log, log
            lines = mock_lines(env)
            assert lines.count("SYNCTHING stop") == 1, lines
            assert len([l for l in lines if l.startswith("UI_RAN")]) == 2, lines
        finally:
            rootfs.chmod(0o755)


def test_beta7_panel_refresh_reset_nets() -> None:
    """Beta 7 Feature 1: start.sh (boot, exit/SIGKILL 137) and baseos-hdmi (switch hdmi / switch lcd)
    always restore stock panel timings via BASEOS_PANEL_RESET."""
    with tempfile.TemporaryDirectory(prefix="baseos-b7-panel-") as td:
        tmp = Path(td)
        card, mock_bin, rootfs, app = setup_mock_card(tmp / "card")
        try:
            reset_node = tmp / "panel_reset"
            disp_sys_boot = tmp / "boot_disp_sys"

            # 0. Missing / unreadable disp_sys MUST be treated conservatively (never blindly write reset!).
            reset_node.write_text("", encoding="utf-8")
            env_missing_disp = card_env(
                tmp, mock_bin, rootfs, "rg35xxsp", "panel-no-disp",
                BASEOS_PANEL_RESET=str(reset_node),
                BASEOS_DISP_SYS=str(tmp / "missing-disp-sys"),
            )
            assert boot(card, env_missing_disp).returncode == 0
            assert reset_node.read_text(encoding="utf-8") == "", "unreadable disp_sys must NOT trigger panel refresh reset"

            # 1. Idle LCD boot with confirmed lcd output writes "1\n" into reset node.
            disp_sys_boot.write_text("screen 0:\n\tlcd output\tbacklight( 50)\tfps:60.0\t 640x 480\n", encoding="utf-8")
            reset_node.write_text("", encoding="utf-8")
            env = card_env(
                tmp, mock_bin, rootfs, "rg35xxsp", "panel-ok",
                BASEOS_PANEL_RESET=str(reset_node),
                BASEOS_DISP_SYS=str(disp_sys_boot),
            )
            assert boot(card, env).returncode == 0
            assert reset_node.read_text(encoding="utf-8").strip() == "1", "boot/exit must reset panel refresh"

            # 2. Simulated SIGKILL crash (exit 137) of pocket-ui still resets panel refresh when LCD owns disp0.
            reset_node.write_text("", encoding="utf-8")
            env_kill = card_env(
                tmp, mock_bin, rootfs, "rg35xxsp", "panel-kill",
                BASEOS_PANEL_RESET=str(reset_node),
                BASEOS_DISP_SYS=str(disp_sys_boot),
                MOCK_UI_RC="137",
            )
            r_kill = boot(card, env_kill)
            assert r_kill.returncode == 137
            assert reset_node.read_text(encoding="utf-8").strip() == "1", "crash exit must reset panel refresh"
        finally:
            rootfs.chmod(0o755)

        # 3. baseos-hdmi switch hdmi (before dispdbg) and switch lcd (after unblank) both write "1\n" to reset.
        hdmi_bin = str(DEPLOY / "hwroot" / "usr" / "bin" / "baseos-hdmi")
        for idx, shell in enumerate(_shells()):
            sdir = tmp / f"hdmi-{idx}"
            extcon = sdir / "extcon"
            dispdbg = sdir / "dispdbg"
            extcon.mkdir(parents=True)
            dispdbg.mkdir(parents=True)
            (extcon / "state").write_text("HDMI=1\n", encoding="utf-8")
            disp_sys = sdir / "disp_sys"
            disp_sys.write_text("screen 0:\n\tlcd output\tbacklight( 50)\tfps:60.0\t 640x 480\n", encoding="utf-8")
            for f in ("name", "command", "param", "start"):
                (dispdbg / f).write_text("", encoding="utf-8")
            fb_blank = sdir / "blank"
            fb_blank.write_text("0\n", encoding="utf-8")
            fb_size = sdir / "fb_size"
            fb_size.write_text("640x480\n", encoding="utf-8")
            cards = sdir / "cards"
            cards.write_text(" 0 [audiocodec ]: audiocodec\n 2 [ahubhdmi ]: ahubhdmi\n", encoding="utf-8")
            panel_reset = sdir / "panel_reset"
            panel_reset.write_text("", encoding="utf-8")
            fake_hw = sdir / "brick-hw"
            make_exec(
                fake_hw,
                f"""#!/bin/sh
case "$1" in
  fb-size) cat "{fb_size}" ;;
  fb-resize) printf '%sx%s\\n' "$2" "$3" >"{fb_size}" ;;
  disp-layer|fb-clear|bl-set) exit 0 ;;
esac
""",
            )
            fake_vol = sdir / "volume"
            make_exec(fake_vol, "#!/bin/sh\nexit 0\n")
            henv = dict(
                os.environ,
                BASEOS_HDMI_EXTCON=str(extcon),
                BASEOS_HDMI_SWITCH=str(sdir / "no-sw"),
                BASEOS_DISP_SYS=str(disp_sys),
                BASEOS_DISPDBG=str(dispdbg),
                BASEOS_FB_BLANK=str(fb_blank),
                BASEOS_ASOUND_CARDS=str(cards),
                BASEOS_HW=str(fake_hw),
                BASEOS_VOLUME_CMD=str(fake_vol),
                BASEOS_STATE=str(sdir / "state"),
                BASEOS_RUN=str(sdir / "run"),
                BASEOS_PANEL_RESET=str(panel_reset),
                BASEOS_HDMI_WAIT_STEPS="3",
                BASEOS_HDMI_WAIT_STEP_SECS="0.01",
                BASEOS_HDMI_SETTLE_SECS="0",
                BASEOS_HDMI_UNBLANK_SECS="0",
                BASEOS_TARGET="rg35xxsp",
            )
            # Real hardware sequence: disp0 starts on LCD; reset_panel_refresh runs while LCD still owns
            # disp0, then dispdbg switches disp0 to HDMI output.
            disp_sys.write_text("screen 0:\n\tlcd output\tbacklight( 50)\tfps:60.0\t 640x 480\n", encoding="utf-8")
            (dispdbg / "start").write_text("", encoding="utf-8")
            henv_wait = dict(henv, BASEOS_HDMI_WAIT_STEPS="40", BASEOS_HDMI_WAIT_STEP_SECS="0.02")
            with spawn_group([*shell, hdmi_bin, "switch", "hdmi"], env=henv_wait, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as proc_h:
                for _ in range(100):
                    if (dispdbg / "start").read_text(encoding="utf-8").strip() == "1":
                        disp_sys.write_text("screen 0:\n\thdmi output mode(10)\tfps:60.0\t1920x1080\n", encoding="utf-8")
                        break
                    time.sleep(0.01)
                out_h, err_h = proc_h.communicate(timeout=15)
            assert proc_h.returncode == 0, (shell, out_h, err_h)
            assert panel_reset.read_text(encoding="utf-8").strip() == "1", (shell, "switch hdmi from LCD must reset panel refresh before dispdbg")

            # If HDMI already owns disp0, baseos-hdmi must NOT poke LCD panel_reset!
            panel_reset.write_text("", encoding="utf-8")
            r_h2 = subprocess.run([*shell, hdmi_bin, "switch", "hdmi"], env=henv, capture_output=True, text=True, timeout=15)
            assert r_h2.returncode == 0, (shell, r_h2.stdout, r_h2.stderr)
            assert panel_reset.read_text(encoding="utf-8") == "", (shell, "panel_reset must not run when HDMI already owns disp0")

            panel_reset.write_text("", encoding="utf-8")
            disp_sys.write_text("screen 0:\n\tlcd output\tbacklight( 50)\tfps:60.0\t 640x 480\n", encoding="utf-8")
            r_l = subprocess.run([*shell, hdmi_bin, "switch", "lcd"], env=henv, capture_output=True, text=True, timeout=15)
            assert r_l.returncode == 0, (shell, r_l.stdout, r_l.stderr)
            assert panel_reset.read_text(encoding="utf-8").strip() == "1", (shell, "switch lcd must reset panel refresh")


def test_beta7_usb_audio_volume_pactl_and_session_asound() -> None:
    """Beta 7 Feature 3: USB-C audio detection (playback-only, ignores built-in/mics), volume shim
    (mutes audiocodec, drives HW mixer OR sets usb-softvol, restores speaker on unplug), pactl sink
    priority (BT > HDMI > USB > Codec), and PortMaster session asound.conf without dmix."""
    asound_txt = (DEPLOY / "asoundrc").read_text(encoding="utf-8")
    assert_no_ipc_plugins(asound_txt)
    assert "pcm.pocket_usb" in asound_txt and "nonblock true" in asound_txt, asound_txt

    vol = str(DEPLOY / "hwroot" / "usr" / "bin" / "volume")
    pactl = str(DEPLOY / "hwroot" / "usr" / "bin" / "pactl")
    pm_run = str(DEPLOY / "portmaster-run.sh")

    for idx, shell in enumerate(_shells()):
        with tempfile.TemporaryDirectory(prefix=f"baseos-b7-usb-{idx}-") as td:
            tmp = Path(td)
            state = tmp / "state"
            run = tmp / "run"
            run.mkdir()
            sys_sound = tmp / "sys_sound"
            proc_asound = tmp / "proc_asound"
            cards = tmp / "cards"
            cards.write_text(" 0 [audiocodec ]: audiocodec\n 2 [ahubhdmi ]: ahubhdmi\n", encoding="utf-8")

            # Built-in cards + capture-only USB mic (must ALL be ignored)
            for n, cid in ((0, "audiocodec"), (2, "ahubhdmi")):
                (sys_sound / f"card{n}").mkdir(parents=True)
                (sys_sound / f"card{n}" / "id").write_text(f"{cid}\n", encoding="utf-8")
                (sys_sound / f"card{n}" / f"pcmC{n}D0p").write_text("", encoding="utf-8")
            (sys_sound / "card1").mkdir(parents=True)
            (proc_asound / "card1").mkdir(parents=True)
            (sys_sound / "card1" / "id").write_text("USBMic\n", encoding="utf-8")
            (proc_asound / "card1" / "usbid").write_text("1234:0001\n", encoding="utf-8")
            (sys_sound / "card1" / "pcmC1D0c").write_text("", encoding="utf-8")

            # card3: real USB-C DAC with playback node pcmC3D0p
            dac = sys_sound / "card3"
            dac.mkdir(parents=True)
            (proc_asound / "card3").mkdir(parents=True)
            (dac / "id").write_text("USBDAC\n", encoding="utf-8")
            (proc_asound / "card3" / "usbid").write_text("0bda:4b11\n", encoding="utf-8")
            (dac / "pcmC3D0p").write_text("", encoding="utf-8")

            amixer_log = tmp / "amixer.log"
            amixer_mode = tmp / "amixer-mode"
            amixer_mode.write_text("hw\n", encoding="utf-8")
            fake_amixer = tmp / "amixer"
            make_exec(
                fake_amixer,
                f"""#!/bin/sh
echo "$*" >>"{amixer_log}"
mode=$(cat "{amixer_mode}")
case "$*" in
  *"-c 3 scontrols"*)
    if [ "$mode" = hw ]; then
      echo "Simple mixer control 'Mic',0"
      echo "Simple mixer control 'PCM',0"
    elif [ "$mode" = mic_only ]; then
      echo "Simple mixer control 'Mic',0"
    fi
    exit 0
    ;;
  *"-c 3 sget PCM"*)
    echo "  Capabilities: pvolume pswitch"
    exit 0
    ;;
  *"-c 3 sget Mic"*)
    echo "  Capabilities: cvolume cswitch"
    exit 0
    ;;
esac
exit 0
""",
            )
            env = dict(
                os.environ,
                BASEOS_AMIXER=str(fake_amixer),
                BASEOS_STATE=str(state),
                BASEOS_RUN=str(run),
                BASEOS_ASOUND_CARDS=str(cards),
                BASEOS_SYS_SOUND=str(sys_sound),
                BASEOS_PROC_ASOUND=str(proc_asound),
            )

            # A. USB DAC with HW PCM mixer: audiocodec muted, amixer -c 3 sset PCM unmute 40%, no usb-softvol
            (run / "usb-softvol").write_text("1\n", encoding="utf-8")
            amixer_log.write_text("", encoding="utf-8")
            r = subprocess.run([*shell, vol, "40"], env=env, capture_output=True, text=True, timeout=15)
            assert r.returncode == 0, (shell, r.stderr)
            calls = amixer_log.read_text(encoding="utf-8")
            assert "-c 0 sset SPK off" in calls and "-c 0 sset LINEOUT off" not in calls and "-c 0 sset lineout volume 0" in calls, (shell, calls)
            assert "-c 3 sset PCM unmute 40%" in calls, (shell, calls)
            assert not (run / "usb-softvol").exists(), "HW mixer USB DAC must remove usb-softvol"
            sink = subprocess.check_output([*shell, pactl, "get-default-sink"], env=env, text=True).strip()
            assert sink == "alsa_output.usb-baseos.card3", (shell, sink)

            # B. USB DAC WITHOUT playback mixer (only capture Mic cvolume): audiocodec muted, usb-softvol created, exit 0
            amixer_mode.write_text("mic_only\n", encoding="utf-8")
            amixer_log.write_text("", encoding="utf-8")
            r = subprocess.run([*shell, vol, "40"], env=env, capture_output=True, text=True, timeout=15)
            assert r.returncode == 0, (shell, r.stderr)
            calls = amixer_log.read_text(encoding="utf-8")
            assert "-c 0 sset SPK off" in calls and "-c 3 sset Mic" not in calls, (shell, calls)
            assert (run / "usb-softvol").is_file(), "mixerless USB DAC must create usb-softvol"

            # C. Priority: HDMI beats USB, Bluetooth beats HDMI & USB
            (run / "audio-route").write_text("ahubhdmi\n", encoding="utf-8")
            assert subprocess.check_output([*shell, pactl, "get-default-sink"], env=env, text=True).strip() == "alsa_output.ahubhdmi"
            subprocess.run([*shell, vol, "restore"], env=env, check=True)
            assert not (run / "usb-softvol").exists(), "HDMI active must clear usb-softvol"

            (run / "bt-audio").write_text("AA:BB:CC:DD:EE:FF\n", encoding="utf-8")
            assert subprocess.check_output([*shell, pactl, "get-default-sink"], env=env, text=True).strip() == "bluez_output.AA_BB_CC_DD_EE_FF.1"
            (run / "bt-audio").unlink()
            (run / "audio-route").write_text("audiocodec\n", encoding="utf-8")

            # D. PortMaster session asound.conf routes to USB card 3 dev 0 without dmix
            app_dir = tmp / "app"
            (app_dir / "bin").mkdir(parents=True)
            shutil.copytree(DEPLOY / "portmaster", app_dir / "portmaster")
            captured_asound = tmp / "captured-asound.conf"
            make_exec(
                app_dir / "bin" / "portmaster-exec",
                f"""#!/bin/sh
cp "$BRICK_PORTMASTER_ASOUND" "{captured_asound}"
exit 0
""",
            )
            make_exec(app_dir / "bin" / "pocket-fb", "#!/bin/sh\nexit 0\n")
            port_sh = tmp / "Demo.sh"
            port_sh.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            pm_env = dict(
                env,
                BRICK_APP=str(app_dir),
                BRICK_PORTMASTER_HOME=str(tmp / "pm"),
                BRICK_PORTMASTER_RUNTIME=str(tmp / "rt"),
                HOME=str(tmp / "home"),
                POCKETUI_DEVICE="rg35xx-sp",
                BASEOS_TARGET="rg35xxsp",
                SWAYSOCK=str(tmp / "sway.sock"),
            )
            r_pm = subprocess.run([*shell, pm_run, str(port_sh)], env=pm_env, capture_output=True, text=True, timeout=15)
            assert r_pm.returncode == 0, (shell, r_pm.stderr)
            pm_conf = captured_asound.read_text(encoding="utf-8")
            assert_no_ipc_plugins(pm_conf)
            assert "card 3" in pm_conf and "device 0" in pm_conf and "nonblock true" in pm_conf, (shell, pm_conf)
            assert not list(run.glob("portmaster-asound-*.conf")), "session asound must be cleaned on exit"

            # E. USB DAC unplugged: volume restore clears usb-softvol and re-enables speaker
            amixer_mode.write_text("mic_only\n", encoding="utf-8")
            subprocess.run([*shell, vol, "40"], env=env, check=True)
            assert (run / "usb-softvol").is_file()
            shutil.rmtree(dac)
            amixer_log.write_text("", encoding="utf-8")
            subprocess.run([*shell, vol, "restore"], env=env, check=True)
            calls = amixer_log.read_text(encoding="utf-8")
            assert "-c 0 sset SPK on" in calls and "-c 0 sset LINEOUT on" in calls, (shell, calls)
            assert not (run / "usb-softvol").exists(), "unplug restore must clear usb-softvol"
            assert subprocess.check_output([*shell, pactl, "get-default-sink"], env=env, text=True).strip() == "alsa_output.audiocodec"


def test_beta7_native_pico8_wrapper_and_dreamcast_nodosumi() -> None:
    """Beta 7 Feature 2 + Dreamcast nodosumi: es_systems.cfg entries, start.sh BRICK_PICO8_RUN,
    pack-zip.sh packaging of bin/pico8-run & session-asound.sh, and pico8-run.sh E2E across
    non-exec FAT32 binaries, Splore vs cart args, sdl_controllers.txt, audio routes, and SIGTERM."""
    es_cfg = (DEPLOY / "es_systems.cfg").read_text(encoding="utf-8")
    assert '<emulator name="pico-8"/>' in es_cfg, es_cfg
    assert '<core>pico8</core>' not in es_cfg, "standalone pico-8 must not use <core> (breaks existing BaseOS OTA missing_listed_core check)"
    assert '<emulator name="pocket-core"><cores><core default="true">fake08</core></cores></emulator>' in es_cfg, es_cfg
    assert '<core default="true">flycast</core><core>nodosumi</core>' in es_cfg, es_cfg
    assert 'export BRICK_PICO8_RUN="$P/bin/pico8-run"' in (DEPLOY / "start.sh").read_text(encoding="utf-8")

    pico8_run = str(DEPLOY / "pico8-run.sh")
    for idx, shell in enumerate(_shells()):
        with tempfile.TemporaryDirectory(prefix=f"baseos-b7-pico8-{idx}-") as td:
            tmp = Path(td)
            app_dir = tmp / "app"
            run = tmp / "run"
            p8tmp = tmp / "p8tmp"
            home = tmp / "home"
            roms = tmp / "roms" / "pico-8"
            (app_dir / "bin").mkdir(parents=True)
            (app_dir / "portmaster" / "lib").mkdir(parents=True)
            run.mkdir()
            p8tmp.mkdir()
            roms.mkdir(parents=True)
            shutil.copytree(DEPLOY / "portmaster", app_dir / "portmaster", dirs_exist_ok=True)

            # Non-executable pico8_64 (0644, simulating FAT32 noexec) + pico8.dat + cart with spaces & apostrophe
            pico_bin = roms / "pico8_64"
            pico_dat = roms / "pico8.dat"
            pico_bin.write_text("#!/bin/sh\nprintf 'BIN_ARGS:%s\\n' \"$*\" >>\"$TEST_EXEC_LOG\"\n", encoding="utf-8")
            pico_bin.chmod(0o644)
            pico_sha = hashlib.sha256(pico_bin.read_bytes()).hexdigest()
            pico_dat.write_text("pico8data", encoding="utf-8")
            cart = roms / "Celeste's Quest (v1).p8.png"
            cart.write_bytes(b"\x89PNG\r\n\x1a\nfake")

            # Existing controller line in sdl_controllers.txt must be preserved
            ctrl_dir = home / ".lexaloffle" / "pico-8"
            ctrl_dir.mkdir(parents=True)
            (ctrl_dir / "sdl_controllers.txt").write_text("03000000c82d00000161000010010000,8BitDo Pro 2,a:b0,\n", encoding="utf-8")

            ipc_log = tmp / "ipc.log"
            exec_log = tmp / "exec.log"
            captured_asound = tmp / "asound-cap.conf"

            make_exec(
                app_dir / "bin" / "pocket-fb",
                f"""#!/bin/sh
echo "IPC $*" >>"{ipc_log}"
exit 0
""",
            )
            make_exec(
                app_dir / "bin" / "portmaster-exec",
                f"""#!/bin/sh
echo "LD=$LD_LIBRARY_PATH" >>"{exec_log}"
echo "VID=$SDL_VIDEODRIVER AUD=$SDL_AUDIODRIVER" >>"{exec_log}"
echo "FLAGS=$BRICK_PORTMASTER_REPLACE_ASOUND:$BRICK_PORTMASTER_BIND_STORAGE" >>"{exec_log}"
echo "EXEC_BIN=$PICO8_EXEC_BIN EXEC_X=$([ -x "$PICO8_EXEC_BIN" ] && echo yes || echo no)" >>"{exec_log}"
echo "EXEC_DAT=$([ -f "${{PICO8_EXEC_BIN%/*}}/pico8.dat" ] && echo yes || echo no)" >>"{exec_log}"
if [ -n "${{BRICK_PORTMASTER_ASOUND:-}}" ] && [ -f "$BRICK_PORTMASTER_ASOUND" ]; then
  cp "$BRICK_PORTMASTER_ASOUND" "{captured_asound}"
else
  rm -f "{captured_asound}"
fi
if [ "${{MOCK_SLEEP:-0}}" = 1 ]; then
  sleep 3
fi
exec /bin/sh "$1"
""",
            )

            p8_amixer = tmp / "amixer"
            make_exec(p8_amixer, "#!/bin/sh\nexit 0\n")
            p8_cards = tmp / "cards"
            p8_cards.write_text(" 0 [audiocodec ]: audiocodec\n 2 [ahubhdmi ]: ahubhdmi\n", encoding="utf-8")
            p8_state = tmp / "state"
            p8_state.mkdir()

            base_env = dict(
                os.environ,
                BRICK_APP=str(app_dir),
                BASEOS_RUN=str(run),
                BASEOS_PICO8_TMP=str(p8tmp),
                BASEOS_AMIXER=str(p8_amixer),
                BASEOS_ASOUND_CARDS=str(p8_cards),
                BASEOS_STATE=str(p8_state),
                HOME=str(home),
                SWAYSOCK=str(tmp / "sway.sock"),
                POCKETUI_DEVICE="rg35xx-sp",
                BASEOS_TARGET="rg35xxsp",
                TEST_EXEC_LOG=str(exec_log),
                BASEOS_SYS_SOUND=str(tmp / "empty_sys"),
                BASEOS_PROC_ASOUND=str(tmp / "empty_proc"),
            )

            # 1. Splore launch (non-exec FAT32 binary -> tmpfs copy +x + SHA-256 verification, IPC begin/end, SDL2 + controller DB)
            r1 = subprocess.run([*shell, pico8_run, "--sha256", pico_sha, str(pico_bin), "splore"], env=base_env, capture_output=True, text=True, timeout=15)
            assert r1.returncode == 0, (shell, r1.stdout, r1.stderr)
            ipc_lines = ipc_log.read_text(encoding="utf-8").splitlines()
            assert len(ipc_lines) == 2 and "pocket_port begin " in ipc_lines[0] and "pocket_port end " in ipc_lines[1], (shell, ipc_lines)
            elog = exec_log.read_text(encoding="utf-8")
            assert f"LD={app_dir}/portmaster/lib:" in elog, elog
            assert "VID=mali AUD=alsa" in elog, elog
            assert "FLAGS=1:1" in elog, elog
            assert "EXEC_X=yes" in elog and "EXEC_DAT=yes" in elog, elog
            assert f"BIN_ARGS:-home {home}/.lexaloffle/pico-8 -root_path {roms} -splore" in elog, elog
            assert not list(p8tmp.iterdir()), f"tmpfs artifacts must be cleaned on exit: {list(p8tmp.iterdir())}"
            assert not captured_asound.exists(), "speaker fallback uses bundled portmaster/asound.conf"
            ctrls = (ctrl_dir / "sdl_controllers.txt").read_text(encoding="utf-8")
            assert "8BitDo Pro 2" in ctrls and "ANBERNIC-keys" in ctrls and "guide:" not in ctrls, ctrls

            # 2. Cart launch with apostrophe/spaces + USB-C audio session asound.conf
            sys_s = tmp / "usb_sys"
            proc_s = tmp / "usb_proc"
            (sys_s / "card3").mkdir(parents=True)
            (proc_s / "card3").mkdir(parents=True)
            (sys_s / "card3" / "id").write_text("USBDAC\n", encoding="utf-8")
            (proc_s / "card3" / "usbid").write_text("0bda:4b11\n", encoding="utf-8")
            (sys_s / "card3" / "pcmC3D0p").write_text("", encoding="utf-8")
            exec_log.write_text("", encoding="utf-8")
            ipc_log.write_text("", encoding="utf-8")
            usb_env = dict(base_env, BASEOS_SYS_SOUND=str(sys_s), BASEOS_PROC_ASOUND=str(proc_s))
            r2 = subprocess.run([*shell, pico8_run, "--sha256", pico_sha, str(pico_bin), "run", str(cart)], env=usb_env, capture_output=True, text=True, timeout=15)
            assert r2.returncode == 0, (shell, r2.stderr)
            elog2 = exec_log.read_text(encoding="utf-8")
            assert f"-run {cart}" in elog2, elog2
            usb_conf = captured_asound.read_text(encoding="utf-8")
            assert_no_ipc_plugins(usb_conf)
            assert "card 3" in usb_conf and "device 0" in usb_conf, usb_conf

            # 3. Bluetooth & HDMI session asound.conf priority
            (run / "audio-route").write_text("ahubhdmi\n", encoding="utf-8")
            subprocess.run([*shell, pico8_run, "--sha256", pico_sha, str(pico_bin), "splore"], env=usb_env, check=True, timeout=15)
            hdmi_conf = captured_asound.read_text(encoding="utf-8")
            assert_no_ipc_plugins(hdmi_conf)
            assert "card ahubhdmi" in hdmi_conf, hdmi_conf

            (run / "bt-audio").write_text("AA:BB:CC:DD:EE:FF\n", encoding="utf-8")
            subprocess.run([*shell, pico8_run, "--sha256", pico_sha, str(pico_bin), "splore"], env=usb_env, check=True, timeout=15)
            bt_conf = captured_asound.read_text(encoding="utf-8")
            assert_no_ipc_plugins(bt_conf)
            assert 'device "AA:BB:CC:DD:EE:FF"' in bt_conf, bt_conf
            (run / "bt-audio").unlink()
            (run / "audio-route").unlink()

            # 4. SIGTERM cleanly runs trap (pocket_port end + cleanup)
            #    once the program in front (3 s here) has ended: well inside the 10 s this waits.
            ipc_log.write_text("", encoding="utf-8")
            with spawn_group([*shell, pico8_run, "--sha256", pico_sha, str(pico_bin), "splore"], env=dict(base_env, MOCK_SLEEP="1")) as p:
                for _ in range(50):
                    if ipc_log.exists() and "pocket_port begin " in ipc_log.read_text(encoding="utf-8"):
                        break
                    time.sleep(0.05)
                p.terminate()
                p.wait(timeout=10)
            ipc_term = ipc_log.read_text(encoding="utf-8").splitlines()
            assert any("pocket_port begin " in l for l in ipc_term) and any("pocket_port end " in l for l in ipc_term), (shell, ipc_term)
            assert not list(p8tmp.iterdir()), "SIGTERM must clean up tmpfs binary copy"

            # 5. Missing pico8.dat exits non-zero cleanly WITHOUT sending pocket_port begin
            pico_dat.unlink()
            ipc_log.write_text("", encoding="utf-8")
            r_miss = subprocess.run([*shell, pico8_run, "--sha256", pico_sha, str(pico_bin), "splore"], env=base_env, capture_output=True, text=True, timeout=15)
            assert r_miss.returncode != 0 and "pico8.dat" in r_miss.stderr, (shell, r_miss)
            assert not ipc_log.exists() or ipc_log.read_text(encoding="utf-8").strip() == "", "missing pico8.dat must not leak pocket_port begin"

    # 6. pack-zip.sh packages bin/pico8-run (executable) and portmaster/session-asound.sh
    with tempfile.TemporaryDirectory(prefix="baseos-b7-zip-") as td:
        tmp = Path(td)
        app_src = tmp / "app"
        bios_src = tmp / "bios"
        (app_src / "bin").mkdir(parents=True)
        (app_src / "bin" / "pocket-ui").write_text("elf", encoding="utf-8")
        (bios_src / "PPSSPP").mkdir(parents=True)
        (bios_src / "PPSSPP" / "ppge_atlas.zim").write_bytes(b"z")
        (bios_src / "scummvm").mkdir(parents=True)
        (bios_src / "scummvm" / "scummmodern.zip").write_bytes(b"z")
        out_zip = tmp / "out.zip"
        subprocess.run(
            ["/bin/sh", str(DEPLOY / "pack-zip.sh"), "--app", str(app_src), "--bios", str(bios_src), "--out", str(out_zip), "--version", "0.12.1-beta.7"],
            check=True,
            timeout=20,
        )
        with zipfile.ZipFile(out_zip) as zf:
            names = set(zf.namelist())
            assert "pocket-ui/app/bin/pico8-run" in names, names
            assert "pocket-ui/app/portmaster/session-asound.sh" in names, names
            mode = (zf.getinfo("pocket-ui/app/bin/pico8-run").external_attr >> 16) & 0o777
            assert mode & 0o111, f"pico8-run must be executable in ZIP, got {oct(mode)}"


def test_hardening_volume_flock_usb_fallback_alsa_priority_pico8_staging_and_panel_guards() -> None:
    """End-to-end hardening checks across dash and BusyBox ash:
    1. USB HW mixer write failure falls back to usb-softvol + softvol usb-mixer (never deletes softvol before sset succeeds).
    2. Parallel `volume restore` vs `volume 5` / `volume mute` serialized via flock (restore never overwrites user level).
    3. Real libasound verification: session ALSA_CONFIG_PATH wins over ~/.asoundrc without modifying it, and scales/mutes
       mixerless USB/HDMI PCM output to exact digital attenuation and digital zeros.
    4. pico8-run.sh uses exclusive mktemp -d (0700), rejects symlinks/traversal/archives, and reaps orphaned sessions.
    5. baseos-hdmi refuses panel refresh reset on failed LCD return or when allow_unsafe=1."""
    import ctypes
    import re
    import struct

    vol = str(DEPLOY / "hwroot" / "usr" / "bin" / "volume")
    pactl = str(DEPLOY / "hwroot" / "usr" / "bin" / "pactl")
    hdmi_bin = str(DEPLOY / "hwroot" / "usr" / "bin" / "baseos-hdmi")
    pico8_run = str(DEPLOY / "pico8-run.sh")
    session_sh = str(DEPLOY / "portmaster" / "session-asound.sh")
    baseos_asoundrc = (DEPLOY / "asoundrc").read_text(encoding="utf-8")

    # Compile a tiny in-process ALSA external CTL plugin (`libasound_module_ctl_mem.so`) once so
    # libasound's real `softvol` plugin reads live mixer updates written by `volume` -> `amixer`
    # on an open `snd_pcm_t` stream without requiring hardware `/dev/snd/controlC0`.
    ctl_plugin_dir = Path(tempfile.mkdtemp(prefix="baseos-alsa-ctl-"))
    ctl_c = ctl_plugin_dir / "ctl_mem.c"
    ctl_so = ctl_plugin_dir / "libasound_module_ctl_mem.so"
    ctl_c.write_text(
        r"""
#include <alsa/asoundlib.h>
#include <alsa/control_external.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    snd_ctl_ext_t ext;
    char state_file[512];
    char name[128];
    int max_val;
} mem_ctl_t;

static int read_val(mem_ctl_t *m) {
    FILE *f = fopen(m->state_file, "r");
    if (!f) return m->max_val;
    int v = m->max_val;
    if (fscanf(f, "%d", &v) != 1) v = m->max_val;
    fclose(f);
    if (v < 0) v = 0;
    if (v > m->max_val) v = m->max_val;
    return v;
}

static void write_val(mem_ctl_t *m, int v) {
    FILE *f = fopen(m->state_file, "w");
    if (f) { fprintf(f, "%d\n", v); fclose(f); }
}

static void mem_close(snd_ctl_ext_t *ext) { free(ext->private_data); }
static int mem_elem_count(snd_ctl_ext_t *ext) { (void)ext; return 1; }
static int mem_elem_list(snd_ctl_ext_t *ext, unsigned int offset, snd_ctl_elem_id_t *id) {
    mem_ctl_t *m = ext->private_data;
    if (offset > 0) return -ENOENT;
    snd_ctl_elem_id_set_interface(id, SND_CTL_ELEM_IFACE_MIXER);
    snd_ctl_elem_id_set_name(id, m->name);
    snd_ctl_elem_id_set_index(id, 0);
    return 0;
}
static snd_ctl_ext_key_t mem_find_elem(snd_ctl_ext_t *ext, const snd_ctl_elem_id_t *id) {
    mem_ctl_t *m = ext->private_data;
    if (strcmp(snd_ctl_elem_id_get_name(id), m->name) == 0) return 1;
    return SND_CTL_EXT_KEY_NOT_FOUND;
}
static int mem_get_attribute(snd_ctl_ext_t *ext, snd_ctl_ext_key_t key, int *type, unsigned int *acc, unsigned int *count) {
    (void)ext; (void)key;
    *type = SND_CTL_ELEM_TYPE_INTEGER;
    *acc = SND_CTL_EXT_ACCESS_READWRITE | SND_CTL_EXT_ACCESS_TLV_READ | (1U << 29);
    *count = 2;
    return 0;
}
static int mem_get_integer_info(snd_ctl_ext_t *ext, snd_ctl_ext_key_t key, long *imin, long *imax, long *istep) {
    mem_ctl_t *m = ext->private_data;
    (void)key;
    *imin = 0; *imax = m->max_val; *istep = 0;
    return 0;
}
static int mem_read_integer(snd_ctl_ext_t *ext, snd_ctl_ext_key_t key, long *value) {
    mem_ctl_t *m = ext->private_data;
    (void)key;
    int v = read_val(m);
    value[0] = v; value[1] = v;
    return 0;
}
static int mem_write_integer(snd_ctl_ext_t *ext, snd_ctl_ext_key_t key, long *value) {
    mem_ctl_t *m = ext->private_data;
    (void)key;
    write_val(m, (int)value[0]);
    return 1;
}

static const snd_ctl_ext_callback_t mem_cb = {
    .close = mem_close,
    .elem_count = mem_elem_count,
    .elem_list = mem_elem_list,
    .find_elem = mem_find_elem,
    .get_attribute = mem_get_attribute,
    .get_integer_info = mem_get_integer_info,
    .read_integer = mem_read_integer,
    .write_integer = mem_write_integer,
};

SND_CTL_PLUGIN_DEFINE_FUNC(mem) {
    (void)root; (void)mode;
    mem_ctl_t *m = calloc(1, sizeof(*m));
    if (!m) return -ENOMEM;
    m->max_val = 255;
    strcpy(m->name, "Pocket SoftVol Playback Volume");
    snd_config_iterator_t i, next;
    snd_config_for_each(i, next, conf) {
        snd_config_t *n = snd_config_iterator_entry(i);
        const char *id;
        if (snd_config_get_id(n, &id) < 0) continue;
        if (strcmp(id, "state_file") == 0) {
            const char *s;
            if (snd_config_get_string(n, &s) >= 0) snprintf(m->state_file, sizeof(m->state_file), "%s", s);
        } else if (strcmp(id, "control_name") == 0) {
            const char *s;
            if (snd_config_get_string(n, &s) >= 0) snprintf(m->name, sizeof(m->name), "%s", s);
        }
    }
    m->ext.version = SND_CTL_EXT_VERSION;
    m->ext.card_idx = 0;
    strcpy(m->ext.id, "mem");
    strcpy(m->ext.driver, "mem");
    strcpy(m->ext.name, "mem");
    strcpy(m->ext.longname, "mem");
    strcpy(m->ext.mixername, "mem");
    m->ext.callback = &mem_cb;
    m->ext.private_data = m;
    int err = snd_ctl_ext_create(&m->ext, name, 0);
    if (err < 0) { free(m); return err; }
    *handlep = m->ext.handle;
    return 0;
}
SND_CTL_PLUGIN_SYMBOL(mem);
""",
        encoding="utf-8",
    )
    subprocess.run(["gcc", "-shared", "-fPIC", "-DPIC", "-O2", str(ctl_c), "-o", str(ctl_so), "-lasound"], check=True)
    try:
      for idx, shell in enumerate(_shells()):
        with tempfile.TemporaryDirectory(prefix=f"baseos-harden-{idx}-") as td:
            tmp = Path(td)
            state = tmp / "state"
            run = tmp / "run"
            sys_sound = tmp / "sys_sound"
            proc_asound = tmp / "proc_asound"
            state.mkdir()
            run.mkdir()
            dac = sys_sound / "card3"
            dac.mkdir(parents=True)
            (proc_asound / "card3").mkdir(parents=True)
            (dac / "id").write_text("USBDAC\n", encoding="utf-8")
            (proc_asound / "card3" / "usbid").write_text("0bda:4b11\n", encoding="utf-8")
            (dac / "pcmC3D0p").write_text("", encoding="utf-8")
            cards = tmp / "cards"
            cards.write_text(" 0 [audiocodec ]: audiocodec\n 2 [ahubhdmi ]: ahubhdmi\n 3 [USBDAC ]: USB-Audio\n", encoding="utf-8")
            amixer_log = tmp / "amixer.log"
            amixer_fail = tmp / "amixer.fail"
            amixer_delay = tmp / "amixer.delay"
            softvol_ctl = tmp / "softvol.ctl"
            softvol_ctl.write_text("255\n", encoding="utf-8")
            fake_amixer = tmp / "amixer"
            make_exec(
                fake_amixer,
                f"""#!/bin/sh
if [ -f "{amixer_delay}" ]; then
  case "$*" in *"-c 3 sset PCM unmute 60%"*|*"-c 0 sset SPK on"*) sleep 0.3 ;; esac
fi
echo "$*" >>"{amixer_log}"
case "$*" in
  *"cget name=Pocket SoftVol Playback Volume"*)
    exit 0
    ;;
  *"cset name=Pocket SoftVol Playback Volume "*)
    val=${{*% }}
    for _a in "$@"; do last=$_a; done
    printf '%s\\n' "${{last%%,*}}" >"{softvol_ctl}"
    exit 0
    ;;
  *"sset Pocket SoftVol "*)
    for _a in "$@"; do last=$_a; done
    printf '%s\\n' "$last" >"{softvol_ctl}"
    exit 0
    ;;
  *"-c 3 scontrols"*)
    echo "Simple mixer control 'PCM',0"
    exit 0
    ;;
  *"-c 3 sget PCM"*)
    echo "  Capabilities: pvolume pswitch"
    exit 0
    ;;
  *"-c 3 sset PCM"*)
    [ -f "{amixer_fail}" ] && exit 1
    exit 0
    ;;
esac
exit 0
""",
            )
            env = dict(
                os.environ,
                BASEOS_AMIXER=str(fake_amixer),
                BASEOS_STATE=str(state),
                BASEOS_RUN=str(run),
                BASEOS_ASOUND_CARDS=str(cards),
                BASEOS_SYS_SOUND=str(sys_sound),
                BASEOS_PROC_ASOUND=str(proc_asound),
            )

            # 1. USB HW mixer write failure must fall back cleanly to usb-softvol + softvol usb-mixer.
            amixer_fail.write_text("1\n", encoding="utf-8")
            r = subprocess.run([*shell, vol, "5"], env=env, capture_output=True, text=True, timeout=15)
            assert r.returncode == 0, (shell, r.stderr)
            assert (run / "usb-softvol").is_file(), "failed HW mixer sset must fall back to usb-softvol"
            mixer_line = (run / "usb-mixer").read_text(encoding="utf-8").strip()
            assert mixer_line == "softvol 3|0|USBDAC|0bda:4b11|", (shell, mixer_line)

            # Once HW mixer succeeds, usb-mixer transitions to `hw <conn_key>` and usb-softvol is removed.
            amixer_fail.unlink()
            r = subprocess.run([*shell, vol, "40"], env=env, capture_output=True, text=True, timeout=15)
            assert r.returncode == 0, (shell, r.stderr)
            assert not (run / "usb-softvol").exists()
            assert (run / "usb-mixer").read_text(encoding="utf-8").strip() == "hw 3|0|USBDAC|0bda:4b11|"

            # 2a. Cross-process flock serialization: delayed `volume restore` overlapping with `volume 5`
            #     must NEVER overwrite the newer user level `5` with stale `60`.
            (state / "baseos-volume").write_text("60\n", encoding="utf-8")
            amixer_delay.write_text("1\n", encoding="utf-8")
            amixer_log.write_text("", encoding="utf-8")
            with spawn_group([*shell, vol, "restore"], env=env) as p_restore:
                time.sleep(0.05)
                with spawn_group([*shell, vol, "5"], env=env) as p_user:
                    assert p_restore.wait(timeout=15) == 0
                    assert p_user.wait(timeout=15) == 0
            assert (state / "baseos-volume").read_text(encoding="utf-8").strip() == "5", (
                shell,
                "restore must never clobber concurrent user volume 5",
            )
            usb_writes = [l for l in amixer_log.read_text(encoding="utf-8").splitlines() if "-c 3 sset PCM" in l]
            assert usb_writes and usb_writes[-1].endswith("5%"), (shell, usb_writes)
            assert not list(state.glob("*.tmp.*")) and not list(run.glob("*.tmp.*")), "no leftover temp files"

            # 2b. Atomic `mkdir` lock fallback when `flock` is unavailable (`BASEOS_FLOCK` missing):
            #     overlapping `volume restore` vs `volume 5` MUST STILL serialize cleanly!
            no_flock_env = dict(env, BASEOS_FLOCK=str(tmp / "no-such-flock"))
            (state / "baseos-volume").write_text("60\n", encoding="utf-8")
            amixer_log.write_text("", encoding="utf-8")
            with spawn_group([*shell, vol, "restore"], env=no_flock_env) as p_rf:
                time.sleep(0.05)
                with spawn_group([*shell, vol, "5"], env=no_flock_env) as p_uf:
                    assert p_rf.wait(timeout=15) == 0
                    assert p_uf.wait(timeout=15) == 0
            assert (state / "baseos-volume").read_text(encoding="utf-8").strip() == "5", (
                shell,
                "mkdir lock fallback must serialize restore vs user volume 5",
            )
            usb_writes_nf = [l for l in amixer_log.read_text(encoding="utf-8").splitlines() if "-c 3 sset PCM" in l]
            assert usb_writes_nf and usb_writes_nf[-1].endswith("5%"), (shell, usb_writes_nf)
            assert not (state / "baseos-volume.lock.d").exists(), "mkdir lock directory must be cleaned on exit"

            # 2b-ii. Owner-safe mkdir lock on SIGTERM:
            #        (1) TERM + EXIT MUST release/delete the lock directory ONLY ONCE (never twice!),
            #            verified via `sh -x` trace in BOTH dash and BusyBox ash (works even with
            #            BusyBox CONFIG_FEATURE_SH_STANDALONE built-in `rm`/`mv` applets!),
            #        (2) Releasing when another owner holds the lock (mismatched `owner` token)
            #            MUST leave the other owner's lock intact,
            #        (3) Parallel waiters racing on a stale dead-PID lock reclaim atomically via mv
            #            without deleting each other's newly acquired lock.
            lock_hold_marker = tmp / "lock-held.flag"
            slow_amixer = tmp / "amixer-term"
            make_exec(
                slow_amixer,
                f"""#!/bin/sh
printf 'held\\n' >"{lock_hold_marker}"
sleep 5
exit 0
""",
            )
            term_env = dict(no_flock_env, BASEOS_AMIXER=str(slow_amixer))
            lock_hold_marker.unlink(missing_ok=True)
            with spawn_group(
                [*shell, "-x", vol, "restore"],
                env=term_env,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
            ) as p_term:
                for _ in range(100):
                    if lock_hold_marker.exists() and (state / "baseos-volume.lock.d" / "owner").is_file():
                        break
                    time.sleep(0.02)
                assert (state / "baseos-volume.lock.d" / "owner").is_file(), (shell, "lock owner token must exist")
                p_term.terminate()
                _, term_err = p_term.communicate(timeout=10)
            assert p_term.returncode != 0, (shell, p_term.returncode)
            assert not (state / "baseos-volume.lock.d").exists(), (shell, "lock dir must be gone after TERM")
            lock_rm_traces = [
                l for l in term_err.splitlines()
                if "rm -rf " in l and "baseos-volume.lock.d" in l
            ]
            lock_mv_traces = [
                l for l in term_err.splitlines()
                if "mv " in l and "baseos-volume.lock.d.rel." in l
            ]
            assert len(lock_rm_traces) == 1 and len(lock_mv_traces) == 1, (
                shell,
                "TERM + EXIT must release and remove mkdir lock EXACTLY ONCE",
                lock_mv_traces,
                lock_rm_traces,
            )

            # Owner-token mismatch guard: if another owner replaced `owner` inside the lock dir while
            # a slow process was running, the old process's exit/TERM release MUST NOT remove it!
            lock_hold_marker.unlink(missing_ok=True)
            with spawn_group([*shell, vol, "restore"], env=term_env) as p_steal:
                for _ in range(100):
                    if lock_hold_marker.exists() and (state / "baseos-volume.lock.d" / "owner").is_file():
                        break
                    time.sleep(0.02)
                (state / "baseos-volume.lock.d" / "owner").write_text("999998-1-otherowner\n", encoding="utf-8")
                p_steal.terminate()
                p_steal.wait(timeout=10)
            assert (state / "baseos-volume.lock.d").is_dir() and (
                state / "baseos-volume.lock.d" / "owner"
            ).read_text(encoding="utf-8").strip() == "999998-1-otherowner", (
                shell,
                "release_lock must NEVER delete a lock dir carrying another owner's token",
            )
            shutil.rmtree(state / "baseos-volume.lock.d")

            # Verify stale-PID atomic mv reclaim under parallel contention (3 waiters racing on dead PID 999999).
            stale_dir = state / "baseos-volume.lock.d"
            stale_dir.mkdir()
            (stale_dir / "pid").write_text("999999\n", encoding="utf-8")
            (stale_dir / "owner").write_text("999999-1-deadstale\n", encoding="utf-8")
            with (
                spawn_group([*shell, vol, "restore"], env=no_flock_env) as p_s1,
                spawn_group([*shell, vol, "15"], env=no_flock_env) as p_s2,
                spawn_group([*shell, vol, "25"], env=no_flock_env) as p_s3,
            ):
                assert p_s1.wait(timeout=15) == 0 and p_s2.wait(timeout=15) == 0 and p_s3.wait(timeout=15) == 0
            assert not list(state.glob("baseos-volume.lock.d*")), (shell, list(state.glob("baseos-volume.lock.d*")))

            # 2b-iii. Parallel `volume mute` vs `session-asound.sh` init (BOTH flock AND mkdir fallback):
            #         session init acquires the exact same lock and reads muted FIRST inside the lock,
            #         so it can NEVER overwrite an active `volume mute` with a positive volume!
            (run / "audio-route").write_text("ahubhdmi\n", encoding="utf-8")
            sess_race_conf = run / "race.conf"
            sess_race_master = run / "race.alsa.conf"
            race_amixer = tmp / "amixer-race"
            race_delay_spk = tmp / "race.delay.spk"
            race_delay_cget = tmp / "race.delay.cget"
            make_exec(
                race_amixer,
                f"""#!/bin/sh
if [ -f "{race_delay_spk}" ]; then
  case "$*" in *"-c 0 sset SPK off"*) sleep 0.25 ;; esac
fi
if [ -f "{race_delay_cget}" ]; then
  case "$*" in *"cget name=Pocket SoftVol Playback Volume"*) sleep 0.30 ;; esac
fi
case "$*" in
  *"cget name=Pocket SoftVol Playback Volume"*)
    exit 0
    ;;
  *"cset name=Pocket SoftVol Playback Volume "*)
    for _a in "$@"; do last=$_a; done
    printf '%s\\n' "${{last%%,*}}" >"{softvol_ctl}"
    exit 0
    ;;
  *"sset Pocket SoftVol "*)
    for _a in "$@"; do last=$_a; done
    printf '%s\\n' "$last" >"{softvol_ctl}"
    exit 0
    ;;
esac
exit 0
""",
            )
            for mode_label, mode_env in (
                ("flock", dict(env, BASEOS_AMIXER=str(race_amixer))),
                ("mkdir", dict(no_flock_env, BASEOS_AMIXER=str(race_amixer))),
            ):
                # Order 1: `volume mute` starts first (holds lock during delayed SPK off), session init follows.
                race_delay_spk.write_text("1\n", encoding="utf-8")
                race_delay_cget.unlink(missing_ok=True)
                (state / "baseos-muted").unlink(missing_ok=True)
                (state / "baseos-volume").write_text("50\n", encoding="utf-8")
                softvol_ctl.write_text("200\n", encoding="utf-8")
                with spawn_group([*shell, vol, "mute"], env=mode_env) as pm1:
                    time.sleep(0.05)
                    with spawn_group(
                        [*shell, "-c", f'. "{session_sh}" && baseos_prepare_session_asound "{sess_race_conf}" "{run}" "{sess_race_master}"'],
                        env=mode_env,
                    ) as ps1:
                        assert pm1.wait(timeout=15) == 0 and ps1.wait(timeout=15) == 0, (shell, mode_label)
                assert softvol_ctl.read_text(encoding="utf-8").strip() == "0", (
                    shell,
                    mode_label,
                    "session init must read muted=1 inside lock and NEVER overwrite mute with 50%",
                    softvol_ctl.read_text(encoding="utf-8"),
                )

                # Order 2: session init starts first (delayed 0.30s in cget before cset), `volume mute` runs
                # immediately at +0.05s with NO delay: without shared locking, `volume mute` finishes at ~0.06s
                # setting softvol=0, then session init wakes at +0.30s and overwrites mute (0) with stale 50%!
                race_delay_spk.unlink(missing_ok=True)
                race_delay_cget.write_text("1\n", encoding="utf-8")
                (state / "baseos-muted").unlink(missing_ok=True)
                (state / "baseos-volume").write_text("50\n", encoding="utf-8")
                softvol_ctl.write_text("200\n", encoding="utf-8")
                fast_vol_amixer = tmp / "amixer-race-fast"
                make_exec(
                    fast_vol_amixer,
                    f"""#!/bin/sh
case "$*" in
  *"cget name=Pocket SoftVol Playback Volume"*) exit 0 ;;
  *"cset name=Pocket SoftVol Playback Volume "*)
    for _a in "$@"; do last=$_a; done
    printf '%s\\n' "${{last%%,*}}" >"{softvol_ctl}"
    exit 0
    ;;
  *"sset Pocket SoftVol "*)
    for _a in "$@"; do last=$_a; done
    printf '%s\\n' "$last" >"{softvol_ctl}"
    exit 0
    ;;
esac
exit 0
""",
                )
                with spawn_group(
                    [*shell, "-c", f'. "{session_sh}" && baseos_prepare_session_asound "{sess_race_conf}" "{run}" "{sess_race_master}"'],
                    env=mode_env,
                ) as ps2:
                    time.sleep(0.05)
                    with spawn_group([*shell, vol, "mute"], env=dict(mode_env, BASEOS_AMIXER=str(fast_vol_amixer))) as pm2:
                        assert ps2.wait(timeout=15) == 0 and pm2.wait(timeout=15) == 0, (shell, mode_label)
                assert softvol_ctl.read_text(encoding="utf-8").strip() == "0", (
                    shell,
                    mode_label,
                    "volume mute overlapping session init must leave softvol at 0 (never clobbered by stale 50%)",
                    softvol_ctl.read_text(encoding="utf-8"),
                )
            race_delay_spk.unlink(missing_ok=True)
            race_delay_cget.unlink(missing_ok=True)

            # 2b-iv. Always-failing `amixer` MUST return non-zero error (and fail-closed silent fallback in session-asound)
            #        instead of silently returning 0; selective softvol/BT mute failure must also return non-zero!
            always_fail_amixer = tmp / "amixer-always-fail"
            make_exec(always_fail_amixer, "#!/bin/sh\nexit 1\n")
            fail_all_env = dict(env, BASEOS_AMIXER=str(always_fail_amixer), BASEOS_APLAY=str(tmp / "no-aplay"))
            r_sess_fail = subprocess.run(
                [*shell, "-c", f'. "{session_sh}" && baseos_prepare_session_asound "{sess_race_conf}" "{run}" "{sess_race_master}"'],
                env=fail_all_env,
                capture_output=True,
                text=True,
                timeout=15,
            )
            assert r_sess_fail.returncode != 0, (shell, "session-asound must NOT silently return 0 when amixer fails")
            assert "type null" in sess_race_conf.read_text(encoding="utf-8"), (
                shell,
                "failed session-asound init must fall back fail-closed to silent null playback",
                sess_race_conf.read_text(encoding="utf-8"),
            )
            r_vol_fail = subprocess.run([*shell, vol, "mute"], env=fail_all_env, capture_output=True, text=True, timeout=15)
            assert r_vol_fail.returncode != 0, (shell, "volume mute must NOT silently return 0 when amixer fails")

            # Selective Pocket SoftVol mute failure (codec succeeds, cget succeeds, cset/sset for Pocket SoftVol fails):
            softvol_fail_amixer = tmp / "amixer-sv-fail"
            make_exec(
                softvol_fail_amixer,
                """#!/bin/sh
case "$*" in
  *"cget name=Pocket SoftVol Playback Volume"*) exit 0 ;;
  *"Pocket SoftVol"*) exit 1 ;;
esac
exit 0
""",
            )
            r_sv_mute_fail = subprocess.run(
                [*shell, vol, "mute"],
                env=dict(env, BASEOS_AMIXER=str(softvol_fail_amixer)),
                capture_output=True,
                text=True,
                timeout=15,
            )
            assert r_sv_mute_fail.returncode != 0, (
                shell,
                "volume mute must NOT swallow failing Pocket SoftVol amixer write",
            )
            (run / "audio-route").write_text("audiocodec\n", encoding="utf-8")
            (state / "baseos-muted").unlink(missing_ok=True)
            (run / "softvol-session").unlink(missing_ok=True)

            # 2c. Publishing order: `volume N` MUST write `baseos-volume` BEFORE removing `baseos-muted`
            #     so no reader can ever observe unmuted state alongside a stale higher volume.
            #     Block replacement of `baseos-volume` with a non-empty directory -> `volume 5` fails and
            #     `baseos-muted` MUST STILL EXIST!
            amixer_delay.unlink()
            (state / "baseos-muted").write_text("1\n", encoding="utf-8")
            (state / "baseos-volume").unlink()
            (state / "baseos-volume").mkdir()
            (state / "baseos-volume" / "keep").write_text("1", encoding="utf-8")
            r_ord = subprocess.run([*shell, vol, "5"], env=env, capture_output=True, text=True, timeout=15)
            assert r_ord.returncode != 0, (shell, "unwritable baseos-volume must fail")
            assert (state / "baseos-muted").is_file(), (shell, "baseos-muted must NOT be removed before baseos-volume is published")
            shutil.rmtree(state / "baseos-volume")
            (state / "baseos-volume").write_text("60\n", encoding="utf-8")
            (state / "baseos-muted").unlink()

            # Overlapping `volume restore` and `volume mute` on speaker (unplug USB first) must leave SPK off.
            amixer_delay.write_text("1\n", encoding="utf-8")
            shutil.rmtree(dac)
            amixer_log.write_text("", encoding="utf-8")
            with spawn_group([*shell, vol, "restore"], env=env) as p_r2:
                time.sleep(0.05)
                with spawn_group([*shell, vol, "mute"], env=env) as p_m2:
                    assert p_r2.wait(timeout=15) == 0
                    assert p_m2.wait(timeout=15) == 0
            assert (state / "baseos-muted").is_file()
            spk_writes = [l for l in amixer_log.read_text(encoding="utf-8").splitlines() if "-c 0 sset SPK " in l]
            assert spk_writes and spk_writes[-1].endswith("off"), (shell, spk_writes)
            (state / "baseos-muted").unlink()
            amixer_delay.unlink()

            # Recreate USB card 3 for ALSA checks; verify corrupt bt-audio marker is ignored by pactl & session-asound.
            dac.mkdir(parents=True)
            (dac / "id").write_text("USBDAC\n", encoding="utf-8")
            (dac / "pcmC3D0p").write_text("", encoding="utf-8")
            (run / "bt-audio").write_text("corrupt\" }\n", encoding="utf-8")
            assert subprocess.check_output([*shell, pactl, "get-default-sink"], env=env, text=True).strip() == "alsa_output.usb-baseos.card3"
            (run / "bt-audio").unlink()

            # 3. Real libasound check:
            #    (a) Session ALSA_CONFIG_PATH overrides ~/.asoundrc without modifying it.
            #    (b) Live ALSA `softvol` control on ONE SINGLE OPEN `snd_pcm_t` stream:
            #        `volume 5` -> live `volume mute` (0) -> live `volume unmute` (5%) -> live `volume 50` -> live `volume 0` (0),
            #        plus started-muted -> live unmute, for BOTH mixerless USB DAC AND HDMI!
            home = tmp / "home"
            home.mkdir()
            user_rc = home / ".asoundrc"
            user_rc.write_text(baseos_asoundrc, encoding="utf-8")
            rc_before = user_rc.read_bytes()

            sess_conf = run / "sess.conf"
            sess_master = run / "sess.alsa.conf"
            amixer_fail.write_text("1\n", encoding="utf-8")  # mixerless USB DAC -> usb-softvol
            subprocess.run([*shell, vol, "5"], env=env, check=True, timeout=15)
            subprocess.run(
                [*shell, "-c", f'. "{session_sh}" && baseos_prepare_session_asound "{sess_conf}" "{run}" "{sess_master}"'],
                env=dict(env, HOME=str(home)),
                check=True,
                timeout=15,
            )
            assert user_rc.read_bytes() == rc_before, "user ~/.asoundrc must never be modified"
            sess_text = sess_conf.read_text(encoding="utf-8")
            assert_no_ipc_plugins(sess_text)
            assert "type softvol" in sess_text and "type route" not in sess_text, (shell, sess_text)

            libasound = ctypes.CDLL("libasound.so.2", mode=ctypes.RTLD_GLOBAL)
            libasound.snd_config_update_free_global.restype = ctypes.c_int
            libasound.snd_config_update.restype = ctypes.c_int
            libasound.snd_config_search.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.POINTER(ctypes.c_void_p)]
            libasound.snd_config_search.restype = ctypes.c_int
            libasound.snd_config_get_string.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_char_p)]
            libasound.snd_config_get_string.restype = ctypes.c_int
            cfg_ptr = ctypes.c_void_p.in_dll(libasound, "snd_config")

            def eval_alsa_default(master_path: Path) -> str:
                saved_home = os.environ.get("HOME")
                saved_cfg = os.environ.get("ALSA_CONFIG_PATH")
                try:
                    os.environ["HOME"] = str(home)
                    os.environ["ALSA_CONFIG_PATH"] = str(master_path)
                    libasound.snd_config_update_free_global()
                    assert libasound.snd_config_update() >= 0
                    node = ctypes.c_void_p()
                    assert libasound.snd_config_search(cfg_ptr.value, b"pcm.default.playback.pcm", ctypes.byref(node)) == 0
                    val = ctypes.c_char_p()
                    assert libasound.snd_config_get_string(node, ctypes.byref(val)) == 0
                    return val.value.decode("utf-8")
                finally:
                    if saved_home is None:
                        os.environ.pop("HOME", None)
                    else:
                        os.environ["HOME"] = saved_home
                    if saved_cfg is None:
                        os.environ.pop("ALSA_CONFIG_PATH", None)
                    else:
                        os.environ["ALSA_CONFIG_PATH"] = saved_cfg
                    libasound.snd_config_update_free_global()

            assert eval_alsa_default(sess_master) == "pocket_port_playback", (shell, "USB session lost to ~/.asoundrc")

            def run_live_softvol_stream(conf_text: str, leaf_pcm: str, vol_actions: list) -> list:
                raw_out = tmp / "pcm.raw"
                if raw_out.exists():
                    raw_out.unlink()
                ctl_hook = (
                    'ctl.!hw {\n'
                    '    @args [ CARD ]\n'
                    '    @args.CARD {\n'
                    '        type string\n'
                    '        default "0"\n'
                    '    }\n'
                    '    type mem\n'
                    f'    state_file "{softvol_ctl}"\n'
                    '    control_name "Pocket SoftVol Playback Volume"\n'
                    '}\n'
                )
                test_conf = ctl_hook + re.sub(
                    rf"pcm\.{leaf_pcm}\s*\{{[^}}]*\}}",
                    f'pcm.{leaf_pcm} {{\n    type file\n    slave.pcm "null"\n    file "{raw_out}"\n    format "raw"\n}}',
                    conf_text,
                ).replace("card audiocodec", "card 0")
                cpath = tmp / "test_pcm.conf"
                mpath = tmp / "test_pcm.alsa.conf"
                cpath.write_text(test_conf, encoding="utf-8")
                mpath.write_text(
                    f'</usr/share/alsa/alsa.conf>\n@hooks.!0 {{\n  func load\n  files [ "{cpath}" ]\n  errors false\n}}\n',
                    encoding="utf-8",
                )
                saved_home = os.environ.get("HOME")
                saved_cfg = os.environ.get("ALSA_CONFIG_PATH")
                saved_pdir = os.environ.get("ALSA_PLUGIN_DIR")
                try:
                    os.environ["HOME"] = str(home)
                    os.environ["ALSA_CONFIG_PATH"] = str(mpath)
                    os.environ["ALSA_PLUGIN_DIR"] = str(ctl_plugin_dir)
                    libasound.snd_config_update_free_global()
                    pcm = ctypes.c_void_p()
                    assert libasound.snd_pcm_open(ctypes.byref(pcm), b"default", 0, 0) == 0
                    assert libasound.snd_pcm_set_params(pcm, 2, 3, 2, 48000, 1, 50000) == 0
                    frames = struct.pack("<" + "hh" * 64, *([10000, -10000] * 64))
                    for act in vol_actions:
                        if act is not None:
                            subprocess.run([*shell, vol, act], env=env, check=True, timeout=15)
                        assert libasound.snd_pcm_writei(pcm, frames, 64) == 64
                    libasound.snd_pcm_close(pcm)
                finally:
                    if saved_home is None:
                        os.environ.pop("HOME", None)
                    else:
                        os.environ["HOME"] = saved_home
                    if saved_cfg is None:
                        os.environ.pop("ALSA_CONFIG_PATH", None)
                    else:
                        os.environ["ALSA_CONFIG_PATH"] = saved_cfg
                    if saved_pdir is None:
                        os.environ.pop("ALSA_PLUGIN_DIR", None)
                    else:
                        os.environ["ALSA_PLUGIN_DIR"] = saved_pdir
                    libasound.snd_config_update_free_global()
                data = raw_out.read_bytes()
                samples = struct.unpack("<" + "h" * (len(data) // 2), data)
                stride = 64 * 2
                return [max(abs(x) for x in samples[i * stride : (i + 1) * stride]) for i in range(len(vol_actions))]

            # 3a. Mixerless USB DAC: SAME OPEN STREAM 5% -> live mute (0) -> live unmute (5%) -> live 50% -> live 0% (0).
            peaks_usb = run_live_softvol_stream(sess_text, "pocket_usb", [None, "mute", "unmute", "50", "0"])
            assert 8 <= peaks_usb[0] <= 40, (shell, "5% USB start peak", peaks_usb)
            assert peaks_usb[1] == 0, (shell, "live mute on open USB stream must drop to exact 0", peaks_usb)
            assert peaks_usb[2] == peaks_usb[0], (shell, "live unmute on open USB stream must return to 5%", peaks_usb)
            assert 650 <= peaks_usb[3] <= 850, (shell, "live 50% on open USB stream", peaks_usb)
            assert peaks_usb[4] == 0, (shell, "live 0% on open USB stream must drop to exact 0", peaks_usb)

            # 3b. Started MUTED -> open stream emits 0 -> live unmute mid-stream brings audio back!
            subprocess.run([*shell, vol, "5"], env=env, check=True, timeout=15)
            subprocess.run([*shell, vol, "mute"], env=env, check=True, timeout=15)
            subprocess.run(
                [*shell, "-c", f'. "{session_sh}" && baseos_prepare_session_asound "{sess_conf}" "{run}" "{sess_master}"'],
                env=dict(env, HOME=str(home)),
                check=True,
                timeout=15,
            )
            peaks_start_muted = run_live_softvol_stream(sess_conf.read_text(encoding="utf-8"), "pocket_usb", [None, "unmute"])
            assert peaks_start_muted[0] == 0 and 8 <= peaks_start_muted[1] <= 40, (shell, "started muted -> live unmute", peaks_start_muted)

            # 3c. HDMI (`ahubhdmi`): SAME OPEN STREAM 5% -> live mute (0) -> live unmute (5%) -> live 50%.
            (run / "audio-route").write_text("ahubhdmi\n", encoding="utf-8")
            subprocess.run([*shell, vol, "5"], env=env, check=True, timeout=15)
            subprocess.run(
                [*shell, "-c", f'. "{session_sh}" && baseos_prepare_session_asound "{sess_conf}" "{run}" "{sess_master}"'],
                env=dict(env, HOME=str(home)),
                check=True,
                timeout=15,
            )
            assert eval_alsa_default(sess_master) == "pocket_port_playback", (shell, "HDMI session lost to ~/.asoundrc")
            peaks_hdmi = run_live_softvol_stream(sess_conf.read_text(encoding="utf-8"), "pocket_hdmi", [None, "mute", "unmute", "50"])
            assert 8 <= peaks_hdmi[0] <= 40 and peaks_hdmi[1] == 0 and peaks_hdmi[2] == peaks_hdmi[0] and 650 <= peaks_hdmi[3] <= 850, (
                shell, "live HDMI softvol 5% -> mute -> unmute -> 50%", peaks_hdmi
            )
            (run / "audio-route").write_text("audiocodec\n", encoding="utf-8")
            amixer_fail.unlink()

            # Bluetooth session also wins over ~/.asoundrc and never locks static route on mute!
            (run / "bt-audio").write_text("AA:BB:CC:DD:EE:FF\n", encoding="utf-8")
            (state / "baseos-muted").write_text("1\n", encoding="utf-8")
            subprocess.run(
                [*shell, "-c", f'. "{session_sh}" && baseos_prepare_session_asound "{sess_conf}" "{run}" "{sess_master}"'],
                env=dict(env, HOME=str(home)),
                check=True,
                timeout=15,
            )
            assert "type route" not in sess_conf.read_text(encoding="utf-8")
            assert eval_alsa_default(sess_master) == "pocket_bt", (shell, "BT session lost to ~/.asoundrc")
            (state / "baseos-muted").unlink()
            (run / "bt-audio").unlink()

            # 4. pico8-run.sh exclusive mktemp -d (0700), SHA-256 execution binding, symlink/ancestor/traversal/archive rejection, orphan cleanup.
            app_dir = tmp / "p8app"
            p8tmp = tmp / "p8tmp"
            roms = tmp / "p8roms" / "pico-8"
            (app_dir / "bin").mkdir(parents=True)
            (app_dir / "portmaster" / "lib").mkdir(parents=True)
            shutil.copytree(DEPLOY / "portmaster", app_dir / "portmaster", dirs_exist_ok=True)
            p8tmp.mkdir()
            roms.mkdir(parents=True)
            pico_bin = roms / "pico8_64"
            pico_dat = roms / "pico8.dat"
            pico_bin.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            pico_sha = hashlib.sha256(pico_bin.read_bytes()).hexdigest()
            pico_dat.write_text("data", encoding="utf-8")
            mode_cap = tmp / "session_dir.txt"
            make_exec(app_dir / "bin" / "pocket-fb", "#!/bin/sh\nexit 0\n")
            make_exec(
                app_dir / "bin" / "portmaster-exec",
                f"""#!/bin/sh
sdir=${{PICO8_EXEC_BIN%/*}}
echo "$sdir" >"{mode_cap}"
stat -c '%a' "$sdir" >>"{mode_cap}"
exit 0
""",
            )
            p8_env = dict(
                env,
                BRICK_APP=str(app_dir),
                BASEOS_PICO8_TMP=str(p8tmp),
                HOME=str(home),
                POCKETUI_DEVICE="rg35xx-sp",
                BASEOS_TARGET="rg35xxsp",
                SWAYSOCK="",
            )

            # Seed an orphaned session dir from a dead PID (simulate prior SIGKILL): next launch must reap it!
            orphan = p8tmp / "session-999999-orph01"
            orphan.mkdir()
            (orphan / "pico8_64").write_text("stale", encoding="utf-8")
            r_ok = subprocess.run([*shell, pico8_run, "--sha256", pico_sha, str(pico_bin), "splore"], env=p8_env, capture_output=True, text=True, timeout=15)
            assert r_ok.returncode == 0, (shell, r_ok.stderr)
            assert not orphan.exists(), "pico8-run.sh must reap orphaned session directories from dead PIDs"
            cap_lines = mode_cap.read_text(encoding="utf-8").splitlines()
            assert len(cap_lines) == 2 and "/session-" in cap_lines[0] and cap_lines[1] == "700", (shell, cap_lines)

            # Reject missing SHA-256, TOCTOU-swapped binary (wrong SHA-256), symlinked parent directory,
            # symlinked pico8_64, empty pico8_64, symlinked staging base, path traversal, and .zip/.7z carts.
            # Runtime binary/checksum validation failures must emit dedicated exit code 78 so pocket-ui
            # can retry normal carts once as a full hosted pocket-core (FAKE-08) session.
            mode_cap.unlink()
            assert subprocess.run([*shell, pico8_run, str(pico_bin), "splore"], env=p8_env, capture_output=True).returncode == 78, "missing sha256 must exit 78"
            wrong_sha = "0" * 64
            r_swap = subprocess.run([*shell, pico8_run, "--sha256", wrong_sha, str(pico_bin), "splore"], env=p8_env, capture_output=True, text=True)
            assert r_swap.returncode == 78 and "checksum mismatch" in r_swap.stderr, (shell, r_swap.returncode, r_swap.stderr)
            assert not mode_cap.exists(), "checksum mismatch must abort BEFORE executing portmaster-exec"
            assert not list(p8tmp.iterdir()), "checksum mismatch must clean up private session dir"

            sym_parent = tmp / "p8roms" / "sym_pico8"
            sym_parent.symlink_to(roms)
            assert subprocess.run([*shell, pico8_run, "--sha256", pico_sha, str(sym_parent / "pico8_64"), "splore"], env=p8_env, capture_output=True).returncode == 78
            sym_bin = roms / "sym_pico8_64"
            sym_bin.symlink_to(pico_bin)
            assert subprocess.run([*shell, pico8_run, "--sha256", pico_sha, str(sym_bin), "splore"], env=p8_env, capture_output=True).returncode == 78
            empty_dir = roms / "empty"
            empty_dir.mkdir()
            (empty_dir / "pico8_64").write_text("", encoding="utf-8")
            (empty_dir / "pico8.dat").write_text("data", encoding="utf-8")
            assert subprocess.run([*shell, pico8_run, "--sha256", pico_sha, str(empty_dir / "pico8_64"), "splore"], env=p8_env, capture_output=True).returncode == 78
            assert subprocess.run([*shell, pico8_run, "--sha256", pico_sha, f"{roms}/../pico-8/pico8_64", "splore"], env=p8_env, capture_output=True).returncode == 78
            zip_cart = roms / "Pack.zip"
            zip_cart.write_bytes(b"PK\x03\x04")
            assert subprocess.run([*shell, pico8_run, "--sha256", pico_sha, str(pico_bin), "run", str(zip_cart)], env=p8_env, capture_output=True).returncode == 78
            sym_tmp = tmp / "sym_p8tmp"
            sym_tmp.symlink_to(p8tmp)
            assert subprocess.run(
                [*shell, pico8_run, "--sha256", pico_sha, str(pico_bin), "splore"],
                env=dict(p8_env, BASEOS_PICO8_TMP=str(sym_tmp)),
                capture_output=True,
            ).returncode != 0

            # 5. baseos-hdmi refuses panel refresh reset on failed LCD return, unreadable DISP_SYS, AND when allow_unsafe=1.
            hdir = tmp / "hguard"
            hdir.mkdir()
            h_disp = hdir / "disp"
            h_disp.write_text("screen 0:\n\thdmi output mode(10)\tfps:60.0\t1920x1080\n", encoding="utf-8")
            h_panel_reset = hdir / "reset"
            h_panel_reset.write_text("", encoding="utf-8")
            h_panel_unsafe = hdir / "allow_unsafe"
            h_panel_unsafe.write_text("0\n", encoding="utf-8")
            h_hw = hdir / "brick-hw"
            make_exec(h_hw, "#!/bin/sh\n[ \"$1\" = fb-size ] && echo 1280x720\nexit 0\n")
            h_vol = hdir / "volume"
            make_exec(h_vol, "#!/bin/sh\nexit 0\n")
            henv = dict(
                os.environ,
                BASEOS_DISP_SYS=str(h_disp),
                BASEOS_DISPDBG=str(hdir / "no-dbg"),
                BASEOS_FB_BLANK=str(hdir / "no-blank"),
                BASEOS_HW=str(h_hw),
                BASEOS_VOLUME_CMD=str(h_vol),
                BASEOS_STATE=str(state),
                BASEOS_RUN=str(run),
                BASEOS_PANEL_RESET=str(h_panel_reset),
                BASEOS_PANEL_UNSAFE=str(h_panel_unsafe),
                BASEOS_HDMI_UNBLANK_SECS="0",
            )
            r_fail_lcd = subprocess.run([*shell, hdmi_bin, "switch", "lcd", "", "", "640x480"], env=henv, capture_output=True, text=True, timeout=15)
            assert r_fail_lcd.returncode != 0
            assert h_panel_reset.read_text(encoding="utf-8") == "", "failed LCD return must NOT trigger panel refresh reset"

            # Unreadable / missing DISP_SYS during HDMI switch must ALSO refuse blind panel reset!
            h_extcon = hdir / "extcon"
            h_extcon.mkdir()
            (h_extcon / "state").write_text("HDMI=1\n", encoding="utf-8")
            h_dbg = hdir / "dispdbg"
            h_dbg.mkdir()
            for f in ("name", "command", "param", "start"):
                (h_dbg / f).write_text("", encoding="utf-8")
            henv_nodisp = dict(
                henv,
                BASEOS_HDMI_EXTCON=str(h_extcon),
                BASEOS_DISPDBG=str(h_dbg),
                BASEOS_DISP_SYS=str(hdir / "missing-disp"),
                BASEOS_HDMI_WAIT_STEPS="1",
                BASEOS_HDMI_WAIT_STEP_SECS="0.01",
                BASEOS_HDMI_SETTLE_SECS="0",
            )
            subprocess.run([*shell, hdmi_bin, "switch", "hdmi"], env=henv_nodisp, capture_output=True, text=True, timeout=15)
            assert h_panel_reset.read_text(encoding="utf-8") == "", "missing DISP_SYS must NOT trigger blind panel refresh reset"

            # Confirmed LCD return with allow_unsafe=1 must also skip reset!
            h_disp.write_text("screen 0:\n\tlcd output\tbacklight( 50)\tfps:60.0\t 640x 480\n", encoding="utf-8")
            make_exec(h_hw, "#!/bin/sh\n[ \"$1\" = fb-size ] && echo 640x480\nexit 0\n")
            h_panel_unsafe.write_text("1\n", encoding="utf-8")
            r_unsafe = subprocess.run([*shell, hdmi_bin, "switch", "lcd", "", "", "640x480"], env=henv, capture_output=True, text=True, timeout=15)
            assert r_unsafe.returncode == 0, (shell, r_unsafe.stderr)
            assert h_panel_reset.read_text(encoding="utf-8") == "", "allow_unsafe=1 must suspend automatic panel refresh reset"
    finally:
        shutil.rmtree(ctl_plugin_dir, ignore_errors=True)


def test_portmaster_runtime_python_prepends_assets_lib() -> None:
    """PortMaster runtime installer (`deploy/brick/portmaster-runtime.sh::runtime_python`) must
    prepend `$ASSETS/lib` (e.g. BaseOS's bundled libffi.so.7) to `LD_LIBRARY_PATH` when present,
    and leave `LD_LIBRARY_PATH` unchanged when `$ASSETS/lib` is absent (TrimUI Brick)."""
    pm_runtime = str(ROOT / "deploy" / "brick" / "portmaster-runtime.sh")

    for idx, shell in enumerate(_shells()):
        with tempfile.TemporaryDirectory(prefix=f"baseos-pm-pylib-{idx}-") as td:
            tmp = Path(td)
            card = tmp / "card"
            app = card / "pocket-ui" / "app"
            assets = app / "portmaster"
            (app / "bin").mkdir(parents=True)
            assets.mkdir(parents=True)
            (assets / "portmaster-extract.py").write_text("# mock\n", encoding="utf-8")

            fixtures = tmp / "fixtures"
            fixtures.mkdir()
            manifest_lines = []
            for kind, url_name, payload in (
                ("python", "python.tar.gz", b"fake-python-archive"),
                ("lib/libdemo.so", "libdemo.so", b"fake-lib-bytes"),
                ("portmaster", "pm-v1.zip", b"fake-pm-archive"),
            ):
                src = fixtures / url_name
                src.write_bytes(payload)
                sha = hashlib.sha256(payload).hexdigest()
                manifest_lines.append(f"{kind}|{sha}|{len(payload)}|https://example.invalid/{url_name}")
            manifest = assets / "portmaster-manifest.txt"
            manifest.write_text("\n".join(manifest_lines) + "\n", encoding="utf-8")

            ld_log = tmp / "runtime-python-ld.log"
            fake_df = tmp / "df"
            make_exec(fake_df, "#!/bin/sh\necho 'Filesystem 1024-blocks Used Available Capacity Mounted'\necho '/dev/mmc 2000000 100000 1900000 5% /mnt'\n")
            fake_ui = app / "bin" / "pocket-ui"
            make_exec(
                fake_ui,
                f"""#!/bin/sh
case "$1" in
  --download-asset)
    url=$2; dest=$5
    name=${{url##*/}}
    cp "{fixtures}/$name" "$dest"
    exit 0
    ;;
  --unpack-runtime)
    rt=$3
    mkdir -p "$rt/bin" "$rt/lib"
    cat >"$rt/bin/python3" <<'PYEOF'
#!/bin/sh
echo "LD=$LD_LIBRARY_PATH ARGS=$*" >>"{ld_log}"
if [ "$1" = "{assets}/portmaster-extract.py" ]; then
  if [ "$2" = "--copy" ]; then
    mkdir -p "${{4%/*}}"
    cp "$3" "$4"
  elif [ "$2" != "--prepare" ]; then
    mkdir -p "$3/PortMaster"
    printf 'hm\\n' >"$3/PortMaster/harbourmaster"
    printf 'gp\\n' >"$3/PortMaster/gptokeyb"
  fi
fi
exit 0
PYEOF
    chmod 0755 "$rt/bin/python3"
    exit 0
    ;;
esac
exit 1
""",
            )

            def run_ensure(with_assets_lib: bool) -> list[str]:
                data = tmp / ("pm-data-with-lib" if with_assets_lib else "pm-data-no-lib")
                ld_log.write_text("", encoding="utf-8")
                assets_lib = assets / "lib"
                if with_assets_lib:
                    assets_lib.mkdir(exist_ok=True)
                elif assets_lib.exists():
                    shutil.rmtree(assets_lib)
                env = dict(
                    os.environ,
                    BRICK_APP=str(app),
                    BRICK_CARD=str(card),
                    BRICK_PORTMASTER_DATA=str(data),
                    BRICK_PORTMASTER_MANIFEST=str(manifest),
                    BRICK_PORTMASTER_DF=str(fake_df),
                    BRICK_FIRMWARE=str(tmp / "fw"),
                )
                r = subprocess.run([*shell, pm_runtime, "ensure"], env=env, capture_output=True, text=True, timeout=20)
                assert r.returncode == 0, (shell, with_assets_lib, r.stdout, r.stderr)
                lines = [l for l in ld_log.read_text(encoding="utf-8").splitlines() if l.startswith("LD=")]
                assert len(lines) >= 4, (shell, with_assets_lib, lines)
                return lines

            # 1. With $ASSETS/lib present (BaseOS): every runtime_python call (incl. --copy) prepends $ASSETS/lib!
            with_lib_lines = run_ensure(with_assets_lib=True)
            want_prefix = f"LD={assets / 'lib'}:"
            for line in with_lib_lines:
                assert line.startswith(want_prefix), (shell, want_prefix, line)
            assert any("--copy" in l for l in with_lib_lines), (shell, with_lib_lines)

            # 2. Without $ASSETS/lib (TrimUI Brick): LD_LIBRARY_PATH starts directly with staged runtime/lib.
            no_lib_lines = run_ensure(with_assets_lib=False)
            for line in no_lib_lines:
                assert str(assets / "lib") not in line, (shell, line)
                assert line.startswith(f"LD={tmp / 'pm-data-no-lib' / '.stage' / 'runtime' / 'lib'}:"), (shell, line)


def test_portmaster_download_curl_fallback() -> None:
    """`deploy/brick/portmaster-download.sh` must prefer `BRICK_PORTMASTER_CURL`, then an executable
    regular `$app/bin/curl` (TrimUI Brick), and finally fall back to `command -v curl` in PATH (BaseOS)."""
    dl_script = str(ROOT / "deploy" / "brick" / "portmaster-download.sh")
    sys_bin = "/usr/bin:/bin"

    for idx, shell in enumerate(_shells()):
        with tempfile.TemporaryDirectory(prefix=f"baseos-pm-curl-{idx}-") as td:
            tmp = Path(td)
            app = tmp / "app"
            (app / "bin").mkdir(parents=True)
            path_bin = tmp / "path-bin"
            path_bin.mkdir()
            log = tmp / "curl.log"

            def write_mock_curl(dst: Path, tag: str) -> None:
                make_exec(
                    dst,
                    f"""#!/bin/sh
echo "{tag} $*" >>"{log}"
out=
while [ "$#" -gt 0 ]; do
  if [ "$1" = "--output" ]; then
    out=$2
    shift 2
    continue
  fi
  shift
done
printf '%s\\n' "{tag}" >"$out"
exit 0
""",
                )

            override_curl = tmp / "override-curl"
            app_curl = app / "bin" / "curl"
            path_curl = path_bin / "curl"
            write_mock_curl(override_curl, "OVERRIDE")
            write_mock_curl(app_curl, "APP")
            write_mock_curl(path_curl, "PATH")

            base_env = {
                "PATH": f"{path_bin}:{sys_bin}",
                "BRICK_APP": str(app),
            }

            # 1. Explicit BRICK_PORTMASTER_CURL wins over both $app/bin/curl and PATH curl.
            out1 = tmp / "out1.bin"
            r1 = subprocess.run(
                [*shell, dl_script, "https://example.invalid/a.zip", str(out1)],
                env=dict(base_env, BRICK_PORTMASTER_CURL=str(override_curl)),
                capture_output=True,
                text=True,
                timeout=15,
            )
            assert r1.returncode == 0, (shell, r1.stderr)
            assert out1.read_text(encoding="utf-8").strip() == "OVERRIDE"

            # 2. Without override, executable $app/bin/curl wins over PATH curl (TrimUI Brick unchanged).
            out2 = tmp / "out2.bin"
            r2 = subprocess.run(
                [*shell, dl_script, "https://example.invalid/b.zip", str(out2)],
                env=base_env,
                capture_output=True,
                text=True,
                timeout=15,
            )
            assert r2.returncode == 0, (shell, r2.stderr)
            assert out2.read_text(encoding="utf-8").strip() == "APP"

            # 3. Without $app/bin/curl (BaseOS), falls back to curl in PATH.
            app_curl.unlink()
            out3 = tmp / "out3.bin"
            r3 = subprocess.run(
                [*shell, dl_script, "https://example.invalid/c.zip", str(out3)],
                env=base_env,
                capture_output=True,
                text=True,
                timeout=15,
            )
            assert r3.returncode == 0, (shell, r3.stderr)
            assert out3.read_text(encoding="utf-8").strip() == "PATH"

            # 4. A non-executable file or directory at $app/bin/curl also falls back cleanly to PATH curl.
            app_curl.mkdir()
            out4 = tmp / "out4.bin"
            r4 = subprocess.run(
                [*shell, dl_script, "https://example.invalid/d.zip", str(out4)],
                env=base_env,
                capture_output=True,
                text=True,
                timeout=15,
            )
            assert r4.returncode == 0, (shell, r4.stderr)
            assert out4.read_text(encoding="utf-8").strip() == "PATH"
            app_curl.rmdir()

            # 5. Missing both $app/bin/curl and PATH curl exits 127 with clear stderr.
            empty_bin = tmp / "empty-bin"
            empty_bin.mkdir()
            for tool in ("dirname", "mv", "rm", "sleep"):
                src = shutil.which(tool)
                if src:
                    (empty_bin / tool).symlink_to(src)
            r5 = subprocess.run(
                [*shell, dl_script, "https://example.invalid/e.zip", str(tmp / "out5.bin")],
                env={"PATH": str(empty_bin), "BRICK_APP": str(app)},
                capture_output=True,
                text=True,
                timeout=15,
            )
            assert r5.returncode == 127 and "curl not found" in r5.stderr, (shell, r5.returncode, r5.stderr)


def test_pico8_splore_wget_shim_translates_https_flags_safely() -> None:
    """`deploy/baseos/pico8-run.sh` stages a private 0700 POSIX-sh `wget` shim ahead of PATH only when
    `curl` exists, translates compact/separated GNU wget flags and non-clobber/query filenames safely
    without `eval` or `--insecure`, and defends against shell injection."""
    pico8_run = str(DEPLOY / "pico8-run.sh")
    py_bin = sys.executable

    for idx, shell in enumerate(_shells()):
        with tempfile.TemporaryDirectory(prefix=f"baseos-p8-wget-{idx}-") as td:
            tmp = Path(td)
            app_dir = tmp / "app"
            p8tmp = tmp / "p8tmp"
            home = tmp / "home"
            run = tmp / "run"
            roms = tmp / "roms" / "pico-8"
            (app_dir / "bin").mkdir(parents=True)
            (app_dir / "portmaster" / "lib").mkdir(parents=True)
            shutil.copytree(DEPLOY / "portmaster", app_dir / "portmaster", dirs_exist_ok=True)
            for d in (p8tmp, home, run, roms):
                d.mkdir(parents=True)

            pico_bin = roms / "pico8_64"
            pico_dat = roms / "pico8.dat"
            pico_bin.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            pico_sha = hashlib.sha256(pico_bin.read_bytes()).hexdigest()
            pico_dat.write_text("data", encoding="utf-8")
            make_exec(app_dir / "bin" / "pocket-fb", "#!/bin/sh\nexit 0\n")

            # Mock curl records every invocation (argv + SSL env) as JSON and writes payload to -o or stdout.
            mock_bin = tmp / "mock-bin"
            mock_bin.mkdir()
            curl_log = tmp / "curl-calls.jsonl"
            mock_curl = mock_bin / "curl"
            make_exec(
                mock_curl,
                f"""#!{py_bin}
import json, os, sys
args = sys.argv[1:]
with open({str(curl_log)!r}, "a", encoding="utf-8") as fh:
    fh.write(json.dumps({{
        "argv": args,
        "ssl": os.environ.get("SSL_CERT_FILE", ""),
        "cabundle": os.environ.get("CURL_CA_BUNDLE", ""),
    }}) + "\\n")
out = None
i = 0
while i < len(args):
    if args[i] == "-o" and i + 1 < len(args):
        out = args[i + 1]
        i += 2
    else:
        i += 1
url = args[-1] if args else ""
body = f"BODY:{{url}}\\n"
if out is not None:
    with open(out, "w", encoding="utf-8") as fh:
        fh.write(body)
else:
    sys.stdout.write(body)
""",
            )

            # Extract the generated wget shim and inspect permissions + PATH injection inside the wrapper.
            captured_shim = tmp / "captured-wget"
            probe_info = tmp / "probe.json"
            make_exec(
                app_dir / "bin" / "portmaster-exec",
                f"""#!{py_bin}
import json, os, shutil, stat, subprocess, sys
wrapper = sys.argv[1]
sdir = os.path.dirname(os.environ["PICO8_EXEC_BIN"])
sbin = os.path.join(sdir, "bin")
shim = os.path.join(sbin, "wget")
info = {{
    "sbin_exists": os.path.isdir(sbin),
    "shim_exists": os.path.isfile(shim),
    "sbin_mode": oct(stat.S_IMODE(os.stat(sbin).st_mode)) if os.path.isdir(sbin) else "",
    "shim_mode": oct(stat.S_IMODE(os.stat(shim).st_mode)) if os.path.isfile(shim) else "",
    "env_sbin": os.environ.get("PICO8_SESSION_BIN", ""),
    "env_curl": os.environ.get("PICO8_WGET_CURL", ""),
}}
if os.path.isfile(shim):
    shutil.copy2(shim, {str(captured_shim)!r})
    os.chmod({str(captured_shim)!r}, 0o700)
# Run wrapper with PICO8_EXEC_BIN replaced by a tiny PATH probe to confirm $session_dir/bin leads PATH.
probe = os.path.join(sdir, "probe_path.sh")
with open(probe, "w", encoding="utf-8") as fh:
    fh.write("#!/bin/sh\\nprintf '%s' \\"$PATH\\"\\n")
os.chmod(probe, 0o700)
env = dict(os.environ, PICO8_EXEC_BIN=probe)
res = subprocess.run(["/bin/sh", wrapper], env=env, capture_output=True, text=True, check=True)
info["wrapper_path"] = res.stdout
with open({str(probe_info)!r}, "w", encoding="utf-8") as fh:
    json.dump(info, fh)
""",
            )

            p8_env = dict(
                os.environ,
                PATH=f"{mock_bin}:/usr/bin:/bin",
                BRICK_APP=str(app_dir),
                BASEOS_PICO8_TMP=str(p8tmp),
                BASEOS_RUN=str(run),
                HOME=str(home),
                POCKETUI_DEVICE="rg35xx-sp",
                BASEOS_TARGET="rg35xxsp",
                SWAYSOCK="",
            )
            r_stage = subprocess.run(
                [*shell, pico8_run, "--sha256", pico_sha, str(pico_bin), "splore"],
                env=p8_env,
                capture_output=True,
                text=True,
                timeout=15,
            )
            assert r_stage.returncode == 0, (shell, r_stage.stderr)
            info = json.loads(probe_info.read_text(encoding="utf-8"))
            assert info["sbin_exists"] and info["shim_exists"], (shell, info)
            assert info["sbin_mode"] == "0o700" and info["shim_mode"] == "0o700", (shell, info)
            assert info["wrapper_path"].startswith(info["env_sbin"] + ":"), (shell, info)
            assert info["env_curl"] == str(mock_curl), (shell, info)

            # Verify generated shim passes syntax checks under both dash and busybox ash.
            for syn in (["dash", "-n"], ["busybox", "ash", "-n"]):
                if shutil.which(syn[0]):
                    subprocess.run([*syn, str(captured_shim)], check=True, timeout=10)

            # Verify when curl is NOT in PATH, no wget shim is created and PICO8_SESSION_BIN is unset.
            nocurl_bin = tmp / "nocurl-bin"
            nocurl_bin.mkdir()
            for tool in ("cat", "chmod", "cp", "ln", "mkdir", "mktemp", "mv", "rm", "sha256sum", "tr", "kill", "sleep", "sh", "awk", "sed", "grep", "date", "printf", "stat", "id"):
                src = shutil.which(tool)
                if src:
                    (nocurl_bin / tool).symlink_to(src)
            r_nocurl = subprocess.run(
                [*shell, pico8_run, "--sha256", pico_sha, str(pico_bin), "splore"],
                env=dict(p8_env, PATH=str(nocurl_bin), PICO8_SESSION_BIN="/stale/bin", PICO8_WGET_CURL="/stale/curl"),
                capture_output=True,
                text=True,
                timeout=15,
            )
            assert r_nocurl.returncode == 0, (shell, r_nocurl.stderr)
            info_nc = json.loads(probe_info.read_text(encoding="utf-8"))
            assert not info_nc["shim_exists"] and info_nc["env_sbin"] == "", (shell, info_nc)

            # Now exercise every wget shim case under the current shell (dash / busybox ash).
            work = tmp / "work"
            work.mkdir()
            shim_env = {
                "PATH": f"{mock_bin}:/usr/bin:/bin",
                "PICO8_WGET_CURL": str(mock_curl),
                "HOME": str(home),
            }

            def run_wget(args: list[str], cwd: Path = work) -> tuple[subprocess.CompletedProcess, list[dict]]:
                curl_log.write_text("", encoding="utf-8")
                res = subprocess.run(
                    [*shell, str(captured_shim), *args],
                    cwd=str(cwd),
                    env=shim_env,
                    capture_output=True,
                    text=True,
                    timeout=15,
                )
                calls = [json.loads(l) for l in curl_log.read_text(encoding="utf-8").splitlines() if l.strip()]
                return res, calls

            # Case 1: Classic separated flags + --no-check-certificate (must NEVER forward -k/--insecure!).
            r, calls = run_wget([
                "-q", "-S", "-nv", "-nd", "--no-check-certificate", "--content-disposition",
                "--show-progress", "--no-cache",
                "-T", "10", "-t", "2", "--user-agent=PICO-8/0.2.6",
                "--header=X-One: alpha", "--header", "X-Two: beta",
                "-O", "out.png", "https://www.lexaloffle.com/bbs/carts/celeste.p8.png",
            ])
            assert r.returncode == 0, (shell, r.stderr)
            assert len(calls) == 1
            av = calls[0]["argv"]
            assert "-k" not in av and "--insecure" not in av and "-O" not in av, (shell, av)
            assert "--connect-timeout" in av and av[av.index("--connect-timeout") + 1] == "10", av
            assert "--max-time" in av and av[av.index("--max-time") + 1] == "10", av
            assert "--retry" in av and av[av.index("--retry") + 1] == "1", av  # 2 tries = 1 retry
            assert "-A" in av and av[av.index("-A") + 1] == "PICO-8/0.2.6", av
            assert "-H" in av and "X-One: alpha" in av and "X-Two: beta" in av, av
            assert "-o" in av and av[av.index("-o") + 1] == "out.png", av
            assert av[-2:] == ["--", "https://www.lexaloffle.com/bbs/carts/celeste.p8.png"], av
            if Path("/etc/ssl/certs/ca-certificates.crt").is_file():
                assert calls[0]["ssl"] == "/etc/ssl/certs/ca-certificates.crt", calls[0]
                assert calls[0]["cabundle"] == "/etc/ssl/certs/ca-certificates.crt", calls[0]
            assert (work / "out.png").read_text(encoding="utf-8") == "BODY:https://www.lexaloffle.com/bbs/carts/celeste.p8.png\n"

            # Case 2: Compact short flags: -qO-, -O-, -O -, -Ofile, -qOfile, -T10, -t0, -Uagent.
            r, calls = run_wget(["-qO-", "-T10", "-t0", "-Uagent/1.0", "https://www.lexaloffle.com/bbs/cpost_lister3.php?cat=7"])
            assert r.returncode == 0, (shell, r.stderr)
            assert r.stdout == "BODY:https://www.lexaloffle.com/bbs/cpost_lister3.php?cat=7\n"
            av = calls[0]["argv"]
            assert "-o" not in av and "-O" not in av and "-C" not in av, av
            assert av[av.index("--connect-timeout") + 1] == "10" and av[av.index("--max-time") + 1] == "10", av
            assert av[av.index("--retry") + 1] == "10", av  # GNU wget -t0 (unlimited) -> bounded 10, never 0!
            assert av[av.index("-A") + 1] == "agent/1.0", av

            r, calls = run_wget(["--tries=0", "--timeout=0", "-O-", "-c", "https://www.lexaloffle.com/bbs/feed"])
            assert r.returncode == 0 and "BODY:https://www.lexaloffle.com/bbs/feed\n" == r.stdout, (shell, r.stderr)
            av = calls[0]["argv"]
            assert "--connect-timeout" not in av and "--max-time" not in av, av
            assert av[av.index("--retry") + 1] == "10", av
            assert "-C" not in av, "must not pass -C - when writing to stdout"

            r, calls = run_wget(["-Ocompact.p8", "https://www.lexaloffle.com/bbs/c1.p8"])
            assert r.returncode == 0 and (work / "compact.p8").is_file(), (shell, r.stderr)
            r, calls = run_wget(["-qOcompact2.p8", "https://www.lexaloffle.com/bbs/c2.p8"])
            assert r.returncode == 0 and (work / "compact2.p8").is_file(), (shell, r.stderr)

            # Case 3: Query/Fragment stripping + Non-Clobber (.1, .2) + -nc + -P dir + index.html fallback!
            qwork = tmp / "qwork"
            qwork.mkdir()
            qurl1 = "https://www.lexaloffle.com/bbs/get_cart.php?cat=7&lid=42"
            qurl2 = "https://www.lexaloffle.com/bbs/get_cart.php?cat=7&lid=99#section"
            r, calls = run_wget([qurl1], cwd=qwork)
            assert r.returncode == 0, (shell, r.stderr)
            assert "-O" not in calls[0]["argv"] and calls[0]["argv"][calls[0]["argv"].index("-o") + 1] == "get_cart.php", calls[0]
            assert (qwork / "get_cart.php").read_text(encoding="utf-8") == f"BODY:{qurl1}\n"

            # Second download of same derived basename MUST create get_cart.php.1, NEVER clobber get_cart.php!
            r, calls = run_wget([qurl2], cwd=qwork)
            assert r.returncode == 0, (shell, r.stderr)
            assert calls[0]["argv"][calls[0]["argv"].index("-o") + 1] == "get_cart.php.1", calls[0]
            assert (qwork / "get_cart.php").read_text(encoding="utf-8") == f"BODY:{qurl1}\n"
            assert (qwork / "get_cart.php.1").read_text(encoding="utf-8") == f"BODY:{qurl2}\n"

            # -nc / --no-clobber skips existing file without calling curl!
            r, calls = run_wget(["-nc", qurl2], cwd=qwork)
            assert r.returncode == 0 and calls == [], (shell, r.stderr, calls)
            assert (qwork / "get_cart.php").read_text(encoding="utf-8") == f"BODY:{qurl1}\n"
            assert not (qwork / "get_cart.php.2").exists()

            # -nc -O existing_file must never overwrite an existing file or symlink (nor append extra URLs).
            existing_cart = qwork / "existing.p8"
            existing_cart.write_text("KEEP-ORIGINAL\n", encoding="utf-8")
            r, calls = run_wget(["-nc", "-O", str(existing_cart), qurl1], cwd=qwork)
            assert r.returncode == 0 and calls == [], (shell, r.stderr, calls)
            assert existing_cart.read_text(encoding="utf-8") == "KEEP-ORIGINAL\n"
            r, calls = run_wget(["-nc", "-O", str(existing_cart), qurl1, qurl2], cwd=qwork)
            assert r.returncode == 0 and calls == [], (shell, r.stderr, calls)
            assert existing_cart.read_text(encoding="utf-8") == "KEEP-ORIGINAL\n"
            dangling_out = qwork / "dangling.p8"
            dangling_out.symlink_to(qwork / "nonexistent-target")
            r, calls = run_wget(["-nc", "-O", str(dangling_out), qurl1], cwd=qwork)
            assert r.returncode == 0 and calls == [], (shell, r.stderr, calls)
            assert dangling_out.is_symlink() and not (qwork / "nonexistent-target").exists()
            fresh_cart = qwork / "fresh.p8"
            r, calls = run_wget(["-nc", "-O", str(fresh_cart), qurl1], cwd=qwork)
            assert r.returncode == 0 and len(calls) == 1, (shell, r.stderr, calls)
            assert fresh_cart.read_text(encoding="utf-8") == f"BODY:{qurl1}\n"
            r, calls = run_wget(["-nc", "-O", "-", qurl1], cwd=qwork)
            assert r.returncode == 0 and r.stdout == f"BODY:{qurl1}\n", (shell, r.stderr, r.stdout)

            # Trailing-slash and root URLs fall back to index.html (never empty filename!).
            r, calls = run_wget(["https://www.lexaloffle.com/bbs/?cat=7"], cwd=qwork)
            assert r.returncode == 0 and (qwork / "index.html").is_file(), (shell, r.stderr)
            r, calls = run_wget(["https://www.lexaloffle.com"], cwd=qwork)
            assert r.returncode == 0 and (qwork / "index.html.1").is_file(), (shell, r.stderr)

            # -P dir and -Pdir write into prefix directory with non-clobber!
            pdir = tmp / "pref dir"
            r, calls = run_wget(["-P", str(pdir), qurl1], cwd=qwork)
            assert r.returncode == 0 and (pdir / "get_cart.php").is_file(), (shell, r.stderr)
            r, calls = run_wget([f"-P{pdir}", qurl2], cwd=qwork)
            assert r.returncode == 0 and (pdir / "get_cart.php.1").is_file(), (shell, r.stderr)

            # Case 4: Multiple URLs (non-clobber default, -O FILE append, and -O - stdout).
            mwork = tmp / "mwork"
            mwork.mkdir()
            r, calls = run_wget([qurl1, qurl2], cwd=mwork)
            assert r.returncode == 0 and len(calls) == 2, (shell, r.stderr, calls)
            assert (mwork / "get_cart.php").read_text(encoding="utf-8") == f"BODY:{qurl1}\n"
            assert (mwork / "get_cart.php.1").read_text(encoding="utf-8") == f"BODY:{qurl2}\n"

            r, calls = run_wget(["-O", "combined.txt", qurl1, qurl2], cwd=mwork)
            assert r.returncode == 0 and len(calls) == 2, (shell, r.stderr, calls)
            assert (mwork / "combined.txt").read_text(encoding="utf-8") == f"BODY:{qurl1}\nBODY:{qurl2}\n"

            # Case 5: Missing required arguments and unsupported schemes reject with Exit 2.
            for bad_args in (
                ["-O"],
                ["-qO"],
                [qurl1, "-O"],
                ["--output-document"],
                ["--output-document=", qurl1],
                ["-T"],
                ["-t"],
                ["-P"],
                ["-U"],
                ["--header"],
                ["-q"],
                ["file:///etc/passwd"],
                ["ftp://example.invalid/a"],
            ):
                r, calls = run_wget(bad_args, cwd=work)
                assert r.returncode == 2 and calls == [], (shell, bad_args, r.returncode, r.stderr, calls)

            # Case 6: Shell injection defense (spaces, $(), backticks, semicolons, quotes, globs).
            marker = work / "INJECTED"
            evil_url = f"https://www.lexaloffle.com/bbs/get_cart.php?q=$(touch {marker});`touch {marker}`&x=*"
            evil_ua = f"PICO $(touch {marker}) 'quoted' \"dq\""
            evil_hdr = f"X-Evil: $(touch {marker}); id"
            evil_out = str(work / "cart $(touch INJECTED).p8.png")
            r, calls = run_wget(
                ["--user-agent", evil_ua, "--header", evil_hdr, "-O", evil_out, "--", evil_url],
                cwd=work,
            )
            assert r.returncode == 0, (shell, r.stderr)
            assert not marker.exists(), "shell injection executed via wget shim arguments!"
            assert len(calls) == 1
            av = calls[0]["argv"]
            assert av[av.index("-A") + 1] == evil_ua, av
            assert av[av.index("-H") + 1] == evil_hdr, av
            assert av[av.index("-o") + 1] == evil_out, av
            assert av[-2:] == ["--", evil_url], av


def test_session_asound_lock_uses_subshell_pid_and_atomic_stale_reclaim() -> None:
    """`baseos_sync_session_softvol` runs inside a subshell and MUST record the subshell's own real PID
    (never the parent shell's `$$`) in `baseos-volume.lock.d/pid`, so a dead parent shell never lets a
    second caller falsely reclaim an active lock, while dead-owner locks are reclaimed atomically."""
    session_sh = str(DEPLOY / "portmaster" / "session-asound.sh")

    for idx, shell in enumerate(_shells()):
        with tempfile.TemporaryDirectory(prefix=f"baseos-sess-lock-{idx}-") as td:
            tmp = Path(td)
            state = tmp / "state"
            run = tmp / "run"
            state.mkdir()
            run.mkdir()
            (state / "baseos-volume").write_text("50\n", encoding="utf-8")
            master = tmp / "alsa.conf"
            master.write_text("", encoding="utf-8")

            # Mock aplay blocks on gate file for caller 1 and records the lock's pid file while holding it.
            hold_gate = tmp / "hold-gate"
            hold_gate.write_text("hold", encoding="utf-8")
            entered_flag = tmp / "entered"
            pid_capture = tmp / "lock-pid-capture.txt"
            order_log = tmp / "order.log"

            fake_aplay = tmp / "aplay"
            make_exec(fake_aplay, "#!/bin/sh\nexit 0\n")
            fake_amixer = tmp / "amixer"
            make_exec(
                fake_amixer,
                f"""#!/bin/sh
case "$*" in
  *" cget "*) exit 0 ;;
esac
tag=${{TEST_CALLER_TAG:-unknown}}
echo "ENTER:$tag" >>"{order_log}"
if [ "$tag" = "first" ]; then
  if [ -r "{state}/baseos-volume.lock.d/pid" ]; then
    cat "{state}/baseos-volume.lock.d/pid" >"{pid_capture}"
  fi
  : >"{entered_flag}"
  while [ -e "{hold_gate}" ]; do
    sleep 0.05
  done
fi
echo "LEAVE:$tag" >>"{order_log}"
exit 0
""",
            )

            base_env = dict(
                os.environ,
                BASEOS_STATE=str(state),
                BASEOS_FLOCK=str(tmp / "no-such-flock"),
                BASEOS_APLAY=str(fake_aplay),
                BASEOS_AMIXER=str(fake_amixer),
            )

            # 1. Start an outer shell that writes its own PID synchronously, launches baseos_sync_session_softvol
            #    in the background, and EXITS immediately.
            parent_pid_file = tmp / "outer-pid.txt"
            outer = subprocess.run(
                [
                    *shell,
                    "-c",
                    f'. "{session_sh}" && printf "%s\\n" "$$" >"{parent_pid_file}"; '
                    f'baseos_sync_session_softvol hdmi "{master}" "{run}" >/dev/null 2>&1 &',
                ],
                env=dict(base_env, TEST_CALLER_TAG="first"),
                timeout=10,
                check=True,
            )
            assert outer.returncode == 0
            dead_parent_pid = int(parent_pid_file.read_text(encoding="utf-8").strip())

            # Wait until the background subshell holds the lock and enters mock amixer.
            try:
                for _ in range(100):
                    if entered_flag.exists():
                        break
                    time.sleep(0.05)
                assert entered_flag.exists(), (shell, "first caller never entered lock")

                # Confirm the outer shell is really dead while the subshell lock holder is still alive!
                for _ in range(40):
                    try:
                        os.kill(dead_parent_pid, 0)
                        time.sleep(0.02)
                    except ProcessLookupError:
                        break
                lock_pid = int(pid_capture.read_text(encoding="utf-8").strip())
                assert lock_pid != dead_parent_pid, (
                    shell,
                    f"lock/pid recorded parent shell $$ ({dead_parent_pid}) instead of real subshell PID!",
                )
                os.kill(lock_pid, 0)  # Must still be alive!

                # 2. Launch second caller while parent is DEAD and first subshell STILL holds the lock.
                #    Second caller MUST block (never falsely reclaim the live subshell's lock!).
                with spawn_group(
                    [*shell, "-c", f'. "{session_sh}" && baseos_sync_session_softvol hdmi "{master}" "{run}"'],
                    env=dict(base_env, TEST_CALLER_TAG="second"),
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    text=True,
                ) as second:
                    time.sleep(0.4)
                    assert second.poll() is None, (shell, "second caller falsely reclaimed live subshell lock!")
                    assert "ENTER:second" not in order_log.read_text(encoding="utf-8"), (shell, order_log.read_text(encoding="utf-8"))
                    # Release caller 1; caller 2 must then proceed cleanly.
                    hold_gate.unlink()
                    out2, err2 = second.communicate(timeout=10)
                    assert second.returncode == 0, (shell, out2, err2)
                hold_gate.unlink(missing_ok=True)
            finally:
                hold_gate.unlink(missing_ok=True)
                # Ensure background holder has exited before TemporaryDirectory cleanup.
                if pid_capture.is_file():
                    try:
                        bg_pid = int(pid_capture.read_text(encoding="utf-8").strip())
                        for _ in range(60):
                            try:
                                os.kill(bg_pid, 0)
                                time.sleep(0.05)
                            except ProcessLookupError:
                                break
                    except ValueError:
                        pass

            events = order_log.read_text(encoding="utf-8").splitlines()
            assert events == ["ENTER:first", "LEAVE:first", "ENTER:second", "LEAVE:second"], (shell, events)
            assert not (state / "baseos-volume.lock.d").exists(), "lock dir must be released cleanly"

            # 3. Atomic stale-lock reclaim when lock owner PID is genuinely dead.
            stale_dir = state / "baseos-volume.lock.d"
            stale_dir.mkdir()
            (stale_dir / "pid").write_text("999999\n", encoding="utf-8")
            (stale_dir / "owner").write_text("999999-0-dead\n", encoding="utf-8")
            r_rec = subprocess.run(
                [*shell, "-c", f'. "{session_sh}" && baseos_sync_session_softvol hdmi "{master}" "{run}"'],
                env=dict(base_env, TEST_CALLER_TAG="reclaim"),
                capture_output=True,
                text=True,
                timeout=10,
            )
            assert r_rec.returncode == 0, (shell, r_rec.stderr)
            assert not stale_dir.exists(), "stale lock must be atomically reclaimed and cleaned up"
            assert not list(state.glob("baseos-volume.lock.d.*")), list(state.glob("baseos-volume.lock.d.*"))


def test_portmaster_run_unversioned_so_aliases_on_run_tmpfs() -> None:
    """`deploy/baseos/portmaster-run.sh` stages unversioned `.so` symlinks on `/run` tmpfs
    (visible inside the `portmaster-exec` chroot) right after `$app/portmaster/lib` on
    `LD_LIBRARY_PATH` so engines calling `dlopen("libSDL2.so")`, `dlopen("libopenal.so")`,
    or `dlopen("libasound.so")` work even though the SD card is FAT32/exFAT, and removes
    the temporary alias directory cleanly on exit."""
    pm_run = str(DEPLOY / "portmaster-run.sh")
    py_bin = sys.executable

    for syn in (["dash", "-n"], ["busybox", "ash", "-n"]):
        if shutil.which(syn[0]):
            subprocess.run([*syn, pm_run], check=True, timeout=10)

    bundled_libs = [
        "libSDL2-2.0.so.0",
        "libSDL2_image-2.0.so.0",
        "libSDL2_mixer-2.0.so.0",
        "libSDL2_ttf-2.0.so.0",
        "libSDL2_gfx-1.0.so.0",
        "libSDL2_net-2.0.so.0",
        "libopenal.so.1",
        "libvorbis.so.0",
        "libvorbisfile.so.3",
        "libogg.so.0",
        "libffi.so.7",
    ]
    expected_aliases = {
        "libSDL2.so": "libSDL2-2.0.so.0",
        "libSDL2-2.0.so": "libSDL2-2.0.so.0",
        "libSDL2_image.so": "libSDL2_image-2.0.so.0",
        "libSDL2_image-2.0.so": "libSDL2_image-2.0.so.0",
        "libSDL2_mixer.so": "libSDL2_mixer-2.0.so.0",
        "libSDL2_mixer-2.0.so": "libSDL2_mixer-2.0.so.0",
        "libSDL2_ttf.so": "libSDL2_ttf-2.0.so.0",
        "libSDL2_ttf-2.0.so": "libSDL2_ttf-2.0.so.0",
        "libSDL2_gfx.so": "libSDL2_gfx-1.0.so.0",
        "libSDL2_gfx-1.0.so": "libSDL2_gfx-1.0.so.0",
        "libSDL2_net.so": "libSDL2_net-2.0.so.0",
        "libSDL2_net-2.0.so": "libSDL2_net-2.0.so.0",
        "libopenal.so": "libopenal.so.1",
        "libvorbis.so": "libvorbis.so.0",
        "libvorbisfile.so": "libvorbisfile.so.3",
        "libogg.so": "libogg.so.0",
        "libffi.so": "libffi.so.7",
    }

    for idx, shell in enumerate(_shells()):
        with tempfile.TemporaryDirectory(prefix=f"baseos-pm-so-{idx}-") as td:
            tmp = Path(td)
            app_dir = tmp / "app"
            pm_lib = app_dir / "portmaster" / "lib"
            (app_dir / "bin").mkdir(parents=True)
            pm_lib.mkdir(parents=True)
            shutil.copy2(DEPLOY / "portmaster" / "device-env.sh", app_dir / "portmaster" / "device-env.sh")
            shutil.copy2(DEPLOY / "portmaster" / "asound.conf", app_dir / "portmaster" / "asound.conf")
            shutil.copy2(DEPLOY / "portmaster" / "session-asound.sh", app_dir / "portmaster" / "session-asound.sh")
            for lib_name in bundled_libs:
                (pm_lib / lib_name).write_bytes(b"\x7fELFmock")

            sys_root = tmp / "sysroot"
            asound_multiarch = sys_root / "usr" / "lib" / "aarch64-linux-gnu" / "libasound.so.2"
            asound_multiarch.parent.mkdir(parents=True)
            asound_multiarch.write_bytes(b"\x7fELFasound-ma")

            alias_root = tmp / "run-aliases"
            alias_root.mkdir()
            run_dir = tmp / "run"
            run_dir.mkdir()
            runtime_dir = tmp / "runtime"
            (runtime_dir / "lib").mkdir(parents=True)
            state_dir = tmp / "state"
            state_dir.mkdir()
            cards = tmp / "cards"
            cards.write_text(" 0 [audiocodec ]: audiocodec\n", encoding="utf-8")
            fake_amixer = tmp / "amixer"
            make_exec(fake_amixer, "#!/bin/sh\nexit 0\n")
            make_exec(app_dir / "bin" / "pocket-fb", "#!/bin/sh\nexit 0\n")

            probe_json = tmp / "probe.json"
            probe_py = tmp / "probe.py"
            probe_py.write_text(
                f"""import json, os, sys
ld = os.environ.get("LD_LIBRARY_PATH", "").split(":")
alias_dir = ld[1] if len(ld) > 1 else ""
links = {{}}
all_valid = True
if alias_dir and os.path.isdir(alias_dir):
    for name in sorted(os.listdir(alias_dir)):
        full = os.path.join(alias_dir, name)
        if os.path.islink(full):
            links[name] = os.readlink(full)
            if not os.path.isfile(full):
                all_valid = False
        else:
            all_valid = False
with open({str(probe_json)!r}, "w", encoding="utf-8") as fh:
    json.dump({{"ld": ld, "alias_dir": alias_dir, "links": links, "all_valid": all_valid}}, fh)
sys.exit(int(os.environ.get("MOCK_PM_RC", "0")))
""",
                encoding="utf-8",
            )
            make_exec(
                app_dir / "bin" / "portmaster-exec",
                f'#!/bin/sh\nexec env -u PYTHONHOME "{py_bin}" -I "{probe_py}" "$@"\n',
            )

            launcher = tmp / "Apotris.sh"
            launcher.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            env = dict(
                os.environ,
                BRICK_APP=str(app_dir),
                BRICK_RUN=str(run_dir),
                BRICK_PORTMASTER_HOME=str(tmp / "PortMaster"),
                BRICK_PORTMASTER_RUNTIME=str(runtime_dir),
                HOME=str(tmp / "home"),
                SWAYSOCK="",
                POCKETUI_DEVICE="rg35xx-sp",
                BASEOS_PM_ALIAS_ROOT=str(alias_root),
                BASEOS_PM_SYS_ROOT=str(sys_root),
                BASEOS_SYS_SOUND=str(tmp / "no-usb-sys"),
                BASEOS_PROC_ASOUND=str(tmp / "no-usb-proc"),
                BASEOS_AMIXER=str(fake_amixer),
                BASEOS_ASOUND_CARDS=str(cards),
                BASEOS_STATE=str(state_dir),
            )

            # 1. Normal exit: aliases created right after $app/portmaster/lib and cleaned up on exit.
            r = subprocess.run([*shell, pm_run, str(launcher)], env=env, capture_output=True, text=True, timeout=15)
            assert r.returncode == 0, (shell, r.stderr)
            info = json.loads(probe_json.read_text(encoding="utf-8"))
            assert info["ld"][0] == str(pm_lib), (shell, info["ld"])
            assert info["alias_dir"].startswith(str(alias_root) + "/pocket-ui-pm-libs-"), (shell, info["ld"])
            assert info["ld"][2] == str(runtime_dir / "lib"), (shell, info["ld"])
            assert info["all_valid"], (shell, info)
            for alias_name, target_name in expected_aliases.items():
                assert info["links"].get(alias_name) == str(pm_lib / target_name), (shell, alias_name, info["links"])
            assert info["links"].get("libasound.so") == str(asound_multiarch), (shell, info["links"])
            assert not Path(info["alias_dir"]).exists(), (shell, "alias dir leaked after normal exit")
            assert list(alias_root.iterdir()) == [], (shell, list(alias_root.iterdir()))

            # 2. Fallback to /usr/lib/libasound.so.2 + cleanup even when the port exits non-zero.
            asound_multiarch.unlink()
            asound_fallback = sys_root / "usr" / "lib" / "libasound.so.2"
            asound_fallback.write_bytes(b"\x7fELFasound-usr")
            r2 = subprocess.run(
                [*shell, pm_run, str(launcher)],
                env=dict(env, MOCK_PM_RC="42"),
                capture_output=True,
                text=True,
                timeout=15,
            )
            assert r2.returncode == 42, (shell, r2.returncode, r2.stderr)
            info2 = json.loads(probe_json.read_text(encoding="utf-8"))
            assert info2["links"].get("libasound.so") == str(asound_fallback), (shell, info2["links"])
            assert not Path(info2["alias_dir"]).exists(), (shell, "alias dir leaked after non-zero exit")
            assert list(alias_root.iterdir()) == [], (shell, list(alias_root.iterdir()))


def test_marker_files_without_trailing_newline() -> None:
    """volume (saved_pct_valid) and brick-bluetooth (owned) accept marker/pid files with or without a trailing newline."""
    vol = str(DEPLOY / "hwroot" / "usr" / "bin" / "volume")
    for shell in _shells():
        # 1. volume restore keeps a valid baseos-volume file written without a trailing newline intact.
        with tempfile.TemporaryDirectory(prefix="baseos-vol-nonl-") as td:
            tmp = Path(td)
            state, run, sound = tmp / "state", tmp / "run", tmp / "sound"
            state.mkdir(); run.mkdir(); (sound / "card0").mkdir(parents=True)
            (sound / "card0" / "id").write_text("audiocodec\n", encoding="utf-8")
            cards = tmp / "cards"
            cards.write_text(" 0 [audiocodec ]: audiocodec\n", encoding="utf-8")
            amixer = tmp / "amixer"
            make_exec(amixer, "#!/bin/sh\nexit 0\n")
            env = dict(
                os.environ,
                BASEOS_STATE=str(state),
                BASEOS_RUN=str(run),
                BASEOS_SYS_SOUND=str(sound),
                BASEOS_ASOUND_CARDS=str(cards),
                BASEOS_PROC_ASOUND=str(tmp / "proc-asound"),
                BASEOS_AMIXER=str(amixer),
            )
            vf = state / "baseos-volume"
            vf.write_bytes(b"42")
            before_ino = vf.stat().st_ino
            r = subprocess.run([*shell, vol, "restore"], env=env, capture_output=True, text=True, timeout=15)
            assert r.returncode == 0, (shell, r.stderr)
            assert vf.read_bytes() == b"42" and vf.stat().st_ino == before_ino, (
                shell,
                "saved_pct_valid rejected valid baseos-volume without trailing newline",
                vf.read_bytes(),
            )
            vf.write_bytes(b"101")
            r_bad = subprocess.run([*shell, vol, "restore"], env=env, capture_output=True, text=True, timeout=15)
            assert r_bad.returncode == 0, (shell, r_bad.stderr)
            assert vf.read_bytes() == b"100\n", (shell, "out-of-range volume without newline must still be clamped", vf.read_bytes())

        # 2. brick-bluetooth owned() accepts pid files written without a trailing newline (and still rejects dead pids).
        with tempfile.TemporaryDirectory(prefix="baseos-bt-nonl-") as td:
            tmp = Path(td)
            svc, env = _bluetooth_service(tmp, shell)
            bt_dir = tmp / "run" / "bluetooth"
            try:
                assert subprocess.run([*shell, str(svc), "start"], env=env, timeout=20).returncode == 0, shell
                assert subprocess.run([*shell, str(svc), "status"], env=env, timeout=10).returncode == 0, shell
                for name in ("service.pid", "agent.pid", "daemon.pid"):
                    pf = bt_dir / name
                    if pf.exists():
                        pf.write_bytes(pf.read_text(encoding="utf-8").strip().encode("ascii"))
                assert subprocess.run([*shell, str(svc), "status"], env=env, timeout=10).returncode == 0, (
                    shell,
                    "owned() rejected valid pid files without trailing newline",
                )
                with _file_says(bt_dir / "service.pid", b"999999"):
                    assert subprocess.run([*shell, str(svc), "status"], env=env, timeout=10).returncode != 0, (
                        shell,
                        "owned() must still reject a dead pid without trailing newline",
                    )
            finally:
                _stop_and_end(lambda: subprocess.run([*shell, str(svc), "stop"], env=env, timeout=20), str(tmp))


def test_ensure_rom_dirs_from_es_systems() -> None:
    """BaseOS creates missing per-system folders from es_systems.cfg on the active games card (TF1 or TF2) after
    required mounts, skips invalid paths, leaves existing ROMs untouched, makes zero Roms mkdir calls once populated
    (verified under both /bin/sh and BusyBox ash), and never lets a nearly full or read-only Roms tree block startup."""
    tree = ET.parse(DEPLOY / "es_systems.cfg")
    expected = []
    for node in tree.findall("./system/path"):
        raw = (node.text or "").strip()
        if raw.startswith("/storage/roms/"):
            name = raw[len("/storage/roms/"):]
            if name and name not in expected:
                expected.append(name)
    for sample in ("gb", "gba", "snes", "psx", "n64", "psp", "dreamcast", "nds", "megadrive", "ports"):
        assert sample in expected, f"missing {sample} in deploy/baseos/es_systems.cfg"

    def write_bind_mount(script_path: Path, real_mount: Path, binds_file: Path) -> None:
        make_exec(
            script_path,
            f"#!{sys.executable}\n"
            "import json, os, sys\n"
            f"binds_file = {str(binds_file)!r}\n"
            f"real_mount = {str(real_mount)!r}\n"
            "args = sys.argv[1:]\n"
            "if len(args) == 3 and args[0] == '--bind':\n"
            "    with open(binds_file, 'a', encoding='utf-8') as f:\n"
            "        f.write(json.dumps([args[1], args[2]]) + '\\n')\n"
            "os.execv(real_mount, [real_mount, *args])\n",
        )

    def write_mkdir_ctrl(
        script_path: Path,
        log_path: Path,
        *,
        binds_file: "Path | None" = None,
        rom_root: "Path | None" = None,
        budget_file: "Path | None" = None,
        deny_new_under_rom_root: bool = False,
    ) -> None:
        make_exec(
            script_path,
            f"#!{sys.executable}\n"
            "import json, os, sys\n"
            f"log_path = {str(log_path)!r}\n"
            f"binds_file = {str(binds_file) if binds_file else ''!r}\n"
            f"rom_root = {os.path.normpath(str(rom_root)) if rom_root else ''!r}\n"
            f"budget_file = {str(budget_file) if budget_file else ''!r}\n"
            f"deny_new = {deny_new_under_rom_root!r}\n"
            "args = sys.argv[1:]\n"
            "parents = False\n"
            "dirs = []\n"
            "i = 0\n"
            "while i < len(args):\n"
            "    a = args[i]\n"
            "    if a == '--':\n"
            "        dirs.extend(args[i + 1:])\n"
            "        break\n"
            "    if a.startswith('-') and a != '-':\n"
            "        if a == '-m':\n"
            "            i += 2\n"
            "            continue\n"
            "        if 'p' in a[1:] and not a.startswith('-m'):\n"
            "            parents = True\n"
            "        i += 1\n"
            "        continue\n"
            "    dirs.extend(args[i:])\n"
            "    break\n"
            "with open(log_path, 'a', encoding='utf-8') as f:\n"
            "    f.write(json.dumps({'argv': args, 'dirs': dirs}) + '\\n')\n"
            "binds = []\n"
            "if binds_file and os.path.exists(binds_file):\n"
            "    with open(binds_file, 'r', encoding='utf-8') as f:\n"
            "        for line in f:\n"
            "            line = line.strip()\n"
            "            if line:\n"
            "                s, d = json.loads(line)\n"
            "                binds.append((os.path.normpath(s), os.path.normpath(d)))\n"
            "    binds.sort(key=lambda pair: len(pair[1]), reverse=True)\n"
            "budget = None\n"
            "if budget_file:\n"
            "    with open(budget_file, 'r', encoding='utf-8') as f:\n"
            "        budget = int(f.read().strip())\n"
            "def resolve_rom_backing(path):\n"
            "    if not rom_root:\n"
            "        return None\n"
            "    norm = os.path.normpath(path)\n"
            "    for src, dst in binds:\n"
            "        if src == rom_root and (norm == dst or norm.startswith(dst + os.sep)):\n"
            "            rel = os.path.relpath(norm, dst)\n"
            "            return src if rel == '.' else os.path.join(src, rel)\n"
            "    if norm == rom_root or norm.startswith(rom_root + os.sep):\n"
            "        return norm\n"
            "    return None\n"
            "rc = 0\n"
            "for d in dirs:\n"
            "    norm = os.path.normpath(d)\n"
            "    backing = resolve_rom_backing(norm)\n"
            "    if backing is None:\n"
            "        try:\n"
            "            os.makedirs(d, exist_ok=True) if parents else os.mkdir(d)\n"
            "        except OSError as exc:\n"
            "            sys.stderr.write(f'mkdir: cannot create directory {d!r}: {exc.strerror}\\n')\n"
            "            rc = 1\n"
            "        continue\n"
            "    if backing == rom_root:\n"
            "        if not os.path.isdir(backing):\n"
            "            os.makedirs(backing, exist_ok=True)\n"
            "        if norm != backing:\n"
            "            os.makedirs(d, exist_ok=True)\n"
            "        continue\n"
            "    rel = os.path.relpath(backing, rom_root)\n"
            "    cur = rom_root\n"
            "    ok = True\n"
            "    for part in rel.split(os.sep):\n"
            "        cur = os.path.join(cur, part)\n"
            "        if os.path.isdir(cur):\n"
            "            continue\n"
            "        if deny_new:\n"
            "            sys.stderr.write(f'mkdir: cannot create directory {d!r}: Read-only file system\\n')\n"
            "            rc = 1\n"
            "            ok = False\n"
            "            break\n"
            "        if budget is not None:\n"
            "            if budget <= 0:\n"
            "                sys.stderr.write(f'mkdir: cannot create directory {d!r}: No space left on device\\n')\n"
            "                rc = 1\n"
            "                ok = False\n"
            "                break\n"
            "            budget -= 1\n"
            "        os.makedirs(cur, exist_ok=True)\n"
            "    if ok and norm != backing:\n"
            "        os.makedirs(d, exist_ok=True)\n"
            "if budget is not None:\n"
            "    with open(budget_file, 'w', encoding='utf-8') as f:\n"
            "        f.write(f'{budget}\\n')\n"
            "sys.exit(rc)\n",
        )

    def logged_dirs(log_path: Path) -> list[str]:
        out: list[str] = []
        for line in log_path.read_text(encoding="utf-8").splitlines():
            out.extend(json.loads(line)["dirs"])
        return out

    # 1. Fresh 1-card TF1 setup creates every system folder under $CARD/Roms (spy positive control);
    #    second boot is idempotent with zero console mkdir calls under both /bin/sh and BusyBox ash.
    with tempfile.TemporaryDirectory(prefix="baseos-romdirs-tf1-") as td:
        tmp = Path(td)
        card, mock_bin, rootfs, app = setup_mock_card(tmp)
        try:
            shutil.copy2(DEPLOY / "es_systems.cfg", app / "es_systems.cfg")
            assert not (card / "Roms").exists()
            spy_log1 = tmp / "mkdir-fresh.log"
            spy_mkdir1 = tmp / "spy-mkdir-fresh"
            write_mkdir_ctrl(spy_mkdir1, spy_log1)
            env = card_env(tmp, mock_bin, rootfs, "rg35xxplus", "tf1-fresh", BASEOS_MKDIR=str(spy_mkdir1))
            assert boot(card, env).returncode == 0
            for name in expected:
                assert (card / "Roms" / name).is_dir(), f"missing TF1 Roms/{name}"
            assert (card / "Roms" / "bios").is_dir()
            assert spy_log1.exists(), "mkdir spy log missing on fresh boot (positive control failed)"
            fresh_dirs = set(logged_dirs(spy_log1))
            expected_paths = {f"{card}/Roms/{name}" for name in expected}
            assert expected_paths <= fresh_dirs, (
                f"mkdir spy missed console folder calls: {sorted(expected_paths - fresh_dirs)[:5]}"
            )

            rom = card / "Roms" / "gba" / "Test.gba"
            rom.write_bytes(b"existing-rom")
            os.utime(rom, (1_500_000_000, 1_500_000_000))
            spy_log2 = tmp / "mkdir-warm.log"
            spy_mkdir2 = tmp / "spy-mkdir-warm"
            write_mkdir_ctrl(spy_mkdir2, spy_log2)
            env2 = card_env(tmp, mock_bin, rootfs, "rg35xxplus", "tf1-second", BASEOS_MKDIR=str(spy_mkdir2))
            assert boot(card, env2).returncode == 0
            assert rom.read_bytes() == b"existing-rom"
            assert rom.stat().st_mtime == 1_500_000_000
            assert spy_log2.exists(), "mkdir spy log missing on warm boot (positive control failed)"
            warm_dirs = logged_dirs(spy_log2)
            assert warm_dirs, "mkdir spy log recorded zero calls on warm boot (expected view mkdirs)"
            rom_calls = [d for d in warm_dirs if os.path.normpath(d) in expected_paths]
            assert not rom_calls, f"unexpected mkdir calls for populated Roms/: {rom_calls}"
        finally:
            rootfs.chmod(0o755)

    # 2. Fresh 2-card TF2 setup creates console folders under $TF2/Roms only, never duplicating them on TF1.
    with tempfile.TemporaryDirectory(prefix="baseos-romdirs-tf2-") as td:
        tmp = Path(td)
        card, mock_bin, rootfs, app = setup_mock_card(tmp)
        try:
            shutil.copy2(DEPLOY / "es_systems.cfg", app / "es_systems.cfg")
            games = tmp / "games-card"
            games.mkdir()
            mark_file = tmp / "tf2-mark"
            mark_file.write_text(f"{games}\n", encoding="utf-8")
            env = card_env(tmp, mock_bin, rootfs, "rg40xxv", "tf2-fresh", BASEOS_TF2_FILE=str(mark_file))
            assert boot(card, env).returncode == 0
            for name in expected:
                assert (games / "Roms" / name).is_dir(), f"missing TF2 Roms/{name}"
                assert not (card / "Roms" / name).exists(), f"TF1 must not receive Roms/{name} when TF2 is active"
            assert (card / "Roms" / "bios").is_dir()
        finally:
            rootfs.chmod(0o755)

    # 3. Malformed/unsafe paths are ignored (including duplicates and no trailing newline);
    #    refused optional folder creation on a realistic bound Roms tree still boots (even as root).
    with tempfile.TemporaryDirectory(prefix="baseos-romdirs-guard-") as td:
        tmp = Path(td)
        card, mock_bin, rootfs, app = setup_mock_card(tmp)
        try:
            (app / "es_systems.cfg").write_text(
                "<systemList>\n"
                "  <system><path>/storage/roms/../escape</path></system>\n"
                "  <system><path>/storage/roms/nested/sub</path></system>\n"
                "  <system><path>/storage/roms/has space</path></system>\n"
                "  <system><path>/storage/roms/tab\tname</path></system>\n"
                "  <system><path>/storage/roms/-flag</path></system>\n"
                "  <system><path>/storage/roms/..</path></system>\n"
                "  <system><path>/storage/roms/.</path></system>\n"
                "  <system><path>/storage/roms/a..b</path></system>\n"
                "  <system><path>/storage/roms/gb</path></system>\n"
                "  <system><path>/storage/roms/gb</path></system>\n"
                "  <system><path>/storage/roms/custom-sys</path></system>",
                encoding="utf-8",
            )
            env = card_env(tmp, mock_bin, rootfs, "rg35xxplus", "guard")
            assert boot(card, env).returncode == 0
            assert (card / "Roms" / "gb").is_dir()
            assert (card / "Roms" / "custom-sys").is_dir()
            assert not (card / "escape").exists()
            for bad in ("nested", "has space", "tab\tname", "-flag", "a..b"):
                assert not (card / "Roms" / bad).exists(), f"unsafe folder created: {bad!r}"

            # A real read-only ROM tree already has required targets (bios, savestates).
            (card / "Roms" / "bios").mkdir(parents=True, exist_ok=True)
            (card / "Roms" / "savestates").mkdir(parents=True, exist_ok=True)
            (app / "es_systems.cfg").write_text(
                "<systemList><system><path>/storage/roms/custom-ro</path></system></systemList>\n",
                encoding="utf-8",
            )
            binds_file = tmp / "ro-binds.jsonl"
            ro_mount = tmp / "ro-mount"
            write_bind_mount(ro_mount, mock_bin / "mount", binds_file)
            ro_spy_log = tmp / "ro-mkdir.log"
            ro_mkdir = tmp / "ro-mkdir"
            write_mkdir_ctrl(
                ro_mkdir,
                ro_spy_log,
                binds_file=binds_file,
                rom_root=card / "Roms",
                deny_new_under_rom_root=True,
            )
            env_ro = card_env(
                tmp,
                mock_bin,
                rootfs,
                "rg35xxplus",
                "ro",
                BASEOS_MOUNT=str(ro_mount),
                BASEOS_MKDIR=str(ro_mkdir),
            )
            assert boot(card, env_ro).returncode == 0
            ro_binds = [json.loads(l) for l in binds_file.read_text(encoding="utf-8").splitlines()]
            assert [f"{card}/Roms", f"{env_ro['BASEOS_RUN']}/view/storage/roms"] in ro_binds, ro_binds
            assert ro_spy_log.exists() and f"{card}/Roms/custom-ro" in logged_dirs(ro_spy_log)
            assert not (card / "Roms" / "custom-ro").exists()
            assert "could not create all ROM system folders" in boot_log(card)
            lines_ro = mock_lines(env_ro)
            assert f"MOUNT --bind {card}/Saves/savestates {env_ro['BASEOS_RUN']}/view/storage/roms/savestates" in lines_ro
            assert any(l.startswith("UI_RAN") for l in lines_ro)
        finally:
            rootfs.chmod(0o755)

    # 4. Nearly full TF2 card sharing one tight directory budget between $GAMES/Roms and its bound view target:
    #    budget=2 lets the required savestates mountpoint succeed before optional console folders hit ENOSPC;
    #    budget=0 still stops startup via fail_hold because savestates cannot be created.
    with tempfile.TemporaryDirectory(prefix="baseos-romdirs-budget-") as td:
        tmp = Path(td)
        card, mock_bin, rootfs, app = setup_mock_card(tmp)
        try:
            shutil.copy2(DEPLOY / "es_systems.cfg", app / "es_systems.cfg")
            games = tmp / "games-tight"
            (games / "Roms").mkdir(parents=True)
            (games / "Saves" / "savestates").mkdir(parents=True)
            assert not (games / "Roms" / "savestates").exists()
            mark_file = tmp / "tf2-tight"
            mark_file.write_text(f"{games}\n", encoding="utf-8")

            binds_tight = tmp / "tight-binds.jsonl"
            mount_tight = tmp / "tight-mount"
            write_bind_mount(mount_tight, mock_bin / "mount", binds_tight)
            budget_tight = tmp / "budget-2.txt"
            budget_tight.write_text("2\n", encoding="utf-8")
            log_tight = tmp / "tight-mkdir.log"
            mkdir_tight = tmp / "tight-mkdir"
            write_mkdir_ctrl(
                mkdir_tight,
                log_tight,
                binds_file=binds_tight,
                rom_root=games / "Roms",
                budget_file=budget_tight,
            )
            env_tight = card_env(
                tmp,
                mock_bin,
                rootfs,
                "rg40xxv",
                "tf2-tight",
                BASEOS_TF2_FILE=str(mark_file),
                BASEOS_MOUNT=str(mount_tight),
                BASEOS_MKDIR=str(mkdir_tight),
            )
            res_tight = boot(card, env_tight)
            assert res_tight.returncode == 0, (res_tight.returncode, boot_log(card)[-1200:])
            assert (games / "Roms" / "savestates").is_dir(), "required savestates mountpoint was starved"
            tight_lines = mock_lines(env_tight)
            assert (
                f"MOUNT --bind {games}/Saves/savestates {env_tight['BASEOS_RUN']}/view/storage/roms/savestates"
                in tight_lines
            ), tight_lines
            assert "could not create all ROM system folders" in boot_log(card)
            assert any(l.startswith("UI_RAN") for l in tight_lines), tight_lines
            assert int(budget_tight.read_text(encoding="utf-8").strip()) == 0
            created_sys = [p.name for p in (games / "Roms").iterdir() if p.is_dir() and p.name != "savestates"]
            assert len(created_sys) == 1, f"expected 1 optional folder after savestates used 1 of 2 slots: {created_sys}"

            # Safety guard preserved: when zero slots remain for savestates, startup stops with fail_hold.
            games0 = tmp / "games-zero"
            (games0 / "Roms").mkdir(parents=True)
            (games0 / "Saves" / "savestates").mkdir(parents=True)
            mark_file0 = tmp / "tf2-zero"
            mark_file0.write_text(f"{games0}\n", encoding="utf-8")
            binds_zero = tmp / "zero-binds.jsonl"
            mount_zero = tmp / "zero-mount"
            write_bind_mount(mount_zero, mock_bin / "mount", binds_zero)
            budget_zero = tmp / "budget-0.txt"
            budget_zero.write_text("0\n", encoding="utf-8")
            log_zero = tmp / "zero-mkdir.log"
            mkdir_zero = tmp / "zero-mkdir"
            write_mkdir_ctrl(
                mkdir_zero,
                log_zero,
                binds_file=binds_zero,
                rom_root=games0 / "Roms",
                budget_file=budget_zero,
            )
            env_zero = card_env(
                tmp,
                mock_bin,
                rootfs,
                "rg40xxv",
                "tf2-zero",
                BASEOS_TF2_FILE=str(mark_file0),
                BASEOS_MOUNT=str(mount_zero),
                BASEOS_MKDIR=str(mkdir_zero),
            )
            res_zero = boot(card, env_zero)
            assert res_zero.returncode == 3, (res_zero.returncode, boot_log(card)[-800:])
            zero_lines = mock_lines(env_zero)
            assert not any("Saves/savestates" in l for l in zero_lines if l.startswith("MOUNT ")), zero_lines
            assert not any(l.startswith("UI_RAN") for l in zero_lines), zero_lines
            assert "STOP: could not create" in boot_log(card)
        finally:
            rootfs.chmod(0o755)


def main() -> int:
    for suite in ("test-boot.py", "test-bosupd.py"):
        subprocess.run([sys.executable, "-B", DEPLOY / "image" / suite], check=True)
    if sys.argv[1:] == ["--boot"]:
        test_tf2_only_kernel_and_system_files_make_a_rocknix_card()
        return 0
    test_launcher_and_all_11_targets()
    test_volume_and_pactl_shims()
    test_silent_volume_keeps_the_dac_clock_running()
    test_suspend_and_power_shims()
    test_timedatectl_and_licences()
    test_hdmi_hotplug_and_audio_routing()
    test_zip_install_and_start_bios_seeding()
    test_gl_default_probe_escape_hatch_and_cpu_fallback()
    test_second_boot_skips_probe_and_copies_and_bluetooth_only_on_radio_boards()
    test_a_failing_step_leaves_nothing_behind()
    test_bluetooth_service_headset_sleep_and_stop()
    test_required_mounts_stop_before_the_ui_and_a_clean_restart_keeps_saves()
    test_screen_bridge_failures_are_told_apart_and_never_start_the_ui()
    test_radios_on_models_without_wifi()
    test_remote_access_and_tailscale_on_wifi_boards()
    test_tf2_games_card_keeps_pocket_ui_on_tf1()
    test_ensure_rom_dirs_from_es_systems()
    test_tf2_only_kernel_and_system_files_make_a_rocknix_card()
    test_ota_boot_chain_rollback_known_good_and_restart()
    test_syncthing_grim_mdns_and_sp_wifi_recovery()
    test_beta6_lid_rocknix_tf2_portmaster_and_extra_cores()
    test_p0_ntp_sync_now_is_one_bounded_ask()
    test_p0_suspend_lock_survives_sigkill_and_old_wakes_stand_down()
    test_suspend_killed_on_its_way_down_is_recovered()
    test_recovery_brings_the_screen_back_while_the_card_hangs()
    test_recovery_leaves_a_suspend_at_work_alone()
    test_no_note_no_teardown()
    test_radios_are_never_lost_between_two_sleeps()
    test_power_off_and_a_bluetooth_start_never_overlap()
    test_power_off_stops_radios_still_coming_back_from_sleep()
    test_bluetooth_goes_down_fast_and_a_start_right_after_waits_for_it()
    test_start_keeps_when_the_boot_before_last_wrote()
    test_forced_power_off_leaves_a_line_and_never_waits_for_it()
    test_p0_bluetooth_attach_mark_and_lock()
    test_p0_nmcli_columns_saved_networks_fail_answers_and_lease()
    test_p0_wifi_off_holds_after_a_late_radio()
    test_p0_update_restart_before_screen_change_and_syncthing_stops()
    test_beta7_panel_refresh_reset_nets()
    test_beta7_usb_audio_volume_pactl_and_session_asound()
    test_beta7_native_pico8_wrapper_and_dreamcast_nodosumi()
    test_hardening_volume_flock_usb_fallback_alsa_priority_pico8_staging_and_panel_guards()
    test_portmaster_runtime_python_prepends_assets_lib()
    test_portmaster_download_curl_fallback()
    test_pico8_splore_wget_shim_translates_https_flags_safely()
    test_session_asound_lock_uses_subshell_pid_and_atomic_stale_reclaim()
    test_portmaster_run_unversioned_so_aliases_on_run_tmpfs()
    test_marker_files_without_trailing_newline()
    # The same start and HDMI tests once more under BusyBox ash, the shell BaseOS runs them with.
    global ASH
    if shutil.which("busybox"):
        ASH = True
        test_hdmi_hotplug_and_audio_routing()
        test_start_keeps_when_the_boot_before_last_wrote()
        test_gl_default_probe_escape_hatch_and_cpu_fallback()
        test_second_boot_skips_probe_and_copies_and_bluetooth_only_on_radio_boards()
        test_required_mounts_stop_before_the_ui_and_a_clean_restart_keeps_saves()
        test_screen_bridge_failures_are_told_apart_and_never_start_the_ui()
        test_radios_on_models_without_wifi()
        test_remote_access_and_tailscale_on_wifi_boards()
        test_tf2_games_card_keeps_pocket_ui_on_tf1()
        test_ensure_rom_dirs_from_es_systems()
        test_ota_boot_chain_rollback_known_good_and_restart()
        test_beta6_lid_rocknix_tf2_portmaster_and_extra_cores()
        test_p0_update_restart_before_screen_change_and_syncthing_stops()
        test_beta7_panel_refresh_reset_nets()
        test_hardening_volume_flock_usb_fallback_alsa_priority_pico8_staging_and_panel_guards()
        test_portmaster_runtime_python_prepends_assets_lib()
        test_portmaster_download_curl_fallback()
        test_pico8_splore_wget_shim_translates_https_flags_safely()
        test_session_asound_lock_uses_subshell_pid_and_atomic_stale_reclaim()
        test_portmaster_run_unversioned_so_aliases_on_run_tmpfs()
        print("test-baseos.py: start and HDMI tests passed again under BusyBox ash")
    else:
        print("test-baseos.py: no busybox on this computer, ash pass skipped")
    print("test-baseos.py: ALL CHECKS PASSED (11 targets, unshare/chroot, .asoundrc, volume/pactl, suspend/poweroff, timedatectl, HDMI/ahubhdmi, ZIP BIOS seeding, licences, Mali GL default + escape hatch + CPU fallback, mount guards, bridge failures, radio-less models, Bluetooth service + card log, volume curve, Remote access + Tailscale, TF2 games card, OTA boot chain)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
