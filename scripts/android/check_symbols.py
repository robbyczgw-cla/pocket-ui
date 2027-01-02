#!/usr/bin/env python3
"""Every native library of an APK must load on the oldest Android we promise (minSdk 26, Android 8.0).

    check_symbols.py APK [--ndk DIR] [--api N]

Android's linker refuses a whole library for one symbol that nothing on the device defines: `memfd_create` is in bionic from
API 30, so an app library that referenced it did not start on Android 8, 9 and 10. The build does not notice, its link is
happy with whatever the libraries were compiled against. So every .so in the APK is read here: each strong undefined symbol
must be exported by one of the libraries it names (DT_NEEDED) in the NDK's stubs for API N, or in the APK's lib/ folder
(the only place Android looks for them; a .so elsewhere is checked too but provides nothing).
Weak symbols may be missing (the code asks before it calls). Also refused, for the same reason: relative relocations packed
as RELR, which the linkers before API 30 do not apply.

Prints `ok: ...` / `FAIL: ...` lines; exit 0 = every library loads, 1 = one would not, 2 = usage or no NDK (never a pass).
NDK: --ndk, else ANDROID_NDK_HOME, else the version scripts/android/build-apk.sh uses, under ANDROID_HOME.
"""
import os
import struct
import sys
import zipfile
from pathlib import Path

NDK_VERSION = "27.2.12479018"
# Loaded into every app process, so a library finds them without naming them.
ALWAYS = ("libc.so", "libm.so", "libdl.so")
SHT_DYNAMIC, SHT_DYNSYM = 6, 11
DT_NEEDED, DT_RELR, DT_ANDROID_RELR = 1, 36, 0x6FFFE000
STB_GLOBAL, STB_WEAK = 1, 2


class Elf:
    """What the linker reads of an AArch64 ELF64: the libraries it names, what it imports and exports."""

    def __init__(self, data):
        if data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1:
            raise ValueError("not a 64-bit little-endian ELF")
        if struct.unpack_from("<H", data, 18)[0] != 183:
            raise ValueError("not AArch64")
        shoff, = struct.unpack_from("<Q", data, 0x28)
        shentsize, shnum = struct.unpack_from("<HH", data, 0x3A)
        sections = [struct.unpack_from("<IIQQQQIIQQ", data, shoff + i * shentsize) for i in range(shnum)]
        self.needed, self.imports, self.exports, self.relr = [], set(), set(), False
        symbols = False
        for _, kind, _, _, offset, size, link, _, _, _ in sections:
            if kind not in (SHT_DYNAMIC, SHT_DYNSYM):
                continue
            strings = sections[link][4]

            def name(at):
                return data[strings + at:data.index(b"\0", strings + at)].decode("utf-8", "replace")

            if kind == SHT_DYNAMIC:
                for tag, value in struct.iter_unpack("<QQ", data[offset:offset + size]):
                    if tag == DT_NEEDED:
                        self.needed.append(name(value))
                    elif tag in (DT_RELR, DT_ANDROID_RELR):
                        self.relr = True
            else:
                symbols = True
                for st_name, info, other, shndx, _, _ in struct.iter_unpack("<IBBHQQ", data[offset:offset + size]):
                    bind = info >> 4
                    if not st_name:
                        continue
                    if shndx == 0 and bind == STB_GLOBAL:
                        self.imports.add(name(st_name))
                    elif shndx != 0 and bind in (STB_GLOBAL, STB_WEAK, 10) and other & 3 in (0, 3):
                        self.exports.add(name(st_name))
        if not symbols:
            raise ValueError("no dynamic symbol table (section headers removed?)")


def stubs(ndk, api):
    """The NDK's stub libraries for this API level, by name; None without an NDK."""
    for folder in sorted(Path(ndk).glob("toolchains/llvm/prebuilt/*/sysroot/usr/lib/aarch64-linux-android/%d" % api)):
        found = {p.name: p for p in folder.glob("*.so")}
        if "libc.so" in found:
            return found
    return None


def check(apk, system, api):
    """The problems of each library in the APK, and how many there are."""
    problems, packed, unreadable = [], {}, []
    with zipfile.ZipFile(apk) as z:
        names = sorted(n for n in z.namelist() if n.endswith(".so"))
        for n in names:
            try:
                packed[n] = Elf(z.read(n))
            except (ValueError, IndexError, struct.error) as e:
                unreadable.append("%s: %s" % (n, e))
    problems += unreadable
    by_name = {n.rsplit("/", 1)[-1]: e for n, e in packed.items() if n.startswith("lib/arm64-v8a/")}
    cache = {}

    def exports(library):
        if library in by_name:
            return by_name[library].exports
        if library not in system:
            return None
        if library not in cache:
            cache[library] = Elf(system[library].read_bytes()).exports
        return cache[library]

    for n, elf in packed.items():
        have = set()
        for library in dict.fromkeys(elf.needed + list(ALWAYS)):
            found = exports(library)
            if found is None:
                problems.append("%s: needs %s, which Android API %d does not give apps" % (n, library, api))
            else:
                have |= found
        missing = sorted(elf.imports - have)
        if missing:
            problems.append("%s: does not load on Android API %d, undefined there: %s" % (n, api, ", ".join(missing)))
        if elf.relr:
            problems.append("%s: packed relative relocations (RELR), which Android API %d does not apply" % (n, api))
    return problems, len(names)


def main(argv):
    args = list(argv)
    ndk = os.environ.get("ANDROID_NDK_HOME") or os.path.join(
        os.environ.get("ANDROID_HOME") or os.path.expanduser("~/Library/Android/sdk"), "ndk", NDK_VERSION)
    api = 26
    while len(args) >= 2 and ("--ndk" in args or "--api" in args):
        if "--ndk" in args:
            i = args.index("--ndk")
            ndk = args[i + 1]
        else:
            i = args.index("--api")
            api = int(args[i + 1])
        del args[i:i + 2]
    if len(args) != 1 or args[0].startswith("-"):
        print(__doc__, file=sys.stderr)
        return 2
    system = stubs(ndk, api)
    if system is None:
        print("FAIL: no NDK stubs for API %d under %s (set ANDROID_NDK_HOME)" % (api, ndk))
        return 2
    try:
        problems, count = check(args[0], system, api)
    except (OSError, zipfile.BadZipFile) as e:
        print("FAIL: %s: %s" % (args[0], e))
        return 1
    if not count:
        problems.append("no native library in the APK")
    for p in problems:
        print("FAIL: " + p)
    if not problems:
        print("ok: all %d native libraries find their symbols on Android API %d" % (count, api))
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
