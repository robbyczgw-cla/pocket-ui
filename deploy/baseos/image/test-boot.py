"""Boot both hooks with disposable cards and no device access."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent


def script(path, body):
    path.write_text("#!/bin/sh\n" + body + "\n")
    path.chmod(0o755)


def boot(r, shell):
    for d in ("run", "usr/share/baseos", "usr/sbin", "sbin", "bin", "etc", "proc",
              "data/pocket-ui-system", "data/update", "data/boot-native-v1",
              "mnt/sdcard/System", "mnt/sdcard/pocket-ui/app"):
        (r / d).mkdir(parents=True, exist_ok=True)
    (r / "bin/sh").symlink_to(shutil.which(shell))
    share = r / "usr/share/baseos"
    sd = r / "mnt/sdcard"
    state = r / "data/pocket-ui-system"
    trial = state / "trial"
    gen = "b" * 64
    sha = "a" * 64
    marker = r / "data/boot-native-v1" / ("done-" + gen)
    marker.touch()
    payload = sd / "0-pocket-ui-system-1.7.2.1-rg35xxsp.bosupd"
    payload.touch()
    other = sd / "other.bosupd"
    other.touch()
    (sd / "pocket-ui/app/start.sh").touch()
    launcher = sd / "System/launch_frontend.sh"
    shutil.copy(HERE.parent / "System/launch_frontend.sh", launcher)
    release = r / "etc/baseos-release"
    release.write_text("BASEOS_VERSION=1.7.2.1\nBASEOS_BUILD=v1.7.2-pocket.1\nBASEOS_TARGET=rg35xxsp\n")
    note = (f"version=1.7.2.1\nbuild=v1.7.2-pocket.1\nimage-sha256={sha}\n"
            f"previous-version=1.6.0\nprevious-build=v1.6.0\nprevious-generation={gen}\n"
            f"payload={payload.name}\nboot-id=ae-10\nstarts=0\nsha256={'c' * 64}\n")
    trial.write_text(note)
    history = r / "data/update/history"
    entry = f"{sha} 1.7.2.1 v1.7.2-pocket.1\n"
    history.write_text(entry)
    log = r / "actions"
    mounts = r / "proc/mounts"
    tf1 = "/dev/mmcblk0p7 /mnt/sdcard vfat rw,noatime 0 0\n"
    mounts.write_text(tf1)
    script(share / "pocket-cards.sh", 'echo cards >>"$actions"; exit 1')
    script(r / "usr/sbin/gptslot", 'echo "$*" >>"$actions"; exit "${FAIL:-0}"')
    script(r / "sbin/reboot", 'echo reboot >>"$actions"')
    script(r / "bin/sync", 'echo sync >>"$actions"')
    script(share / "pocket-seed.sh", 'echo seed >>"$actions"; mkdir -p "$3"; touch "$3/installed"; echo installed')
    usb = r / "run/usb-storage-device"
    usb.touch()

    def run(**env):
        log.write_text("")
        subprocess.run([r / "bin/sh", HERE / "pocket-boot.sh"], check=True, timeout=15,
                       env=dict(env, PATH=f"{r}/bin:/usr/bin:/bin", POCKET_BOOT_ROOT=str(r), actions=str(log)))
        return log.read_text().splitlines()

    assert run() == []
    usb.unlink()
    # Inject a deadline at each boundary. Dash resolves timeout via PATH,
    # while ash may use its own built-in applet even with a private PATH.
    if shell == "dash":
        script(r / "bin/timeout", """
case "$*" in
  *pocket-cards.sh*) [ "$STOP" != cards ] || exit 124 ;;
  *worker*) [ "$STOP" != worker ] || exit 124 ;;
