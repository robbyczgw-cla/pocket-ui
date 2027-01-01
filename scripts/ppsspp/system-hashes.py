#!/usr/bin/env python3
"""PPSSPP system-file allowlist, per-pin manifests, and ownership hash table generator/checker.

  scripts/ppsspp/system-hashes.py --manifest PIN SOURCE [--out FILE]
  scripts/ppsspp/system-hashes.py --check-manifest PIN SOURCE [--file FILE]
  scripts/ppsspp/system-hashes.py --hashes V1204_SRC V202_SRC [--out FILE | --check FILE]

Reads the positive list from scripts/ppsspp/system-files.txt (single source of truth).
SOURCE may be a PPSSPP source tree (with assets/), a raw assets/ directory, or a source tarball (.tar.gz).
"""
from __future__ import annotations

import argparse
import fnmatch
import hashlib
import subprocess
import sys
import tarfile
from pathlib import Path, PurePosixPath

HERE = Path(__file__).resolve().parent
ALLOWLIST_PATH = HERE / "system-files.txt"
PIN_1204 = "fa50bb1976065c4f8b1b47af227d367fe9771555"
PIN_202 = "facf1f401c5fe1cf56c66463352c80ec1f2f7419"
RUNTIME_REQUIRED = (
    "compat.ini",
    "ppge_atlas.zim",
    "ppge_atlas.meta",
    "flash0/font/ltn0.pgf",
    "lang/en_US.ini",
)
VFPU_REQUIRED_1204 = ("vfpu/vfpu_asin_lut65536.dat",)


def load_allowlist(path: Path = ALLOWLIST_PATH) -> tuple[str, ...]:
    patterns = []
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        patterns.append(line)
    return tuple(patterns)


def matches_allowlist(rel: str, patterns: tuple[str, ...] | None = None) -> bool:
    parts = PurePosixPath(rel).parts
    if not parts or parts[0] == "debugger" or ".." in parts or rel.startswith("/"):
        return False
    if patterns is None:
        patterns = load_allowlist()
    for pat in patterns:
        if pat.endswith("/**"):
            prefix = pat[:-3]
            if rel.startswith(prefix + "/"):
                return True
        elif "*" in pat or "?" in pat:
            # Match within the same directory level (e.g. lang/*.ini does not recurse).
            pat_parts = PurePosixPath(pat).parts
            if len(parts) == len(pat_parts) and all(fnmatch.fnmatchcase(a, b) for a, b in zip(parts, pat_parts)):
                return True
        elif rel == pat:
            return True
    return False


def manifest_path(pin: str) -> Path:
    return HERE / f"system-manifest-{pin}.tsv"


def load_manifest(pin: str) -> dict[str, tuple[int, str]]:
    """Return {rel_posix: (bytes, sha256)} from scripts/ppsspp/system-manifest-<pin>.tsv."""
    path = manifest_path(pin)
    entries: dict[str, tuple[int, str]] = {}
    for lineno, raw in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) != 3:
            raise ValueError(f"{path}:{lineno}: expected 3 tab-separated columns")
        rel, size_s, digest = parts
        entries[rel] = (int(size_s), digest)
    return entries


def iter_source_assets(source: Path, *, all_files: bool = False) -> list[tuple[str, bytes]]:
    """Collect (rel_posix, data) from a PPSSPP git checkout, assets dir, or source tar.gz."""
    patterns = None if all_files else load_allowlist()
    items: list[tuple[str, bytes]] = []
    if source.is_dir():
        if (source / ".git").exists() and (source / "assets").is_dir():
            raw = subprocess.check_output(["git", "-C", str(source), "ls-files", "-z", "assets"])
            for entry in raw.split(b"\0"):
                if not entry:
                    continue
                p = source / entry.decode("utf-8")
                if not p.is_file() or p.is_symlink():
                    continue
                rel = p.relative_to(source / "assets").as_posix()
                if all_files or matches_allowlist(rel, patterns):
                    items.append((rel, p.read_bytes()))
        else:
            root = source / "assets" if (source / "assets").is_dir() else source
            for p in sorted(root.rglob("*")):
                if not p.is_file() or p.is_symlink():
                    continue
                rel = p.relative_to(root).as_posix()
                if PurePosixPath(rel).parts[0] == "debugger":
                    continue
                if all_files or matches_allowlist(rel, patterns):
                    items.append((rel, p.read_bytes()))
    else:
        with tarfile.open(source) as t:
            members = [m for m in t.getmembers() if m.isfile()]
            names = {m.name for m in members}
            prefix = next((p for p in ("assets/", "./assets/") if p + "ppge_atlas.zim" in names), None)
            if prefix is None:
                prefix = next(
                    (n[: -len("ppge_atlas.zim")] for n in sorted(names) if n.endswith("/assets/ppge_atlas.zim") and n.count("/") == 2),
                    "assets/",
                )
            for m in sorted(members, key=lambda m: m.name):
                if not m.name.startswith(prefix):
                    continue
                rel = m.name[len(prefix) :]
                if not rel or PurePosixPath(rel).parts[0] == "debugger":
                    continue
                if all_files or matches_allowlist(rel, patterns):
                    extracted = t.extractfile(m)
                    if extracted is not None:
                        items.append((rel, extracted.read()))
    items.sort(key=lambda row: row[0])
    return items


