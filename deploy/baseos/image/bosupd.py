"""Reproducible, rootless BaseOS payloads. All inputs are local."""
import argparse
import base64
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
PINS = json.loads((HERE / "baseos-1.7.2.json").read_text())
UPSTREAM = "1.7.2"
VERSION = "1.7.2.1"
BUILD = "v1.7.2-pocket.1"
FROM = ["1.6.0", "1.6.1", UPSTREAM]
RELEASE = "/etc/baseos-release"
INIT = "/etc/inittab"
SHARE = "/usr/share/baseos/"
NATIVE = SHARE + "native/"
HOOKS = ("pocket-boot.sh", "pocket-cards.sh")
ANCHOR = b"::wait:/usr/sbin/axp-off --short-press\n"
HOOK = b"::wait:/bin/sh /usr/share/baseos/pocket-boot.sh\n"
JSON = "pocket-ui-system.json"
SIG = "pocket-ui-system.sig"
GZ = "rootfs.img.gz"
UPDATE = "baseos-update"
SIZE = 512 << 20


def require(ok, why):
    if not ok:
        raise ValueError(why)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def fields(data):
    lines = [line.split("=", 1) for line in data.decode().splitlines() if "=" in line]
    result = dict(lines)
    require(len(lines) == len(result), "duplicate field")
    return result


def debug(fs, command):
    p = subprocess.run(["debugfs", "-R", command, fs], capture_output=True, check=True)
    require(len(p.stderr.splitlines()) == 1, "debugfs failed: " + command)
    return p.stdout


def read(fs, path):
    return debug(fs, "cat " + path)


def verify_native(fs, target, gen, versions):
    native = fields(read(fs, NATIVE + "manifest"))
    require(native["NATIVE_TARGET"] == target and native["NATIVE_GENERATION"] == gen
            and read(fs, "/etc/baseos/native-generation").hex() == gen
            and read(fs, NATIVE + "generation").strip().decode() == gen
            and gen != "0" * 64, "native generation mismatch")
    for kind, file in (("IMAGE", "image.bin"), ("FIRMWARE", "firmware.bin"), ("TOC", "recovery-toc.bin")):
        require(sha(read(fs, NATIVE + file)) == native[f"NATIVE_{kind}_SHA256"], file + " changed")
    check_uboot(target, versions, native["NATIVE_TOC_SHA256"])
    return native


def check_uboot(target, versions, toc):
    # The package in the pinned input is the reference for the upstream version.
    # Older pins are from sector 32800 of the release images (1.6.0) and the
    # native recovery-toc.bin of each release payload (1.6.1).
    for version in versions:
        if version != UPSTREAM:
            require(PINS[target]["uboot"].get(version) == toc, f"unsafe U-Boot change from {version}")


def inspect_release(fs, target, version, build):
    release = read(fs, RELEASE)
    f = fields(release)
    require((f["BASEOS_PLATFORM"], f["BASEOS_TARGET"], f["BASEOS_VERSION"], f["BASEOS_BUILD"])
            == ("h700", target, version, build), "rootfs release mismatch")
    return release


def patch(fs, target):
    release = inspect_release(fs, target, UPSTREAM, "v" + UPSTREAM)
    release = release.replace(b"BASEOS_VERSION=1.7.2\n", f"BASEOS_VERSION={VERSION}\n".encode())
    release = release.replace(b"BASEOS_BUILD=v1.7.2\n", f"BASEOS_BUILD={BUILD}\n".encode())
    init = read(fs, INIT)
    require(init.count(ANCHOR) == 1 and HOOK not in init, "unexpected inittab")
    files = {RELEASE: release, INIT: init.replace(ANCHOR, ANCHOR + HOOK)}
    for hook in HOOKS:
        files[SHARE + hook] = (HERE / hook).read_bytes()
    commands = ["set_current_time 1700000000"]
    for path, data in files.items():
        name = Path(path).name
        (fs.parent / name).write_bytes(data)
        if path in (RELEASE, INIT):
            commands.append("rm " + path)
        commands.append(f"write {name} {path}")
        for key, value in dict(mode="0100644", uid=0, gid=0, mtime=1700000000, atime=1700000000,
                               ctime=1700000000, crtime=1700000000).items():
            commands.append(f"set_inode_field {path} {key} {value}")
    p = subprocess.run(["debugfs", "-w", "-f", "-", fs], cwd=fs.parent, capture_output=True,
                       input=("\n".join(commands) + "\n").encode(), check=True)
    require(len(p.stderr.splitlines()) == 1, "debugfs write failed: " + p.stderr.decode())
    for path, data in files.items():
        require(read(fs, path) == data, "readback failed: " + path)
    inspect_release(fs, target, VERSION, BUILD)
    subprocess.run(["e2fsck", "-fn", fs], check=True)


