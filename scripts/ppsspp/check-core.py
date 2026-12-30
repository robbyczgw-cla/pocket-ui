#!/usr/bin/env python3
"""Check built PPSSPP 2.0.2 libretro cores and staged assets (Brick/BaseOS Linux + Android).

Usage:
  python3 -I scripts/ppsspp/check-core.py --platform linux|android --so PATH \
    [--assets DIR] [--manifest PATH | --expected-assets 170] \
    [--compile-commands PATH] [--build-log PATH] \
    [--max-glibc 2.33] [--readelf readelf]

Exit 0 when every check passes, 1 on any check failure, 2 on invalid usage.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import struct
import subprocess
import sys
from pathlib import Path

EM_AARCH64 = 183
ET_DYN = 3
ANDROID_PAGE_ALIGN = 0x4000

REQUIRED_RETRO_EXPORTS = (
    "retro_init",
    "retro_run",
    "retro_serialize",
    "retro_unserialize",
    "retro_cheat_reset",
    "retro_cheat_set",
)
FORBIDDEN_DYNSYM_SUBSTRS = (
    "_ZN4xbrz",
    "GetAarch64Info",
    "_ZN19TextureScalerCommon9ScaleXBRZ",
)

LINUX_REQUIRED_NEEDED = frozenset({"libGLESv2.so.2", "libEGL.so.1"})
LINUX_ALLOWED_NEEDED = LINUX_REQUIRED_NEEDED | frozenset({
    "libm.so.6", "libc.so.6", "libpthread.so.0", "libdl.so.2", "librt.so.1",
})
LINUX_EXPLICIT_FORBIDDEN_NEEDED = (
    "libstdc++", "libz.so", "libgcc_s", "ld-linux-aarch64", "libpng",
    "libX11", "libvulkan", "libav", "libc++_shared",
)

ANDROID_REQUIRED_NEEDED = frozenset({
    "libGLESv2.so", "libEGL.so", "liblog.so", "libandroid.so", "libdl.so", "libm.so", "libc.so",
})
ANDROID_ALLOWED_NEEDED = ANDROID_REQUIRED_NEEDED | frozenset({"libOpenSLES.so"})
ANDROID_EXPLICIT_FORBIDDEN_NEEDED = (
    "libc++_shared", "libvulkan", "libstdc++", "libz.so", "libpng", "libav", "libX11",
)

REQUIRED_202_RUNTIME = (
    "compat.ini",
    "ppge_atlas.zim",
    "ppge_atlas.meta",
    "flash0/font/ltn0.pgf",
    "lang/en_US.ini",
    "shaders/smiley_16x16_rgba.bin",
)
NON_ROM_ASSET_HASHES = {
    "shaders/smiley_16x16_rgba.bin": "898a2064aeac496e82c18d9fa86547a69a069152154a6134ad12680623f0a0df",
    "lang/README.md": "5bce8cf4a2bd04da57dddfc2eacd27c9e01173baad2c1f3ed0d3a3859e4843d7",
}

HOST_PATH_RE = re.compile(r"/(?:home|Users|root)/")


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def parse_ver_tuple(ver: str) -> tuple[int, ...]:
    return tuple(int(x) for x in ver.split("."))


def run_readelf(readelf_bin: str, args: list[str], so: Path) -> str:
    proc = subprocess.run([readelf_bin, *args, str(so)], capture_output=True, text=True)
    if proc.returncode != 0:
        raise RuntimeError(f"{readelf_bin} {' '.join(args)} failed: {proc.stderr.strip()}")
    return proc.stdout


def parse_elf_header_and_loads(data: bytes) -> tuple[int, int, list[tuple[int, int, int]], list[int]]:
    if len(data) < 64 or data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1:
        raise ValueError("not a 64-bit little-endian ELF file")
    e_type, e_machine = struct.unpack_from("<HH", data, 16)
    phoff, = struct.unpack_from("<Q", data, 0x20)
    phentsize, phnum = struct.unpack_from("<HH", data, 0x36)
    loads: list[tuple[int, int, int]] = []
    stack_flags: list[int] = []
    for i in range(phnum):
        at = phoff + i * phentsize
        p_type, p_flags, p_offset, p_vaddr, _paddr, _filesz, _memsz, p_align = struct.unpack_from("<IIQQQQQQ", data, at)
        if p_type == 1:
            loads.append((p_align, p_offset, p_vaddr))
        elif p_type == 0x6474E551:
            stack_flags.append(p_flags)
    if not loads:
        raise ValueError("no PT_LOAD segments found")
    return e_type, e_machine, loads, stack_flags


def parse_dynamic(dyn_out: str) -> tuple[list[str], str, str, list[str]]:
    needed = re.findall(r"\(NEEDED\)\s+Shared library:\s+\[([^\]]+)\]", dyn_out)
    flags_m = re.search(r"\(FLAGS\)\s+(.+)", dyn_out)
    flags1_m = re.search(r"\(FLAGS_1\)\s+(.+)", dyn_out)
    rpaths = re.findall(r"\((?:RPATH|RUNPATH)\)\s+Library (?:rpath|runpath):\s+\[([^\]]+)\]", dyn_out)
    return (
        needed,
        flags_m.group(1).strip() if flags_m else "",
        flags1_m.group(1).strip() if flags1_m else "",
        rpaths,
    )


def parse_dynsyms(sym_out: str) -> tuple[set[str], set[str]]:
    defined_funcs: set[str] = set()
    all_defined: set[str] = set()
    for line in sym_out.splitlines():
        parts = line.split()
        if len(parts) < 8 or not parts[0].endswith(":"):
            continue
        sym_type, sym_bind, sym_ndx, sym_name = parts[3], parts[4], parts[6], parts[7]
        if sym_ndx == "UND":
            continue
        clean_name = sym_name.split("@", 1)[0]
        all_defined.add(clean_name)
        if sym_type == "FUNC" and sym_bind in ("GLOBAL", "WEAK"):
            defined_funcs.add(clean_name)
    return defined_funcs, all_defined


def load_manifest_file(path: Path) -> dict[str, tuple[int, str]]:
    entries: dict[str, tuple[int, str]] = {}
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        rel, size_s, digest = line.split("\t")
        entries[rel] = (int(size_s), digest)
    return entries


def check_assets(assets_dir: Path, expected_count: int | None, manifest_file: Path | None, ok, fail) -> None:
    if not assets_dir.is_dir():
        fail(f"assets directory missing: {assets_dir}")
        return
    symlinks: list[str] = []
    files: dict[str, Path] = {}
    vfpu_hits: list[str] = []
    debugger_hits: list[str] = []
    for p in sorted(assets_dir.rglob("*")):
        rel = p.relative_to(assets_dir).as_posix()
        top = rel.split("/", 1)[0]
        if top == "vfpu":
            vfpu_hits.append(rel)
        if top == "debugger":
            debugger_hits.append(rel)
        if p.is_symlink():
            symlinks.append(rel)
        elif p.is_file():
            files[rel] = p
    (ok if not symlinks else fail)(
        "assets contain no symlinks" if not symlinks else f"assets contain symlinks: {symlinks[:5]}"
    )
    (ok if not vfpu_hits else fail)(
        "assets omit vfpu/ (2.0.2 embeds VFPU tables)"
        if not vfpu_hits else f"assets still contain vfpu/ ({len(vfpu_hits)} entries, e.g. {vfpu_hits[:3]})"
    )
    (ok if not debugger_hits else fail)(
        "assets omit debugger/ (web debugger excluded)"
        if not debugger_hits else f"assets contain forbidden debugger/ ({len(debugger_hits)} entries, e.g. {debugger_hits[:3]})"
    )
    missing = [r for r in REQUIRED_202_RUNTIME if r not in files]
    (ok if not missing else fail)(
        f"all {len(REQUIRED_202_RUNTIME)} required PPSSPP 2.0.2 asset files present"
        if not missing else f"missing required assets: {missing}"
    )
    bad_hashes = []
    for rel, want in NON_ROM_ASSET_HASHES.items():
        if rel in files:
            got = sha256_file(files[rel])
            if got != want:
                bad_hashes.append(f"{rel} (got {got[:12]}, want {want[:12]})")
    (ok if not bad_hashes else fail)(
        "non-ROM suffix asset hashes match pinned 2.0.2 set"
        if not bad_hashes else f"unexpected asset hash(es): {bad_hashes}"
    )
    if manifest_file is not None:
        manifest = load_manifest_file(manifest_file)
        m_missing = sorted(set(manifest) - set(files))
        m_extra = sorted(set(files) - set(manifest))
        m_bad = []
        for rel, (want_bytes, want_sha) in sorted(manifest.items()):
            p = files.get(rel)
            if p is None:
                continue
            if p.stat().st_size != want_bytes or sha256_file(p) != want_sha:
                m_bad.append(rel)
        (ok if not m_missing and not m_extra and not m_bad else fail)(
            f"assets match manifest {manifest_file.name} ({len(manifest)} files)"
            if not m_missing and not m_extra and not m_bad
            else f"manifest mismatch: missing={m_missing[:5]} extra={m_extra[:5]} damaged={m_bad[:5]}"
        )
    elif expected_count is not None:
        (ok if len(files) == expected_count else fail)(
            f"asset file count matches expected {expected_count}"
            if len(files) == expected_count else f"asset file count is {len(files)}, expected {expected_count}"
        )


def check_compile_commands(cc_path: Path, ok, fail) -> None:
    if not cc_path.is_file():
        fail(f"compile_commands.json missing: {cc_path}")
        return
    entries = json.loads(cc_path.read_text(encoding="utf-8"))
    files_blob = "\n".join(str(e.get("file", "")) for e in entries)
    cmds_blob = "\n".join(str(e.get("command", "")) or " ".join(e.get("arguments", [])) for e in entries)
    for need in ("Core/MIPS/ARM64/Arm64IRJit.cpp", "ext/ffmpeg/libavcodec/atrac3plus.c"):
        (ok if need in files_blob else fail)(
            f"compile_commands.json includes {need}" if need in files_blob else f"compile_commands.json missing {need}"
        )
    for forbid, target in (("ext/xbrz/", files_blob), ("ext/cpu_features/", files_blob), ("-march=native", cmds_blob)):
        (ok if forbid not in target else fail)(
            f"compile_commands.json excludes {forbid}" if forbid not in target else f"compile_commands.json contains forbidden {forbid}"
        )


def check_build_log(log_path: Path, ok, fail) -> None:
    if not log_path.is_file():
        fail(f"build log missing: {log_path}")
        return
    text = log_path.read_text(encoding="utf-8", errors="replace")
    (ok if "Generating for ARMv8" in text else fail)(
        "build log confirms 'Generating for ARMv8'"
        if "Generating for ARMv8" in text else "build log missing 'Generating for ARMv8'"
    )


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Verify PPSSPP 2.0.2 Brick/BaseOS and Android artifacts")
    parser.add_argument("--platform", choices=("linux", "android"), required=True)
    parser.add_argument("--so", type=Path, required=True, help="Path to built ppsspp_libretro.so")
    parser.add_argument("--assets", type=Path, help="Optional staged PPSSPP system asset directory")
    parser.add_argument("--manifest", type=Path, help="Optional system-manifest-<pin>.tsv to verify --assets against")
    parser.add_argument("--expected-assets", type=int, default=170, help="Expected file count in --assets without --manifest (default 170)")
    parser.add_argument("--compile-commands", type=Path, help="Optional compile_commands.json path")
    parser.add_argument("--build-log", type=Path, help="Optional CMake build log path")
    parser.add_argument("--max-glibc", default="2.33", help="Max allowed GLIBC symbol version on Linux (default 2.33)")
    parser.add_argument("--readelf", default="readelf", help="readelf executable (e.g. llvm-readelf)")
    args = parser.parse_args(argv)

    problems: list[str] = []

    def ok(msg: str) -> None:
        print("ok: " + msg)

    def fail(msg: str) -> None:
        problems.append(msg)
        print("FAIL: " + msg)

    so = args.so
    if not so.is_file():
        fail(f"missing core binary: {so}")
        return 1

    data = so.read_bytes()
    so_sha = sha256_file(so)
    print(f"Checking [{args.platform}] {so} ({len(data)} bytes, sha256={so_sha})")

    try:
        e_type, e_machine, loads, stack_flags = parse_elf_header_and_loads(data)
    except (ValueError, struct.error) as exc:
        fail(f"invalid ELF: {exc}")
        return 1

    (ok if e_type == ET_DYN else fail)(f"ELF type is ET_DYN ({e_type})")
    (ok if e_machine == EM_AARCH64 else fail)(
        "ELF machine is EM_AARCH64 (183)" if e_machine == EM_AARCH64 else f"ELF machine is {e_machine}, expected EM_AARCH64 (183)"
    )

    try:
        dyn_out = run_readelf(args.readelf, ["-dW"], so)
        ver_out = run_readelf(args.readelf, ["-VW"], so)
        sym_out = run_readelf(args.readelf, ["--dyn-syms", "-W"], so)
    except RuntimeError as exc:
        fail(str(exc))
        return 1

    needed, _flags, flags1, rpaths = parse_dynamic(dyn_out)
    defined_funcs, all_defined = parse_dynsyms(sym_out)

    missing_exports = [n for n in REQUIRED_RETRO_EXPORTS if n not in defined_funcs]
    (ok if not missing_exports else fail)(
        f"all {len(REQUIRED_RETRO_EXPORTS)} required retro_* functions exported"
        if not missing_exports else f"missing required retro_* exports: {missing_exports}"
    )

    leaked_syms = sorted(s for s in all_defined if any(bad in s for bad in FORBIDDEN_DYNSYM_SUBSTRS))
    (ok if not leaked_syms else fail)(
        "no forbidden xBRZ / cpu_features symbols exported"
        if not leaked_syms else f"forbidden dynamic symbol(s) present: {leaked_syms[:8]}"
    )

    bad_rpaths = [rp for rp in rpaths if HOST_PATH_RE.search(rp)]
    (ok if not bad_rpaths else fail)(
        "no host build path in RPATH/RUNPATH" if not bad_rpaths else f"host path in RPATH/RUNPATH: {bad_rpaths}"
    )

    if args.platform == "linux":
        missing_needed = sorted(LINUX_REQUIRED_NEEDED - set(needed))
        extra_needed = sorted(set(needed) - LINUX_ALLOWED_NEEDED)
        bad_needed = sorted(
            lib for lib in needed if any(pat in lib for pat in LINUX_EXPLICIT_FORBIDDEN_NEEDED)
        )
        (ok if not missing_needed else fail)(
            f"DT_NEEDED includes {sorted(LINUX_REQUIRED_NEEDED)}"
            if not missing_needed else f"DT_NEEDED missing required GLES/EGL libs: {missing_needed}"
        )
        (ok if not extra_needed and not bad_needed else fail)(
            f"DT_NEEDED strictly allowed ({needed})"
            if not extra_needed and not bad_needed else f"forbidden/unexpected DT_NEEDED: {sorted(set(extra_needed) | set(bad_needed))} (all: {needed})"
        )

        glibc_vers = sorted(set(re.findall(r"GLIBC_([0-9]+(?:\.[0-9]+)+)", ver_out)), key=parse_ver_tuple)
        max_allowed = parse_ver_tuple(args.max_glibc)
        too_new = [v for v in glibc_vers if parse_ver_tuple(v) > max_allowed]
        if glibc_vers:
            (ok if not too_new else fail)(
                f"max GLIBC symbol version is {glibc_vers[-1]} (<= {args.max_glibc})"
                if not too_new else f"GLIBC version(s) exceed {args.max_glibc}: {[f'GLIBC_{v}' for v in too_new]}"
            )
        else:
            fail("no GLIBC version entries found")

        cxx_vers = sorted(set(re.findall(r"(?:GLIBCXX|CXXABI)_[0-9.]+", ver_out)))
        (ok if not cxx_vers else fail)(
            "no GLIBCXX/CXXABI dynamic runtime dependencies"
            if not cxx_vers else f"forbidden C++ runtime version(s): {cxx_vers}"
        )

        (ok if "NODELETE" in flags1 else fail)(
            "DF_1_NODELETE flag set (-Wl,-z,nodelete)"
            if "NODELETE" in flags1 else f"DF_1_NODELETE missing (FLAGS_1={flags1!r})"
        )
        exec_stack = any((fl & 1) != 0 for fl in stack_flags)
        (ok if not exec_stack else fail)("non-executable GNU_STACK" if not exec_stack else "GNU_STACK is executable")

    else:
        small_loads = [hex(a) for a, _o, _v in loads if a < ANDROID_PAGE_ALIGN]
        skew_loads = [hex(v) for a, o, v in loads if a >= ANDROID_PAGE_ALIGN and (o % a) != (v % a)]
        (ok if not small_loads and not skew_loads else fail)(
            f"all {len(loads)} PT_LOAD segments aligned >= 16 KB (0x4000)"
            if not small_loads and not skew_loads
            else f"16 KB alignment failure: small={small_loads}, skew={skew_loads}"
        )

        missing_needed = sorted(ANDROID_REQUIRED_NEEDED - set(needed))
        extra_needed = sorted(set(needed) - ANDROID_ALLOWED_NEEDED)
        bad_needed = sorted(
            lib for lib in needed if any(pat in lib for pat in ANDROID_EXPLICIT_FORBIDDEN_NEEDED)
        )
        (ok if not missing_needed else fail)(
            f"DT_NEEDED includes {sorted(ANDROID_REQUIRED_NEEDED)}"
            if not missing_needed else f"DT_NEEDED missing required Android libs: {missing_needed}"
        )
        (ok if not extra_needed and not bad_needed else fail)(
            f"DT_NEEDED strictly allowed ({needed})"
            if not extra_needed and not bad_needed else f"forbidden/unexpected DT_NEEDED: {sorted(set(extra_needed) | set(bad_needed))} (all: {needed})"
        )

        has_vk_ctx = any("VulkanContext" in s for s in all_defined)
        has_vk_rm = any("VulkanRenderManager" in s for s in all_defined)
        has_vk_create = any("vkCreateInstance" in s for s in all_defined)
        has_vk_libretro = any(("LibretroVulkanContext" in s or "LibretroVulkanPresentation" in s) for s in all_defined)
        vk_ok = has_vk_ctx and has_vk_rm and has_vk_create and has_vk_libretro
        (ok if vk_ok else fail)(
            "Vulkan backend symbols present in .dynsym (runtime dlopen, no libvulkan DT_NEEDED)"
            if vk_ok else (
                f"incomplete Vulkan backend symbols: VulkanContext={has_vk_ctx}, "
                f"VulkanRenderManager={has_vk_rm}, vkCreateInstance={has_vk_create}, "
                f"LibretroVulkan*={has_vk_libretro}"
            )
        )

    if args.assets is not None:
        check_assets(args.assets, args.expected_assets, args.manifest, ok, fail)
    if args.compile_commands is not None:
        check_compile_commands(args.compile_commands, ok, fail)
    if args.build_log is not None:
        check_build_log(args.build_log, ok, fail)

    if problems:
        print(f"RESULT: FAIL ({len(problems)} problem(s))")
        return 1
    print("RESULT: PASS")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