def format_manifest(pin: str, items: list[tuple[str, bytes]]) -> str:
    total = sum(len(data) for _, data in items)
    lines = [
        f"# PPSSPP system-file manifest for pin {pin} ({len(items)} files, {total} bytes)",
        "# path\tbytes\tsha256",
    ]
    for rel, data in items:
        lines.append(f"{rel}\t{len(data)}\t{hashlib.sha256(data).hexdigest()}")
    return "\n".join(lines) + "\n"


def format_hashes_table(v1204_src: Path, v202_src: Path) -> str:
    """Generate path\\tsha256\\tversion for every shipped version (1.20.4 full 178 + 2.0.2 curated 125)."""
    rows: list[tuple[str, str, str]] = []
    seen: set[tuple[str, str]] = set()
    for version, src, all_files in (("1.20.4", v1204_src, True), ("2.0.2", v202_src, False)):
        for rel, data in iter_source_assets(src, all_files=all_files):
            digest = hashlib.sha256(data).hexdigest()
            key = (rel, digest)
            if key not in seen:
                seen.add(key)
                rows.append((rel, digest, version))
    rows.sort(key=lambda r: (r[0], r[2], r[1]))
    lines = [
        "# Known shipped PPSSPP system files (generated by scripts/ppsspp/system-hashes.py)",
        "# path\tsha256\tversion",
    ]
    for rel, digest, version in rows:
        lines.append(f"{rel}\t{digest}\t{version}")
    return "\n".join(lines) + "\n"


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--manifest", nargs=2, metavar=("PIN", "SOURCE"), help="Write or print system-manifest-<PIN>.tsv")
    mode.add_argument("--check-manifest", nargs=2, metavar=("PIN", "SOURCE"), help="Verify system-manifest-<PIN>.tsv")
    mode.add_argument("--hashes", nargs=2, metavar=("V1204_SRC", "V202_SRC"), help="Generate or check ppsspp-system-hashes.tsv")
    parser.add_argument("--out", type=Path, help="Output file path")
    parser.add_argument("--file", type=Path, help="Manifest file to check (default: scripts/ppsspp/system-manifest-<PIN>.tsv)")
    parser.add_argument("--check", type=Path, help="Check generated hashes table against existing FILE")
    args = parser.parse_args(argv)

    if args.manifest:
        pin, src = args.manifest[0], Path(args.manifest[1])
        items = iter_source_assets(src, all_files=False)
        content = format_manifest(pin, items)
        out = args.out or manifest_path(pin)
        out.write_text(content, encoding="utf-8")
        print(f"wrote {out} ({len(items)} files, {sum(len(d) for _, d in items)} bytes)")
        return 0

    if args.check_manifest:
        pin, src = args.check_manifest[0], Path(args.check_manifest[1])
        target = args.file or manifest_path(pin)
        want = format_manifest(pin, iter_source_assets(src, all_files=False))
        got = target.read_text(encoding="utf-8")
        if got != want:
            print(f"FAIL: {target} differs from {src}", file=sys.stderr)
            return 1
        print(f"ok: {target.name} matches {src}")
        return 0

    if args.hashes:
        v1204_src, v202_src = Path(args.hashes[0]), Path(args.hashes[1])
        content = format_hashes_table(v1204_src, v202_src)
        if args.check:
            got = args.check.read_text(encoding="utf-8")
            if got != content:
                print(f"FAIL: {args.check} differs from generated hashes table", file=sys.stderr)
                return 1
            print(f"ok: {args.check} matches generated hashes table")
            return 0
        if args.out:
            args.out.write_text(content, encoding="utf-8")
            print(f"wrote {args.out}")
        else:
            sys.stdout.write(content)
        return 0

    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
