#!/usr/bin/env python3
"""Regression test of scripts/android/apk_audit.py (the part of release-check.sh that needs no Android SDK), on small APKs built
here: the 0.3.1 QA build had every core linked for 4 KB pages and no source archive named in cores.json, and nothing looked.
And of check_symbols.py: every public APK up to 1.1.0-beta.1 referenced memfd_create and syncfs, which Android 8 to 10
do not all have, so the app did not start there, and nothing looked.
Also runs release-check.sh itself with stand-ins for the SDK tools: which versionName and versionCode pairs it lets through.

    python3 -I scripts/android/test-release-check.py
"""
import hashlib
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import zipfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

AUDIT = Path(__file__).resolve().parent / "apk_audit.py"
SYMBOLS = Path(__file__).resolve().parent / "check_symbols.py"
LISTING = Path(__file__).resolve().parent / "fastlane_check.py"


def elf(align, offset_skew=0):
    """A minimal AArch64 ELF64 with two LOAD segments of the given alignment."""
    phoff, phnum = 64, 2
    header = b"\x7fELF" + bytes([2, 1, 1, 0]) + bytes(8) + struct.pack("<HHIQQQIHHHHHH", 3, 183, 1, 0, phoff, 0, 0, 64, 56, phnum, 0, 0, 0)
    phdrs = b""
    for i in range(phnum):
        off = i * align
        phdrs += struct.pack("<IIQQQQQQ", 1, 5, off, off + offset_skew, off + offset_skew, 100, 100, align)
    return header + phdrs + bytes(64)


def library(imports=(), exports=(), weak=(), needed=("libc.so",), relr=False):
    """A minimal AArch64 shared library as the linker reads it: the libraries it names, its imports and exports."""
    strings = bytearray(b"\0")

    def string(text):
        at = len(strings)
        strings.extend(text.encode() + b"\0")
        return at

    symbols = bytes(24)
    for names, bind, section in ((imports, 1, 0), (weak, 2, 0), (exports, 1, 1)):
        for name in names:
            symbols += struct.pack("<IBBHQQ", string(name), bind << 4 | 2, 0, section, 0, 0)
    tags = [(1, string(name)) for name in needed] + ([(36, 0)] if relr else []) + [(0, 0)]
    dynamic = b"".join(struct.pack("<QQ", *tag) for tag in tags)
    body, sections = b"", [bytes(64)]
    for kind, data, link in ((3, bytes(strings), 0), (11, symbols, 1), (6, dynamic, 1)):
        sections.append(struct.pack("<IIQQQQIIQQ", 0, kind, 0, 0, 64 + len(body), len(data), link, 0, 8, 0))
        body += data
    header = b"\x7fELF" + bytes([2, 1, 1, 0]) + bytes(8) + struct.pack("<HHIQQQIHHHHHH", 3, 183, 1, 0, 0, 64 + len(body), 0,
                                                                     64, 56, 0, 64, len(sections), 0)
    return header + body + b"".join(sections)


