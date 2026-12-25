"""Run the shipped updater unchanged inside an isolated disposable filesystem."""
import hashlib
import json
from pathlib import Path
import shutil
import struct
import subprocess
import tarfile
import zlib

from bosupd import HERE, PINS, GZ, SIZE, digest, fields, inspect_release, read, require, sha

A = 434176 * 512
B = A + SIZE
SOURCES = {
    "BaseOS-1.6.0/tools/gptslot.c": "5ae5e4a712c80534396c9ba0cd3a313991b170d6e4529b22157a60953aad8559",
    "BaseOS-1.6.0/tools/gpt.h": "1578362b3db5d2d032167f6ffc62c67e758356d3f114d25b7bb48c316a70bf12",
    "BaseOS-1.7.2/bootloader/native/boot-logo-file.h": "3a61fe4db5c5879ddfe5929756f6303bf69d2026650c04f5ab6adc594d1c1555",
    "BaseOS-1.7.2/bootloader/native/boot-logo-pixels.h": "1081d711983a1ecf84335b1ccea376c7527df98cd5de418eb96f8fa81349a4f1",
    "BaseOS-1.7.2/devices.json": "5efa08871ee37c789ede93813e430a69a5cd45ae5ea08cdf7f3fc55a58077957",
}
SHIPPED = {
    "usr/sbin/baseos-update": "cb36c97351ff8c1cfade3491733cf73892f2962a8e3f55ac3908079165ddd9fd",
    "usr/share/baseos/boot-log.sh": "f4f220791378812c78f6f6150e72aebf12e41d0a606d7d2c5201c8b16abe7217",
}


def compile_tools(sources, target, work, root, disk):
    for name, pin in SOURCES.items():
        data = (sources / name).read_bytes()
        require(sha(data) == pin, "unexpected source " + name)
        (work / Path(name).name).write_bytes(data)
    subprocess.run(["cc", "-O2", "gptslot.c", "-o", root / "usr/sbin/gptslot"], cwd=work, check=True)
    subprocess.run(["cc", "-O2", "-I.", HERE / "logo.c", "-o", "logo"], cwd=work, check=True)
    devices = json.loads((work / "devices.json").read_bytes())["targets"]
    model = next(d for d in devices if d["id"] == target)
    subprocess.run([work / "logo", disk, str(model["bootlogo_width"]), str(model["bootlogo_height"])], check=True)


def region(disk, start, length):
    with disk.open("rb") as f:
        f.seek(start)
        while length:
            block = f.read(min(length, 1 << 20))
            require(block, "short card image")
            yield block
            length -= len(block)


def checksum(disk, start, length):
    h = hashlib.sha256()
    for block in region(disk, start, length):
        h.update(block)
    return h.hexdigest()