esac
exec /usr/bin/timeout "$@"
""")
        assert run(STOP="worker") == []
        assert run(STOP="cards") == ["sync"]
        trial.write_text(note)
    for bad in (note.replace("1.7.2.1", "1.7.2.2", 1), note.replace("pocket.1", "pocket.2"),
                note.replace(payload.name, "../other.bosupd"), note.replace(gen, "../bad"),
                note.replace(sha, "abc"), note + "starts=3\n"):
        trial.write_text(bad)
        assert run() == ["cards"] and trial.read_text() == bad
    trial.write_text(note)
    for skip in (sd / "System/frontend", sd / "new.pakz"):
        skip.touch()
        assert run() == ["cards"]
        skip.unlink()
    original = launcher.read_bytes()
    launcher.write_text("exec other\n")
    assert run() == ["cards"]
    launcher.write_bytes(original)
    mounts.write_text(tf1.replace("mmcblk0p7", "mmcblk1p1"))
    (share / "pocket-seed.tgz").touch()
    assert run() == ["cards"] and trial.read_text() == note
    mounts.write_text(tf1)
    # Even a failed log redirect must let all three steps run.
    (r / "run/pocket-boot.log").unlink()
    (r / "run/pocket-boot.log").mkdir()
    for n in range(1, 4):
        inode = trial.stat().st_ino
        assert run() == ["cards", "sync"] + (["seed", "sync"] if n == 1 else [])
        assert trial.stat().st_ino != inode
        assert trial.read_text() == note.replace("starts=0", f"starts={n}")
        assert marker.exists() and payload.exists()
    assert (sd / "pocket-ui-install.log").read_text() == "installed\n"
    history.write_text(entry + "d" * 64 + " 1.8.0 v1.8.0\n")
    assert run() == ["cards", "sync"]
    assert marker.exists() and payload.exists() and not (state / "rolled-back").exists()
    history.write_text(entry)
    trial.write_text(note.replace("starts=0", "starts=3"))
    assert run() == ["cards", "sync", "sync", "/dev/mmcblk0 flip", "sync", "reboot"]
    assert "starts=4\n" in trial.read_text() and (state / "rolled-back").exists()
    assert not marker.exists() and not payload.exists() and other.exists()
    history.unlink()
    assert run(FAIL="1")[-1] == "/dev/mmcblk0 flip"
    trial.unlink()
    assert run() == ["cards"]
    (r / "data/pocket-seed/installed").unlink()
    (share / "pocket-seed.tgz").unlink()
    assert run() == ["cards"]


def cards(r, shell):
    for d in ("bin", "proc", "sd", "peek/pocket-ui/app", "peek/System"):
        (r / d).mkdir(parents=True, exist_ok=True)
    (r / "bin/sh").symlink_to(shutil.which(shell))
    (r / "peek/pocket-ui/app/start.sh").touch()
    (r / "peek/System/launch_frontend.sh").write_text("exec pocket-ui/app/start.sh")
    script(r / "bin/mount", '''echo "$*" >>"$actions"
[ "$1" = --move ] || [ "$2" = "$fs" ]''')
    script(r / "bin/umount", 'echo "unmount $*" >>"$actions"')
    script(r / "bin/sleep", '''echo "sleep $1" >>"$actions"
if [ "$release" = early ] || [ "$release" = sound -a ! -e "$player" ]; then
  sed -i '/mnt\\/system/d' "$POCKET_CARDS_MOUNTS"
fi''')
    tf1, tf2 = r / "one", r / "two"
    tf2.touch()
    mounts = r / "mounts"
    log = r / "actions"
    mark = r / "mark"
    env = dict(PATH=f"{r}/bin:/usr/bin:/bin", actions=str(log), POCKET_CARDS_TEST="1")
    for key, path in dict(TF1="one", TF2="two", SD="sd", DIR="games", PEEK="peek", MARK="mark",
                          ROCKNIX_MARK="rk", PROC="proc", SLEEP="bin/sleep", MOUNTS="mounts", MOUNT="bin/mount",
                          UMOUNT="bin/umount").items():
        env["POCKET_CARDS_" + key] = str(r / path)

    def run(fs, release="", player=""):
        log.write_text("")
        result = subprocess.run([r / "bin/sh", HERE / "pocket-cards.sh"], capture_output=True, text=True,
                                env=dict(env, fs=fs, release=release, player=str(player)), timeout=8, check=True)
        actions = log.read_text()
        assert "-t auto" not in actions and "unmount -l" not in actions
        return actions, result.stdout

    primary = f"{tf1} {r}/sd vfat rw\n"
    secondary = f"{tf2} {r}/sd vfat rw\n"
    mounts.write_text(primary)
    for fs in ("ext4", "f2fs", "ntfs"):
        actions, _ = run(fs)
        assert mark.exists() == (fs != "ntfs")
        if mark.exists():
            assert mark.read_text().strip() == str(r / "games") and f"-t {fs} " in actions
    mounts.write_text(primary + f"{tf2} /other ext4 rw\n")
    assert not run("ext4")[0] and not mark.exists()
    mounts.write_text(secondary)
    sector = bytearray(512)
    sector[3:11] = b"EXFAT   "
    sector[64] = 1
    for pos in (11, 12, 35, 63, None):
        data = sector.copy()
        if pos:
            data[pos] = 2
        tf1.write_bytes(data)
        actions, _ = run("exfat")
        assert ("-t exfat" in actions) == (pos is None) == mark.exists()
    tf1.write_bytes(sector[:63])
    assert "-t exfat" not in run("exfat")[0]
    tf1.write_bytes(bytes(11) + b"\x00\x02" + bytes(499))
    busy = secondary + f"{tf1} /mnt/system vfat ro\n"
    mounts.write_text(busy)
    actions, msg = run("vfat")
    assert actions == "sleep 1\n" * 4 and "busy" in msg and not mark.exists()
    actions, _ = run("vfat", "early")
    assert actions.startswith("sleep 1\n-t vfat -o rw,utf8,noatime,shortname=mixed ") and mark.exists()
    # Only the simulated player has this PID and command line in the private proc tree.
    mounts.write_text(busy)
    player = subprocess.Popen(["sleep", "30"])
    try:
        proc = r / "proc" / str(player.pid)
        proc.mkdir()
        (proc / "comm").write_text("aplay\n")
        (proc / "cmdline").write_bytes(b"aplay\0-q\0/mnt/system/startup_sound.wav\0")
        actions, _ = run("vfat", "sound", f"/proc/{player.pid}/exe")
        assert player.poll() == -15 and actions.startswith("sleep 1\n" * 4 + "-t vfat") and mark.exists()
    finally:
        if player.poll() is None:
            player.terminate()
        player.wait()


if __name__ == "__main__":
    for name in ("dash", "busybox"):
        for test in (boot, cards):
            with tempfile.TemporaryDirectory() as folder:
                test(Path(folder), name)
            print(name, test.__name__, "passed")