def check_manifest(data, target, version, build, image_sha, gen):
    require(len(data.splitlines()) == 8 and b"\r" not in data and b"\0" not in data and
            fields(data) == {"format": "baseos-update/1", "target": target, "version": version,
                             "build": build, "slot-sectors": "1048576", "image-size": str(SIZE),
                             "image-sha256": image_sha, "native-generation": gen}, "manifest mismatch")


def pinned(target, upstream):
    if upstream.is_dir():
        upstream = upstream / f"baseos-{target}-{UPSTREAM}.bosupd"
    pin = PINS[target]
    require(upstream.stat().st_size == pin["size"], "upstream size mismatch")
    raw = upstream.read_bytes()
    require(sha(raw) == pin["sha256"], "upstream SHA-256 mismatch")
    return raw


def build(target, upstream, work, audit=False):
    raw = pinned(target, upstream)
    fs = work / "root.ext4"
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r:") as tar:
        manifest = tar.extractfile("manifest").read()
        updater = tar.extractfile(UPDATE).read()
        with gzip.GzipFile(fileobj=tar.extractfile(GZ)) as src, fs.open("wb") as out:
            shutil.copyfileobj(src, out)
    del raw
    old = fields(manifest)
    gen = old["native-generation"]
    require(fs.stat().st_size == SIZE, "rootfs size mismatch")
    check_manifest(manifest, target, UPSTREAM, "v" + UPSTREAM, digest(fs), gen)
    native = verify_native(fs, target, gen, FROM)
    if audit:
        shutil.copyfile(fs, work / "original.ext4")
    patch(fs, target)
    require(verify_native(fs, target, gen, FROM) == native, "loader changed")
    image_sha = digest(fs)
    old.update(version=VERSION, build=BUILD)
    old["image-sha256"] = image_sha
    manifest = "".join(f"{k}={v}\n" for k, v in old.items()).encode()
    check_manifest(manifest, target, VERSION, BUILD, image_sha, gen)
    compressed = subprocess.check_output(["gzip", "-n", "-6", "-c", fs])
    description = dict(kind="pocket-ui-system/1", target=target, version=VERSION, build=BUILD,
                       min_app="1.0.1", manifest_sha256=sha(manifest), manifest_size=len(manifest),
                       rootfs_gz_sha256=sha(compressed), rootfs_gz_size=len(compressed),
                       image_sha256=image_sha, native_generation=gen)
    description["from"] = FROM
    line = (json.dumps(description, sort_keys=True, separators=(",", ":")) + "\n").encode()
    return {"manifest": manifest, JSON: line, GZ: compressed, UPDATE: updater}


def package(path, parts, sig):
    with tarfile.open(path, "w", format=tarfile.USTAR_FORMAT) as tar:
        for name in ("manifest", JSON, SIG, GZ, UPDATE):
            if name == SIG and sig is None:
                continue
            data = sig if name == SIG else parts[name]
            info = tarfile.TarInfo(name)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))


def signature(data):
    require(0 < len(data) <= 256, "invalid signature size")
    raw = base64.b64decode(data.strip(), validate=True)
    require(len(raw) == 64, "expected base64 Ed25519 signature")
    return raw