def tables(disk, start):
    copies = []
    headers = []
    for offset in (512, disk.stat().st_size - 512):
        header = bytearray(next(region(disk, offset, 512)))
        require(header[:8] == b"EFI PART", "missing GPT")
        crc = struct.unpack_from("<I", header, 16)[0]
        struct.pack_into("<I", header, 16, 0)
        require(zlib.crc32(header[:92]) == crc, "bad header CRC")
        lba, count, size, crc = struct.unpack_from("<QIII", header, 72)
        require((count, size) == (8, 128), "unexpected GPT layout")
        table = next(region(disk, lba * 512, count * size))
        require(zlib.crc32(table) == crc and struct.unpack_from("<QQ", table, 4 * size + 32)
                == (start // 512, (start + SIZE) // 512 - 1), "bad partition table")
        copies.append(table)
        headers.append(header)
    require(copies[0] == copies[1], "GPT copies differ")
    return headers, copies[0]


def sandbox(root, disk, command, status=0):
    # No host /proc, /sys, devices or network. Only this regular file is
    # visible at the updater's hardcoded disk path. Reboot records a request.
    require(disk.is_file() and not disk.is_symlink(), "expected a working copy")
    cmd = ["bwrap", "--unshare-all", "--die-with-parent", "--bind", root, "/", "--dev", "/dev",
           "--bind", disk, "/dev/mmcblk0", "--ro-bind", "/usr/lib", "/usr/lib", "--symlink", "usr/lib", "/lib",
           "--ro-bind", "/usr/lib64", "/usr/lib64", "--symlink", "usr/lib64", "/lib64",
           "--ro-bind", "/bin/dash", "/bin/sh", "--clearenv", "--setenv", "PATH", "/bin:/usr/sbin",
           "/usr/sbin/baseos-update", command]
    p = subprocess.run(cmd, capture_output=True, timeout=180, text=True)
    require(p.returncode == status, f"updater {command} exited {p.returncode}: {p.stderr}")
    return p.stdout


def run(image, sources, payload, work, desc):
    target = desc["target"]
    root = work / "sandbox"
    for d in ("bin", "usr/sbin", "usr/share/baseos", "etc/baseos", "mnt/sdcard", "data", "proc", "tmp", "run"):
        (root / d).mkdir(parents=True)
    disk = work / "card.img"
    with disk.open("xb") as out:
        subprocess.run(["xz", "-dc", "--", image], stdout=out, check=True)
    original = tables(disk, A)
    require(checksum(disk, 32800 * 512, 1310720) == PINS[target]["uboot"]["1.6.0"], "card U-Boot mismatch")
    compile_tools(sources, target, work, root, disk)
    old = work / "slot-a.ext4"
    with old.open("wb") as out:
        out.writelines(region(disk, A, SIZE))
    (root / "etc/baseos-release").write_bytes(inspect_release(old, target, "1.6.0", "v1.6.0"))
    for name, pin in SHIPPED.items():
        data = read(old, "/" + name)
        require(sha(data) == pin, "unexpected shipped " + name)
        (root / name).write_bytes(data)
        (root / name).chmod(0o755)
    for name in ("etc/baseos/native-generation", "usr/sbin/native-health"):
        (root / name).write_bytes(read(old, "/" + name))
    (root / "usr/sbin/native-health").chmod(0o755)
    (root / "proc/mounts").write_text("/dev/mmcblk0p7 /mnt/sdcard vfat rw 0 0\n")
    (root / "proc/uptime").write_text("1 0\n")
    shutil.copyfile(shutil.which("busybox"), root / "bin/busybox")
    (root / "bin/busybox").chmod(0o755)
    for tool in "awk cat cut dd grep gunzip head mkdir mountpoint od rm sed sha256sum sync tar tr wc".split():
        (root / "bin" / tool).symlink_to("busybox")
    for tool, cmd in (("sleep", "exit 0"), ("reboot", "echo restart >> /reboots")):
        path = root / "bin" / tool
        path.write_text("#!/bin/sh\n" + cmd + "\n")
        path.chmod(0o755)
    staged = root / "mnt/sdcard" / ("0-" + payload.name)
    history = root / "data/update/history"
    state = root / "data/update/state"
    restarts = root / "reboots"
    log = root / "data/baseos-boot.log"
    shutil.copyfile(payload, staged)
    with tarfile.open(payload, "r:") as tar:
        manifest = tar.extractfile("manifest").read()
        offset = tar.getmember("manifest").offset_data
        middle = tar.getmember(GZ).offset_data + tar.getmember(GZ).size // 2
    # Change only the model in the manifest, preserving tar lengths and offsets.
    with staged.open("r+b", buffering=0) as f:
        for other in sorted(PINS.keys() - {target}):
            wrong = manifest.replace(f"target={target}\n".encode(), f"target={other}\n".encode())
            f.seek(offset - 512)
            header = tarfile.TarInfo("manifest")
            header.size = len(wrong)
            f.write(header.tobuf(tarfile.USTAR_FORMAT) + wrong.ljust(512, b"\0"))
            sandbox(root, disk, "apply", 1)
            require(f"built for {other}, this is {target}" in log.read_text(), "wrong rejection reason")
            require(tables(disk, A) == original and staged.exists(), "wrong target changed the card")
    print("Both GPT copies unchanged after ten wrong targets", flush=True)
    shutil.copyfile(payload, staged)
    with staged.open("r+b") as f:
        f.seek(middle)
        byte = f.read(1)[0]
        f.seek(middle)
        f.write(bytes([byte ^ 1]))
    sandbox(root, disk, "apply", 1)
    require("verify failed" in log.read_text() and tables(disk, A) == original
            and not any(p.exists() for p in (history, state, restarts)), "damaged payload was not contained")
    print("Damaged compressed rootfs failed readback, both GPT copies unchanged", flush=True)
    shutil.copyfile(payload, staged)
    require(f"payload: /mnt/sdcard/{staged.name}" in sandbox(root, disk, "status"), "payload not found")
    protected = [(2048, B - 2048), (B + SIZE, disk.stat().st_size - (B + SIZE) - 1536)]
    before = [checksum(disk, *extent) for extent in protected]
    sandbox(root, disk, "apply")
    committed = tables(disk, B)
    table = bytearray(original[1])
    struct.pack_into("<QQ", table, 4 * 128 + 32, B // 512, (B + SIZE) // 512 - 1)
    require(table == committed[1] and [checksum(disk, *e) for e in protected] == before, "unrelated card changes")
    require(checksum(disk, B, SIZE) == desc["image_sha256"] and not staged.exists()
            and fields(state.read_bytes())["sha"] == desc["image_sha256"], "slot verification failed")
    # Keep the older release identity to exercise history even with the file put back.
    shutil.copyfile(payload, staged)
    disk_sha = digest(disk)
    sandbox(root, disk, "apply")
    expected = f"{desc['image_sha256']} {desc['version']} {desc['build']}\n"
    require(digest(disk) == disk_sha and staged.exists() and history.read_text() == expected
            and restarts.read_text() == "restart\n", "second apply was not a no-op")
    print(target, "1.6.0 applied slot B, one restart requested, second apply left every byte intact")