def symbol_checks(d, expect):
    """check_symbols.py against stand-ins for the NDK's stubs of API 26, alone and as release-check.sh runs it."""
    ndk = d / "stub-ndk"
    stubs = ndk / "toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/lib/aarch64-linux-android/26"
    stubs.mkdir(parents=True)
    for name, exports in [("libc.so", ["read", "syscall"]), ("libm.so", ["sinf"]), ("libdl.so", ["dlopen"]),
                          ("libaaudio.so", ["AAudio_createStreamBuilder"])]:
        (stubs / name).write_bytes(library(exports=exports, needed=()))
    apk = d / "symbols.apk"

    def check(*args, assets=(), **libraries):
        with zipfile.ZipFile(apk, "w") as z:
            for name, data in libraries.items():
                z.writestr("lib/arm64-v8a/%s.so" % name, data)
            for name, data in assets:
                z.writestr("assets/%s.so" % name, data)
        r = subprocess.run([sys.executable, "-I", str(SYMBOLS), str(apk), "--ndk", str(ndk), *args], capture_output=True, text=True)
        return r.returncode, r.stdout

    public = library(imports=["read", "memfd_create", "syncfs"])
    rc, out = check(libapp=public, libcore=library(imports=["sinf"]))
    expect("an app library that wants memfd_create and syncfs, as the public APKs', is refused by name",
           rc == 1 and "FAIL: lib/arm64-v8a/libapp.so: does not load on Android API 26, undefined there: memfd_create, syncfs" in out
           and "libcore" not in out)
    rc, out = check(libapp=library(imports=["read", "syscall", "dlopen", "sinf"], weak=["getrandom"]))
    expect("system calls, what every process has and a weak symbol a newer Android brings pass", rc == 0 and "FAIL" not in out)
    rc, out = check(libapp=library(imports=["AAudio_createStreamBuilder"]))
    expect("a symbol of a library the file does not name is refused", rc == 1 and "AAudio_createStreamBuilder" in out)
    rc, out = check(libapp=library(imports=["AAudio_createStreamBuilder"], needed=["libaaudio.so"]))
    expect("the same symbol with its library named passes", rc == 0)
    rc, out = check(libapp=library(needed=["libnewer.so"]))
    expect("a library Android 8 does not give apps is refused", rc == 1 and "needs libnewer.so" in out)
    rc, out = check(libapp=library(imports=["helper"], needed=["libhelper.so"]), libhelper=library(exports=["helper"]))
    expect("a symbol another library of the APK brings passes", rc == 0)
    rc, out = check(libapp=library(imports=["helper"], needed=["libhelper.so"]), assets=[("libhelper", library(exports=["helper"]))])
    expect("a needed library that lies only under assets/, where Android does not look, is refused",
           rc == 1 and "needs libhelper.so" in out)
    rc, out = check(libapp=library(relr=True))
    expect("RELR relocations, which Android 8 to 10 do not apply, are refused", rc == 1 and "RELR" in out)
    rc, out = check(libapp=b"not a library")
    expect("a library that cannot be read is refused", rc == 1 and "not a 64-bit" in out)
    rc, out = check()
    expect("an APK without any native library is refused", rc == 1)
    rc, out = check("--ndk", str(d / "no-ndk"), libapp=library())
    expect("without the NDK the check is no pass", rc == 2)

    gate = VersionCheck(d / "gate")
    shutil.copyfile(SYMBOLS, gate.script.with_name("check_symbols.py"))
    gate.env["ANDROID_NDK_HOME"] = str(ndk)
    for label, data, accepted in [("refuses", public, False), ("passes", library(imports=["syscall"]), True)]:
        with zipfile.ZipFile(gate.apk, "w") as z:
            z.writestr("lib/arm64-v8a/libx.so", data)
        rc, out = gate.run("1.1.0-android.1", 1010001)
        expect("release-check.sh %s the APK for its symbols" % label,
               (rc == 0) == accepted and ("memfd_create, syncfs" in out) != accepted)
    gate.env["ANDROID_NDK_HOME"] = str(d / "no-ndk")
    rc, out = gate.run("1.1.0-android.1", 1010001)
    expect("release-check.sh without the NDK stops with a missing tool", rc == 2)


def make_apk(path, *, align=16384, skew=0, extra=None, source=True, core_hash_ok=True, stored_at_odd_offset=False, rom=False, abi="arm64-v8a", psp=False, psp_assets=None, psp_revision=None, licences=True, notices=True):
    core = elf(align, skew)
    cid = "ppsspp" if psp else "mgba"
    cores = {"cores": [{"id": cid, "sha256": hashlib.sha256(core).hexdigest() if core_hash_ok else "0" * 64}]}
    if psp and psp_revision is not None:
        cores["cores"][0]["revision"] = psp_revision
    if notices:
        cores["cores"][0]["notices"] = [{"asset": cid + "--LICENSE", "sha256": "b" * 64}]
    if source:
        cores["cores"][0].update(corresponding_source="mgba-x.tar.gz", source_sha256="a" * 64)
    if psp_assets is not None:
        cores["cores"][0]["system_assets"] = [{"path": name, "sha256": hashlib.sha256(data).hexdigest(), "bytes": len(data)} for name, data in psp_assets.items()]
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name in ["classes.dex", "AndroidManifest.xml", "assets/licences/LICENSE", "assets/licences/NOTICE.md", "assets/licences/ANDROID-CORES.md",
                     "assets/licences/HANDHELD-RUST-LICENSES.txt", "assets/licences/PLAYER-RUST-LICENSES.txt", "assets/licences/SOURCE-OFFER.txt",
                     "assets/core-channel.url", "assets/fonts/FusionPixel12-zh_hans-CJK.otf", "assets/fonts/NotoSansSC-Regular-CJK.otf",
                     "assets/fonts/FusionPixel12-ja-CJK.otf", "assets/fonts/NotoSansJP-Regular-CJK.otf",
                     "assets/fonts/Galmuri11-KSX1001.ttf", "assets/fonts/NotoSansKR-Regular-KSX1001.otf"]:
            z.writestr(name, b"x")
        if licences:
            z.writestr("assets/licences/CORES.tsv", cid + "\tgba\tMPL-2.0\thttps://x\t" + "a" * 40 + "\tapk\t\n")
            for n in cores["cores"][0].get("notices", []):
                z.writestr("assets/licences/" + n["asset"], b"licence")
        z.writestr("assets/cores.json", json.dumps(cores))
        z.writestr("lib/%s/libpocket_handheld.so" % abi, elf(align, skew))
        z.writestr("lib/%s/libpocket_core_android.so" % abi, elf(align, skew))
        z.writestr("lib/%s/lib%s_libretro.so" % (abi, cid), core)
        for name, data in (psp_assets or {}).items():
            z.writestr("assets/system/PPSSPP/" + name, data)
        if stored_at_odd_offset:
            z.writestr(zipfile.ZipInfo("lib/arm64-v8a/libstored.so"), elf(align, skew), compress_type=zipfile.ZIP_STORED)
        if rom:
            z.writestr("assets/game.gba", b"rom")
        for name, data in (extra or {}).items():
            z.writestr(name, data)