def verify_signature(data, sig, pubkey, work):
    # Ed25519 SubjectPublicKeyInfo, followed by the raw 32-byte public key.
    prefix = bytes.fromhex("302a300506032b6570032100")
    if pubkey:
        key = pubkey.read_bytes()
        if key.startswith(b"-----BEGIN PUBLIC KEY-----"):
            key = subprocess.check_output(["openssl", "pkey", "-pubin", "-in", pubkey, "-outform", "DER"])
        if key.startswith(prefix) and len(key) == len(prefix) + 32:
            key = key[len(prefix):]
    else:
        source = (REPO / "src/signed_data.rs").read_text()
        block = source.split("pub const PUBLIC_KEY:", 1)[1].split("=", 1)[1].split("]", 1)[0]
        key = bytes(int(x, 16) for x in re.findall(r"0x[0-9a-f]{2}", block))
    require(len(key) == 32, "invalid public key")
    (work / "public.der").write_bytes(prefix + key)
    (work / "signature").write_bytes(signature(sig))
    (work / JSON).write_bytes(data)
    subprocess.run(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin", "-keyform", "DER",
                    "-inkey", "public.der", "-sigfile", "signature", "-in", JSON], cwd=work, check=True,
                   stdout=subprocess.DEVNULL)


def filename(target):
    return f"pocket-ui-system-{VERSION}-{target}.bosupd"


def make(args, work):
    parts = build(args.target, args.upstream, work)
    sig = args.sig.read_bytes() if args.sig else None
    if sig is not None:
        signature(sig)
    args.out.mkdir(parents=True, exist_ok=True)
    name = filename(args.target)
    (args.out / (name + ".json")).write_bytes(parts[JSON])
    dest = args.out / name
    package(work / name, parts, sig)
    shutil.copyfile(work / name, dest)
    print(digest(dest), dest, "signed" if sig else "unsigned, sign the adjacent JSON and rebuild with --sig")


def inventory(fs, out):
    # Only inspect the pinned original and our local replay. Never unpack
    # paths, device nodes or symlinks from a candidate supplied by a caller.
    out.mkdir()
    p = subprocess.run(["debugfs", "-R", f"rdump / {out.name}", fs], cwd=out.parent,
                       check=True, capture_output=True, text=True, env=dict(os.environ, LC_ALL="C"))
    for line in p.stderr.splitlines()[1:]:
        require("Operation not permitted while changing ownership" in line, "rootfs dump failed")
    tree = {}
    for path in out.rglob("*"):
        name = "/" + path.relative_to(out).as_posix()
        if path.is_symlink():
            value = os.readlink(path)
        elif path.is_file():
            value = digest(path)
        else:
            value = None
        tree[name] = (path.lstat().st_mode, value)
    return tree


def check_delta(before, after):
    changed = {path for path in before.keys() | after.keys() if before.get(path) != after.get(path)}
    for path in sorted(changed):
        print("changed", path)
    require(changed == {RELEASE, INIT, SHARE + "pocket-boot.sh", SHARE + "pocket-cards.sh"},
            "unexpected rootfs changes")
    require(not any(Path(p).name == "pocket-seed.tgz" or p.endswith((".key", ".jks", ".pem"))
                    for p in after), "seed or key in rootfs")
    return changed


def audit_root(work):
    before = inventory(work / "original.ext4", work / "before")
    after = inventory(work / "root.ext4", work / "after")
    changed = check_delta(before, after)
    original = (work / "before/etc/inittab").read_bytes()
    require((work / "after/etc/inittab").read_bytes() == original.replace(ANCHOR, ANCHOR + HOOK),
            "unexpected init change")
    release = (work / "before/etc/baseos-release").read_bytes()
    pattern = rb"^BASEOS_(VERSION|BUILD)=.*$"
    current = (work / "after/etc/baseos-release").read_bytes()
    require(re.sub(pattern, b"", current, flags=re.M) == re.sub(pattern, b"", release, flags=re.M),
            "unexpected release change")
    # Everything else comes from pinned bytes. Scan the actual additions with
    # the public export rules, including local edits not yet tracked by git.
    scan = work / "scan"
    scan.mkdir()
    for path in changed:
        shutil.copyfile(work / "after" / path[1:], scan / Path(path).name)
    subprocess.run(["python3", "-I", REPO / "scripts/public-tree.py", "check", scan], check=True)
    subprocess.run(["sh", REPO / "scripts/check-leaks.sh", REPO], check=True)