def audit(apk, *args):
    r = subprocess.run([sys.executable, "-I", str(AUDIT), str(apk), *args], capture_output=True, text=True)
    return r.returncode, r.stdout


def rebuild_old_make_cache(d):
    """Run the actual builder against a tiny pinned source tree and an old 4 KB Make output."""
    tree = d / "core-builder"
    script = tree / "scripts/android/build-cores.py"
    script.parent.mkdir(parents=True)
    shutil.copyfile(AUDIT.parent / "build-cores.py", script)
    cache = d / "shared-core-cache"
    src = cache / "source/test"
    src.mkdir(parents=True)
    (tree / "android/build").mkdir(parents=True)
    (tree / "android/build/cores").symlink_to(cache, target_is_directory=True)
    (src / "LICENSE").write_text("Test source: permission to use, copy and distribute.\n")
    # Make's target predates the new linker flags. Without cache invalidation it remains 4 KB and the builder fails.
    (src / "Makefile").write_text("core.so: Makefile\n\t@printf '%s' '$(CC)' > link-command\n\t@cp aligned-template core.so\n")
    (src / "aligned-template").write_bytes(elf(16384))
    for args in (["init", "-q"], ["add", "LICENSE", "Makefile", "aligned-template"],
                 ["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-qm", "fixture"]):
        subprocess.run(["git", "-C", str(src), *args], check=True)
    revision = subprocess.check_output(["git", "-C", str(src), "rev-parse", "HEAD"], text=True).strip()
    (src / "core.so").write_bytes(elf(4096))
    ndk = d / "ndk"
    tools = ndk / "toolchains/llvm/prebuilt" / ("darwin-x86_64" if sys.platform == "darwin" else "linux-x86_64") / "bin"
    tools.mkdir(parents=True)
    (ndk / "source.properties").write_text("Pkg.Revision = fixture\n")
    for name in ["NOTICE", "NOTICE.toolchain"]:
        (ndk / name).write_text("Test notice\n")
    reader = tools / "llvm-readelf"
    reader.write_text("#!" + sys.executable + "\nimport struct,sys\nfrom pathlib import Path\n"
                      "b=Path(sys.argv[-1]).read_bytes()\n"
                      "if '-h' in sys.argv: print('AArch64')\n"
                      "else:\n for i in range(2): print(' LOAD segment 0x%x' % struct.unpack_from('<Q',b,64+i*56+48)[0])\n")
    stripper = tools / "llvm-strip"
    stripper.write_text("#!/bin/sh\nexit 0\n")
    reader.chmod(0o755)
    stripper.chmod(0o755)
    lock = {"format": 1, "abi": "arm64-v8a", "api": 26, "ndk": "fixture", "cores": [
        {"id": "test", "source": "https://example.invalid/test", "revision": revision, "builder": "make",
         "binary": "core.so", "licence": "Test", "evidence": ["LICENSE"], "options": []}]}
    (tree / "android/cores.lock.json").write_text(json.dumps(lock))
    env = {**os.environ, "ANDROID_NDK_HOME": str(ndk), "ANDROID_RELEASE_SOURCES": "1", "ANDROID_CORE_JOBS": "1"}
    run = subprocess.run([sys.executable, "-I", str(script)], env=env, capture_output=True, text=True)
    if run.returncode:
        print(run.stdout + run.stderr)
        return False
    manifest = json.loads((cache / "manifest.json").read_text())["cores"][0]
    archive = cache / "corresponding-source" / manifest["corresponding_source"]
    lib = cache / "lib/libtest_libretro.so"
    # A released core starts on 16 KB devices, its binary hash agrees, and the exact source remains available.
    return (lib.read_bytes() == elf(16384) and "max-page-size=16384" in (src / "link-command").read_text()
            and hashlib.sha256(lib.read_bytes()).hexdigest() == manifest["sha256"]
            and hashlib.sha256(archive.read_bytes()).hexdigest() == manifest["source_sha256"])


def release_builder_requires_public_tree(tmp):
    builder = Path(__file__).with_name("release-apk.sh")
    signing = tmp / "signing"
    signing.mkdir()
    # Empty fixture files satisfy only the presence check; no key is read or generated.
    (signing / "release.jks").touch()
    (signing / "store-password").touch()
    for private in (True, False):
        tree = tmp / ("private-tree" if private else "public-export")
        scripts = tree / "scripts/android"
        scripts.mkdir(parents=True)
        shutil.copyfile(builder, scripts / builder.name)
        probe = tree / "build-started"
        (scripts / "build-apk.sh").write_text("#!/bin/sh\ntouch build-started\nexit 37\n")
        (scripts / "build-apk.sh").chmod(0o755)
        if private:
            (tree / "scripts/check-leaks.sh").touch()
        out = tree / "release-out"
        env = dict(os.environ, ANDROID_SIGNING_DIR=str(signing))
        result = subprocess.run(["bash", str(scripts / builder.name), "--version", "0.5.0", "--out", str(out)],
                                env=env, text=True, capture_output=True)
        if private:
            if result.returncode != 1 or "private tree" not in result.stderr or probe.exists() or out.exists():
                return False
        elif result.returncode != 37 or not probe.exists():
            return False
    return True


class VersionCheck:
    """release-check.sh in a tree where every other check passes, so its exit code is its answer to the version."""

    def __init__(self, d):
        tree = d / "version-tree"
        self.script = tree / "scripts/android/release-check.sh"
        self.script.parent.mkdir(parents=True)
        shutil.copyfile(AUDIT.with_name("release-check.sh"), self.script)
        for name in ["native-heap-policy.py", "apk_audit.py", "check_symbols.py", "fastlane_check.py"]:
            (self.script.parent / name).write_text("import sys\nif not sys.stdin.isatty(): sys.stdin.read()\n")
        (tree / "scripts/public-tree.py").write_text("")
        (tree / "scripts/check-binary-paths.sh").write_text("exit 0\n")
        (tree / "android").mkdir()
        (tree / "android/release-cert.sha256").write_text("ab" * 32 + "\n")
        tools = d / "version-sdk/build-tools/35.0.0"
        tools.mkdir(parents=True)
        (tools / "apksigner").write_text("#!/bin/sh\necho 'Verified using v2 scheme (APK Signature Scheme v2): true'\n"
                                         "echo 'Number of signers: 1'\necho 'Signer #1 certificate SHA-256 digest: %s'\n" % ("ab" * 32))
        (tools / "aapt").write_text("#!/bin/sh\n[ \"$2\" = badging ] || { [ -n \"$TEST_NO_LEGACY\" ] || "
                                    "echo '      A: android:requestLegacyExternalStorage(0x01010603)=(type 0x12)0xffffffff'; exit 0; }\n"
                                    "echo \"package: name='xyz.pocketui.app' versionCode='$TEST_CODE' versionName='$TEST_NAME' compileSdkVersion='35'\"\n"
                                    "echo \"sdkVersion:'26'\"\necho \"native-code: 'arm64-v8a'\"\n"
                                    "p=android.permission.WRITE_EXTERNAL_STORAGE; [ -z \"$TEST_NO_WRITE\" ] || p=android.permission_WRITE_EXTERNAL_STORAGE\n"
                                    "echo \"uses-permission: name='$p' maxSdkVersion='29'\"\n")
        for name in ["apksigner", "aapt"]:
            (tools / name).chmod(0o755)
        self.apk = d / "version.apk"
        with zipfile.ZipFile(self.apk, "w") as z:
            z.writestr("lib/arm64-v8a/libx.so", b"x")
        self.env = {**os.environ, "ANDROID_HOME": str(d / "version-sdk"), "ANDROID_BUILD_TOOLS": "35.0.0", "TMPDIR": str(d)}

    def run(self, name, code, previous=0, shell=("sh",)):
        env = {**self.env, "TEST_NAME": name, "TEST_CODE": str(code)}
        r = subprocess.run([*shell, str(self.script), str(self.apk), "--previous-code", str(previous)], env=env,
                           stdin=subprocess.DEVNULL, capture_output=True, text=True)
        return r.returncode, r.stdout + r.stderr


def built_code(version, build):
    """The versionCode build-apk.sh gives this version and build (its dry run builds and writes nothing), None if it refuses."""
    env = {k: v for k, v in os.environ.items() if k != "ANDROID_QA_VERSION"}
    env.update(ANDROID_ALLOW_NEW_KEY="1", ANDROID_VERSION_DRY_RUN="1", ANDROID_VERSION=version, ANDROID_BUILD=str(build))
    r = subprocess.run(["bash", str(AUDIT.with_name("build-apk.sh"))], env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True)
    name = "%s-android.%d" % (version, build)
    if r.returncode:
        return None
    assert r.stdout.startswith("android manifest dry-run: %s (" % name), r.stdout
    return int(r.stdout.rsplit("(", 1)[1].split(")")[0])