def signed_header(payload, pubkey, work):
    # Bound reads before replay. Do not follow tar links or extended headers.
    with payload.open("rb") as f:
        data = {}
        for name, limit in (("manifest", 4096), (JSON, 16384), (SIG, 256)):
            block = f.read(512)
            info = tarfile.TarInfo.frombuf(block, "ascii", "strict")
            require(block[257:265] == b"ustar\x0000" and info.type == tarfile.REGTYPE
                    and info.name == name and 0 < info.size <= limit, "bad header for " + name)
            data[name] = f.read(info.size)
            f.seek(-info.size % 512, 1)
    verify_signature(data[JSON], data[SIG], pubkey, work)
    desc = json.loads(data[JSON])
    target = desc["target"]
    require(target in PINS and payload.name == filename(target), "incorrect payload name")
    require(desc["version"] == VERSION and desc["build"] == BUILD and desc["from"] == FROM
            and desc["kind"] == "pocket-ui-system/1" and desc["min_app"] == "1.0.1"
            and desc["manifest_size"] == len(data["manifest"])
            and desc["manifest_sha256"] == sha(data["manifest"]), "invalid description")
    check_manifest(data["manifest"], target, VERSION, BUILD, desc["image_sha256"], desc["native_generation"])
    return desc, data[SIG]


def check_archive(replay, payload, desc):
    subprocess.run(["cmp", "-s", replay, payload], check=True)
    with tarfile.open(replay, "r:") as tar:
        require(tar.getnames() == ["manifest", JSON, SIG, GZ, UPDATE], "unexpected archive order")
        for entry in tar:
            require(entry.type == tarfile.REGTYPE and entry.uid == entry.gid == entry.mtime == 0,
                    "unexpected tar metadata")
        require(0 < tar.getmember(UPDATE).size <= 1 << 20, "invalid updater size")
        compressed = tar.extractfile(GZ).read()
        require(desc["rootfs_gz_size"] == len(compressed) and desc["rootfs_gz_sha256"] == sha(compressed),
                "signed compressed rootfs mismatch")
        end = tar.getmember(UPDATE)
        tail = replay.stat().st_size - end.offset_data - end.size - (-end.size % 512)
        require(1024 <= tail <= 65536 and replay.stat().st_size % 512 == 0, "bad archive padding")


def check(args, work):
    import roundtrip
    desc, sig = signed_header(args.payload, args.pubkey, work)
    target = desc["target"]
    parts = build(target, args.upstream, work, audit=True)
    replay = work / filename(target)
    package(replay, parts, sig)
    check_archive(replay, args.payload, desc)
    audit_root(work)
    print("byte-identical replay", digest(replay), flush=True)
    subprocess.run(["python3", "-B", REPO / "scripts/test-baseos.py", "--boot"], check=True)
    model = re.sub(r"(sp|plus|pro|h|v)$", r"-\1", target)
    image = args.image or Path(f"pocket-ui-baseos-1.0.0-{model}.img.xz")
    roundtrip.run(image, args.sources, replay, work, desc)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    make_cmd = sub.add_parser("make")
    make_cmd.add_argument("target", choices=PINS)
    make_cmd.add_argument("version", choices=[VERSION])
    make_cmd.add_argument("--out", type=Path, default=Path.cwd())
    make_cmd.add_argument("--sig", type=Path, help="base64 Ed25519 signature over the exact .bosupd.json bytes")
    check_cmd = sub.add_parser("check")
    check_cmd.add_argument("payload", type=Path)
    check_cmd.add_argument("--pubkey", type=Path, help="test public key (raw or PEM), otherwise use the app key")
    check_cmd.add_argument("--image", type=Path, help="shipped .img.xz for this model (default: current folder)")
    check_cmd.add_argument("--sources", type=Path, default=Path.cwd(),
                           help="folder with BaseOS-1.6.0 and BaseOS-1.7.2 (default: current folder)")
    for cmd in (make_cmd, check_cmd):
        cmd.add_argument("--upstream", type=Path, default=Path("upstream-1.7.2"),
                         help="local upstream file or folder (default: upstream-1.7.2)")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        work = Path(folder).resolve()
        if args.action == "make":
            make(args, work)
        else:
            check(args, work)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, subprocess.CalledProcessError, tarfile.TarError) as error:
        raise SystemExit(str(error))