def version_checks(d, expect):
    check = VersionCheck(d)
    shells = [("sh",)] + [s for s in (("dash",), ("bash", "--posix"), ("busybox", "sh")) if shutil.which(s[0])]
    for name, code in [("1.1.0-beta.1-android.1", 1009951), ("1.1.0-rc.1-android.1", 1009981), ("1.1.0-android.1", 1010001),
                       ("1.0.2.1-android.1", 1000221)]:
        for shell in shells:
            rc, out = check.run(name, code, 1000202 if code != 1000221 else 1000201, shell)
            expect("%s with versionCode %d passes under %s" % (name, code, " ".join(shell)),
                   rc == 0 and "ok: version %s, versionCode %d\n" % (name, code) in out and "RELEASE CHECK (android): ok" in out)
        for wrong in (code - 1, code + 1):
            rc, out = check.run(name, wrong)
            expect("%s with versionCode %d is refused, naming the right one" % (name, wrong),
                   rc == 1 and "FAIL: versionCode %d does not follow versionName %s (expected %d)" % (wrong, name, code) in out)
    # The code a reader that ignores the suffix would expect for the first beta: the final version's own.
    rc, out = check.run("1.1.0-beta.1-android.1", 1010001)
    expect("a beta that carries the final version's code is refused", rc == 1 and "(expected 1009951)" in out)
    check.env["TEST_NO_LEGACY"] = "1"
    rc, out = check.run("1.1.0-android.1", 1010001)
    expect("an APK without legacy storage, which shows Android 10 no games, is refused",
           rc == 1 and "FAIL: requestLegacyExternalStorage is not set" in out)
    del check.env["TEST_NO_LEGACY"]
    check.env["TEST_NO_WRITE"] = "1"
    rc, out = check.run("1.1.0-android.1", 1010001)
    expect("an APK that can't write shared storage on Android 8 to 10, so keeps no save mirror there, is refused",
           rc == 1 and "FAIL: WRITE_EXTERNAL_STORAGE up to API 29 is missing" in out)
    del check.env["TEST_NO_WRITE"]
    rc, out = check.run("1.1.0-beta.1-android.1", 1009951, 1009951)
    expect("a beta that is not above the previous release is refused", rc == 1 and "is not above the previous release (1009951)" in out)
    for name in ["", "1.1.0", "1.1.0-beta.1", "1.1-android.1", "1.1.0-android.0", "1.1.0-android.01", "1.1.0-android.21", "1.1.0-android.1x",
                 "1.1.0-beta-android.1", "1.1.0-beta.0-android.1", "1.1.0-beta.11-android.1", "1.1.0-beta.1-android.4", "1.1.0-rc.7-android.1",
                 "1.1.0-rc.1-android.4", "1.1.0-alpha.1-android.1", "1.1.0-beta.1.2-android.1", "1.1.0.0-android.1", "1.1.0.10-android.1",
                 "1.1.0.1-android.4", "1.1.0.1-beta.1-android.1", "1.100.0-android.1", "1.0.100-android.1", "0.0.0-beta.1-android.1",
                 "v1.1.0-android.1", "1.1.0-android.1-android.1"]:
        rc, out = check.run(name, 1009951)
        expect("versionName '%s' is refused as unsupported" % name, rc == 1 and "FAIL: versionName '%s' is not a supported" % name in out)
    # With the very code the clean name has, so only the name itself can be the reason: something around it, or a leading zero.
    for name, code in [("1.1.0-beta.1-android.1 extra", 1009951), ("1.1.0-beta.1-android.1 ", 1009951), (" 1.1.0-beta.1-android.1", 1009951),
                       ("1.1.0-android.1\textra", 1010001), ("1.1.0-android.1 1.1.0-android.1", 1010001), ("1.1.0 -android.1", 1010001),
                       ("1.001.0-android.1", 1010001), ("1.01.0-android.1", 1010001), ("01.1.0-android.1", 1010001), ("1.1.00-android.1", 1010001),
                       ("1.0.02-android.1", 1000201), ("1.1.0-beta.01-android.1", 1009951), ("1.1.0-rc.01-android.1", 1009981),
                       ("1.1.0-beta.1-android.01", 1009951), ("1.0.2.01-android.1", 1000221)]:
        for shell in shells:
            rc, out = check.run(name, code, 0, shell)
            expect("versionName %r with versionCode %d is refused under %s" % (name, code, " ".join(shell)),
                   rc == 1 and "FAIL: versionName '%s' is not a supported" % name in out and "ok: version " not in out)
    # The checker and the builder must agree, at both ends of every range and one step past it.
    pairs = [("1.1.0", b) for b in (1, 20, 21)] + [("0.12.1", 2)]
    pairs += [("1.1.0.%d" % w, b) for w in (1, 9) for b in (1, 3, 4)]
    pairs += [("1.1.0-beta.%d" % n, b) for n in (1, 2, 10, 11) for b in (1, 3, 4)]
    pairs += [("1.1.0-rc.%d" % n, b) for n in (1, 6, 7) for b in (1, 3, 4)]

    def both(pair):
        name, code = "%s-android.%d" % pair, built_code(*pair)
        return name, code, *check.run(name, code if code is not None else 1)

    differ = []
    with ThreadPoolExecutor(4) as pool:
        results = list(pool.map(both, pairs))
    for name, code, rc, out in results:
        if (rc == 0) != (code is not None) or (code is None and "is not a supported" not in out):
            differ.append("%s: the builder says %s, the check: %s" % (name, code, [l for l in out.splitlines() if "version" in l]))
    expect("the check and build-apk.sh agree on %d versions" % len(pairs) + "".join("\n  " + x for x in differ), not differ)


def main():
    failures = []

    def expect(label, condition):
        print(("ok   " if condition else "FAIL ") + label)
        if not condition:
            failures.append(label)

    with tempfile.TemporaryDirectory() as d:
        d = Path(d)
        app = "    E: application (line=15)\n"
        flag = "      A: android:allowNativeHeapPointerTagging(0x01010603)=(type 0x12)"
        for label, tree, accepted in [
            ("fast-memory cores can start with the compiled heap policy", app + flag + "0x0\n", True),
            ("default heap tagging would break fast-memory fault addresses", app, False),
            ("explicit heap tagging is refused", app + flag + "0xffffffff\n", False),
            ("a child activity cannot opt the application out", app + "      E: activity (line=16)\n" + flag + "0x0\n", False),
        ]:
            run = subprocess.run([sys.executable, "-I", str(AUDIT.with_name("native-heap-policy.py"))], input=tree, text=True, capture_output=True)
            expect(label, (run.returncode == 0) == accepted)
        expect("an old Make cache is relinked for 16 KB devices with matching source evidence", rebuild_old_make_cache(d))
        expect("a release APK can only be built from the public export, before creating any output", release_builder_requires_public_tree(d))
        make_apk(d / "good.apk")
        rc, out = audit(d / "good.apk", "--max-bytes", "30000000")
        expect("a 16 KB aligned APK with sources named passes", rc == 0 and "FAIL" not in out)
        make_apk(d / "old.apk", align=4096)
        rc, out = audit(d / "old.apk")
        expect("4 KB aligned libraries are refused, naming the library", rc == 1 and "libmgba_libretro.so" in out and "16 KB" in out)
        make_apk(d / "skew.apk", skew=4096)
        rc, out = audit(d / "skew.apk")
        expect("a segment whose offset and address disagree is refused", rc == 1 and "modulo" in out)
        make_apk(d / "nosrc.apk", source=False)
        rc, out = audit(d / "nosrc.apk")
        expect("a build without ANDROID_RELEASE_SOURCES=1 is refused", rc == 1 and "ANDROID_RELEASE_SOURCES=1" in out)
        make_apk(d / "hash.apk", core_hash_ok=False)
        rc, out = audit(d / "hash.apk")
        expect("cores.json that disagrees with a packed library is refused", rc == 1 and "disagree" in out)
        make_apk(d / "abi.apk", abi="armeabi-v7a")
        rc, out = audit(d / "abi.apk")
        expect("another ABI folder is refused", rc == 1)
        make_apk(d / "rom.apk", rom=True)
        rc, out = audit(d / "rom.apk")
        expect("a game inside the APK is refused", rc == 1 and "games or BIOS" in out)
        for extension in ["cdi", "gdi", "m3u"]:
            make_apk(d / "disc.apk", extra={"assets/game." + extension: b"disc"})
            rc, out = audit(d / "disc.apk")
            expect("a Sega disc or playlist inside the APK is refused: " + extension,
                   rc == 1 and "games or BIOS" in out)
        make_apk(d / "odd.apk", stored_at_odd_offset=True)
        rc, out = audit(d / "odd.apk")
        expect("a stored library off the 16 KB zip boundary is refused", rc == 1 and "boundary" in out)
        make_apk(d / "stray.apk", extra={"lib/arm64-v8a/libextra_libretro.so": elf(16384)})
        rc, out = audit(d / "stray.apk")
        expect("a core library that cores.json does not list is refused", rc == 1 and "does not list" in out)
        make_apk(d / "orphan.apk", extra={"lib/arm64-v8a/libsevenz_rust2-c81096977621ba81.so": elf(16384)})
        rc, out = audit(d / "orphan.apk")
        expect("an orphaned dependency library outside the app and cores is refused", rc == 1 and "libsevenz_rust2" in out)
        make_apk(d / "nested-app.apk", extra={"lib/arm64-v8a/nested/libpocket_handheld.so": elf(16384)})
        rc, out = audit(d / "nested-app.apk")
        expect("a nested app library path is refused even with an approved basename", rc == 1 and "nested/libpocket_handheld.so" in out)
        make_apk(d / "nested-core.apk", extra={"lib/arm64-v8a/nested/libmgba_libretro.so": elf(16384)})
        rc, out = audit(d / "nested-core.apk")
        expect("a nested core library path is refused even with an approved basename", rc == 1 and "nested/libmgba_libretro.so" in out)
        with zipfile.ZipFile(d / "good.apk") as zin, zipfile.ZipFile(d / "dup-lib.apk", "w", zipfile.ZIP_DEFLATED) as zout:
            for item in zin.infolist():
                zout.writestr(item, zin.read(item.filename))
            zout.writestr("lib/arm64-v8a/libmgba_libretro.so", elf(16384))
        rc, out = audit(d / "dup-lib.apk")
        expect("duplicate native library ZIP entries at an allowed path are refused", rc == 1 and "duplicate native library" in out)
        make_apk(d / "nolist.apk", licences=False)
        rc, out = audit(d / "nolist.apk")
        expect("an APK without the licence list of its cores is refused", rc == 1 and "CORES.tsv" in out and "licence texts missing" in out)
        make_apk(d / "nonotice.apk", notices=False)
        rc, out = audit(d / "nonotice.apk")
        expect("a core without any licence text is refused", rc == 1 and "licence texts missing from the APK for ['mgba']" in out)
        make_apk(d / "nooffer.apk")
        with zipfile.ZipFile(d / "nooffer.apk") as zin, zipfile.ZipFile(d / "nooffer2.apk", "w") as zout:
            for item in zin.infolist():
                if item.filename != "assets/licences/SOURCE-OFFER.txt":
                    zout.writestr(item, zin.read(item.filename))
        rc, out = audit(d / "nooffer2.apk")
        expect("an APK without the written source offer is refused", rc == 1 and "SOURCE-OFFER.txt is missing" in out)
        with zipfile.ZipFile(d / "good.apk") as zin, zipfile.ZipFile(d / "nofonts.apk", "w", zipfile.ZIP_DEFLATED) as zout:
            for item in zin.infolist():
                if not item.filename.startswith("assets/fonts/"):
                    zout.writestr(item, zin.read(item.filename))
        rc, out = audit(d / "nofonts.apk")
        expect("an APK without the Chinese font files is refused", rc == 1 and "NotoSansSC-Regular-CJK.otf" in out)
        rc, out = audit(d / "good.apk", "--max-bytes", "100")
        expect("an APK over the size limit is refused", rc == 1 and "size" in out)
        # Since 0.5.x every core of the lock is in the APK (release-check.sh passes --lock): one left out, or one
        # offered as a download again, is refused.
        (d / "lock-mgba.json").write_text(json.dumps({"cores": [{"id": "mgba"}]}))
        (d / "lock-more.json").write_text(json.dumps({"cores": [{"id": "mgba"}, {"id": "mupen64plus_next"}]}))
        rc, out = audit(d / "good.apk", "--lock", str(d / "lock-mgba.json"))
        expect("an APK with every core of the lock and no download passes", rc == 0 and "every core of lock-mgba.json is in the APK" in out)
        rc, out = audit(d / "good.apk", "--lock", str(d / "lock-more.json"))
        expect("a core of the lock left out of the APK is refused", rc == 1 and "missing from the APK: ['mupen64plus_next']" in out)
        make_apk(d / "offers.apk", extra={"assets/core-downloads.json": json.dumps({"packages": [{"core": "mupen64plus_next"}]})})
        rc, out = audit(d / "offers.apk", "--lock", str(d / "lock-mgba.json"))
        expect("a core offered as a download is refused", rc == 1 and "offered as downloads instead of bundled: ['mupen64plus_next']" in out)
        make_apk(d / "empty-offer.apk", extra={"assets/core-downloads.json": json.dumps({"packages": []})})
        rc, out = audit(d / "empty-offer.apk", "--lock", str(d / "lock-mgba.json"))
        expect("an empty download list is fine", rc == 0)
        packing = subprocess.run([sys.executable, str(AUDIT.with_name("test-package-cores.py"))], capture_output=True, text=True)
        expect("APK, optional downloads and release source patches match the lock" + ("" if packing.returncode == 0 else ":\n" + packing.stderr[-1500:]),
               packing.returncode == 0)
        (d / "src").mkdir()
        rc, out = audit(d / "good.apk", "--sources", str(d / "src"))
        expect("a missing source archive is refused", rc == 1 and "source archive missing" in out)
        (d / "src" / "mgba-x.tar.gz").write_bytes(b"not the recorded archive")
        rc, out = audit(d / "good.apk", "--sources", str(d / "src"))
        expect("a source archive with another hash is refused", rc == 1 and "source archive missing or changed" in out)
        make_apk(d / "psp-missing.apk", psp=True)
        rc, out = audit(d / "psp-missing.apk")
        expect("PSP without its dialog fonts, atlases and tables is refused", rc == 1 and "PPSSPP system assets" in out)
        psp = {name: b"pinned asset" for name in ["compat.ini", "ppge_atlas.zim", "flash0/font/ltn0.pgf", "lang/en_US.ini"]}
        make_apk(d / "psp-complete.apk", psp=True, psp_assets=psp, psp_revision="facf1f401c5fe1cf56c66463352c80ec1f2f7419")
        rc, out = audit(d / "psp-complete.apk")
        expect("PSP 2.0.2 with its verified system assets (no vfpu/) passes", rc == 0 and "PPSSPP system assets" in out)
        make_apk(d / "psp-202-vfpu.apk", psp=True, psp_assets={**psp, "vfpu/vfpu_sin_lut8192.dat": b"legacy"}, psp_revision="facf1f401c5fe1cf56c66463352c80ec1f2f7419")
        rc, out = audit(d / "psp-202-vfpu.apk")
        expect("PSP 2.0.2 with stray legacy vfpu/ asset is refused", rc == 1 and "PPSSPP system assets" in out)
        make_apk(d / "psp-1204-novfpu.apk", psp=True, psp_assets=psp, psp_revision="fa50bb1976065c4f8b1b47af227d367fe9771555")
        rc, out = audit(d / "psp-1204-novfpu.apk")
        expect("PSP 1.20.4 without vfpu/ asset is refused", rc == 1 and "PPSSPP system assets" in out)
        make_apk(d / "psp-1204-vfpu.apk", psp=True, psp_assets={**psp, "vfpu/vfpu_sin_lut8192.dat": b"legacy"}, psp_revision="fa50bb1976065c4f8b1b47af227d367fe9771555")
        rc, out = audit(d / "psp-1204-vfpu.apk")
        expect("PSP 1.20.4 with vfpu/ asset passes", rc == 0 and "PPSSPP system assets" in out)
        make_apk(d / "psp-damaged.apk", psp=True, psp_assets=psp, extra={"assets/system/PPSSPP/compat.ini": b"damaged"})
        rc, out = audit(d / "psp-damaged.apk")
        expect("a damaged PSP system asset is refused", rc == 1 and "PPSSPP system assets" in out)
        for name in ["assets/system/PPSSPP/lang/README.md", "assets/system/PPSSPP/shaders/smiley_16x16_rgba.bin"]:
            make_apk(d / "psp-fake-resource.apk", psp=True, psp_assets=psp, extra={name: b"a ROM disguised as a resource"})
            rc, out = audit(d / "psp-fake-resource.apk")
            expect("an unpinned file at %s is still refused" % name, rc == 1 and "games or BIOS" in out)
        version_checks(d, expect)
        (d / "gate").mkdir()
        symbol_checks(d, expect)
        # the store listing
        def listing(tree, code="40001"):
            r = subprocess.run([sys.executable, "-I", str(LISTING), str(tree), code], capture_output=True, text=True)
            return r.returncode, r.stdout
        tree = d / "tree"
        en = tree / "fastlane/metadata/android/en-US"
        (en / "changelogs").mkdir(parents=True)
        (en / "images/phoneScreenshots").mkdir(parents=True)
        (en / "title.txt").write_text("pocket-ui\n")
        (en / "short_description.txt").write_text("A shelf for retro games.\n")
        (en / "full_description.txt").write_text("Text.\n")
        (en / "changelogs/40001.txt").write_text("First preview.\n")
        for n in ("1.png", "2.png"):
            (en / "images/phoneScreenshots" / n).write_bytes(b"\x89PNG\r\n\x1a\n" + bytes(8) + struct.pack(">II", 1280, 720) + bytes(100))
        rc, out = listing(tree)
        expect("a complete store listing passes", rc == 0 and "FAIL" not in out)
        rc, out = listing(tree, "40002")
        expect("a versionCode without its changelog file is refused", rc == 1 and "40002.txt is missing" in out)
        (en / "short_description.txt").write_text("x" * 81)
        rc, out = listing(tree)
        expect("a short description over 80 characters is refused", rc == 1 and "short description" in out)
        (en / "short_description.txt").write_text("ok")
        (en / "images/phoneScreenshots/2.png").unlink()
        rc, out = listing(tree)
        expect("fewer than two screenshots are refused", rc == 1 and "screenshots" in out)
        (en / "images/phoneScreenshots/2.png").write_bytes(b"\x89PNG\r\n\x1a\n" + bytes(8) + struct.pack(">II", 2000, 720))
        rc, out = listing(tree)
        expect("a screenshot wider than 1280 px is refused", rc == 1 and "2.png" in out)
    if failures:
        print("%d check(s) failed" % len(failures))
        return 1
    print("release-check tests: ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
