#!/usr/bin/env python3
"""Fast pure-source and script guards (zero Cargo, runs in ~1-2 s).

Mirrors the Rust source-scanning and wrapper tests so defects fail in seconds before any
compilation or full test suite starts. The Rust tests remain as the second line of defense.

Usage:
    python3 -I scripts/source-guards.py [ROOT] [--self-test]
"""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET


def rust_lines(text: str) -> list[str]:
    """Match Rust str::lines() semantics (splits on \\n and \\r\\n only)."""
    if not text:
        return []
    parts = text.split("\n")
    if parts and parts[-1] == "":
        parts.pop()
    return [p[:-1] if p.endswith("\r") else p for p in parts]


def walk_rust_files(directory: Path) -> list[Path]:
    out: list[Path] = []
    if not directory.is_dir():
        return out
    for cur, dirs, files in os.walk(directory):
        dirs[:] = sorted(d for d in dirs if d not in ("target", "vendor", ".git"))
        for f in sorted(files):
            if f.endswith(".rs"):
                out.append(Path(cur) / f)
    return out


def read_raw(path: Path, raw_cache: dict[Path, bytes] | None = None) -> bytes | None:
    if raw_cache is not None and path in raw_cache:
        return raw_cache[path]
    try:
        data = path.read_bytes()
    except OSError:
        return None
    if raw_cache is not None:
        raw_cache[path] = data
    return data


# ---- 1. test_tmp_hygiene (mirrors tests/test_tmp_hygiene.rs) -------------------------------------------

def tmp_hygiene_findings(source: str, whole_file: bool) -> list[tuple[int, str, str]]:
    if "temp_dir()" not in source and "tempdir()" not in source and "mem::forget" not in source:
        return []
    lines = rust_lines(source)
    in_test = whole_file
    found: list[tuple[int, str, str]] = []
    for i, line in enumerate(lines):
        if not whole_file:
            if not in_test:
                opens = False
                if line.lstrip().startswith("#[cfg(test)]"):
                    for nxt in lines[i + 1:]:
                        nt = nxt.lstrip()
                        if nt.startswith("#["):
                            continue
                        if (nt.startswith("mod ") or nt.startswith("pub mod ")) and nt.rstrip().endswith("{"):
                            opens = True
                        break
                in_test = opens
                continue
            if line == "}":
                in_test = False
                continue
        trimmed = line.lstrip()
        if trimmed.startswith("//") or "test-tmp-ok" in line or (i > 0 and "test-tmp-ok" in lines[i - 1]):
            continue
        nxt_line = lines[i + 1] if i + 1 < len(lines) else ""
        two = f"{line} {nxt_line}"
        if "temp_dir()" in line and "process::id()" in two:
            found.append((
                i + 1,
                line.strip(),
                "a folder in the temp dir named by hand from the process id stays behind when the test fails or is killed",
            ))
        if "tempdir()" in line and (".keep()" in line or ".into_path()" in line):
            found.append((i + 1, line.strip(), "a kept tempdir is never removed"))
        if "mem::forget" in line and "temp" in two:
            found.append((i + 1, line.strip(), "a forgotten temp folder is never removed"))
    return found


def check_tmp_hygiene(root: Path, raw_cache: dict[Path, bytes] | None = None) -> list[str]:
    problems: list[str] = []
    for sub in ("tests", "src", "examples"):
        for file in walk_rust_files(root / sub):
            rel = file.relative_to(root).as_posix()
            if rel == "tests/test_tmp_hygiene.rs":
                continue
            raw = read_raw(file, raw_cache)
            if raw is None:
                continue
            if b"temp_dir()" not in raw and b"tempdir()" not in raw and b"mem::forget" not in raw:
                continue
            name = file.name
            whole = (
                (rel.startswith("tests/") and not rel.startswith("tests/common/"))
                or name in ("tests.rs", "testutil.rs")
                or name.endswith("_tests.rs")
            )
            source = raw.decode("utf-8", errors="replace")
            for line_no, text, why in tmp_hygiene_findings(source, whole):
                problems.append(f"{rel}:{line_no}: {text} ({why})")
    return problems


# ---- 2. canvas_pixels_by_hand (mirrors src/doc_checks.rs) ----------------------------------------------

def test_only_files(sources: list[Path], raw_cache: dict[Path, bytes] | None = None) -> set[Path]:
    out: set[Path] = set()
    for f in sources:
        raw = read_raw(f, raw_cache)
        if raw is None or b"#[cfg(test)]" not in raw:
            continue
        text = raw.decode("utf-8", errors="replace")
        name = f.name
        parent_posix = f.parent.as_posix()
        if name in ("main.rs", "lib.rs", "mod.rs") or parent_posix.endswith("/src/bin") or parent_posix == "src/bin":
            base_dir = f.parent
        else:
            base_dir = f.with_suffix("")
        lines = [l.strip() for l in rust_lines(text)]
        for i, l in enumerate(lines):
            if l != "#[cfg(test)]":
                continue
            explicit_path = None
            for nxt in lines[i + 1:]:
                if nxt.startswith('#[path = "') and nxt.endswith('"]'):
                    explicit_path = Path(os.path.normpath(f.parent / nxt[len('#[path = "'):-2]))
                elif nxt.startswith("#["):
                    continue
                else:
                    decl = nxt
                    if decl.startswith("pub(crate) "):
                        decl = decl[len("pub(crate) "):]
                    elif decl.startswith("pub "):
                        decl = decl[len("pub "):]
                    if decl.startswith("mod ") and decl.endswith(";"):
                        m = decl[4:-1]
                        if explicit_path is not None:
                            out.add(explicit_path)
                        else:
                            flat = Path(os.path.normpath(base_dir / f"{m}.rs"))
                            if flat.exists():
                                out.add(flat)
                            else:
                                out.add(Path(os.path.normpath(base_dir / m / "mod.rs")))
                    break
    return out


def without_tests_preserving_lines(text: str) -> str:
    """Strip #[cfg(test)] items and // comment lines while keeping 1-based original line numbers."""
    out: list[str] = []
    skip: int | None = None
    for l in rust_lines(text):
        t = l.strip()
        if skip is not None:
            if not t:
                out.append("")
                continue
            ind = len(l) - len(l.lstrip())
            if ind < skip:
                skip = None
            else:
                if ind == skip and not t.startswith("#[") and (t.endswith("}") or t.endswith(";") or t.endswith(",")):
                    skip = None
                out.append("")
                continue
        if t == "#[cfg(test)]":
            skip = len(l) - len(l.lstrip())
            out.append("")
            continue
        if not t.startswith("//"):
            out.append(l)
        else:
            out.append("")
    return "\n".join(out) + ("\n" if out else "")


def call_args(rest: str) -> list[str]:
    depth = 0
    start = 0
    args: list[str] = []
    for i, ch in enumerate(rest):
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            if depth == 0:
                args.append(rest[start:i])
                return args
            depth -= 1
        elif ch == "," and depth == 0:
            args.append(rest[start:i])
            start = i + 1
    return args


def canvas_pixel_findings_in_file(name: str, text: str, bufs: set[str], guards: set[str]) -> list[str]:
    if (
        ".buf[" not in text
        and ".shade_rect(" not in text
        and ".darken_rect(" not in text
        and ".design()" not in text
        and ".design_area(" not in text
    ):
        return []
    wrong: list[str] = []
    code = without_tests_preserving_lines(text)
    if ".buf[" in code and name not in bufs:
        pos = code.find(".buf[")
        line_no = code[:pos].count("\n") + 1
        wrong.append(f"{name}:{line_no}: `.buf[` (paint through the Canvas calls, or `pixels_mut` with `stride`)")
    if name != "src/gfx.rs":
        for call in (".shade_rect(", ".darken_rect("):
            start = 0
            while True:
                at = code.find(call, start)
                if at == -1:
                    break
                start = at + len(call)
                args = call_args(code[start:])
                if len(args) > 3 and args[3].strip() == "1":
                    line_no = code[:at].count("\n") + 1
                    wrong.append(
                        f"{name}:{line_no}: `{call.lstrip('.')}..., 1, ...)`: a 1 px shaded row; "
                        f"paint the rows as one with `shade_rows`"
                    )
        if name not in guards:
            for token in (".design()", ".design_area("):
                pos = code.find(token)
                if pos != -1:
                    line_no = code[:pos].count("\n") + 1
                    wrong.append(
                        f"{name}:{line_no}: a design guard (`design()`/`design_area()`): paint it natively instead"
                    )
                    break
    return wrong


def check_canvas_pixels(root: Path, raw_cache: dict[Path, bytes] | None = None) -> list[str]:
    shape_file = root / "tests/code-shape.txt"
    if not shape_file.is_file():
        return []
    text = shape_file.read_text(encoding="utf-8")
    bufs: set[str] = set()
    guards: set[str] = set()
    for l in rust_lines(text):
        if not l.startswith("only "):
            continue
        rest = l[len("only "):]
        if "\t" not in rest:
            continue
        k, f = rest.split("\t", 1)
        if k == ".buf[":
            bufs.add(f.strip())
        elif k == "guard":
            guards.add(f.strip())
    if "src/gfx.rs" not in bufs:
        return ["tests/code-shape.txt:1: `only .buf[\\tsrc/gfx.rs` is missing"]
    sources = [Path(os.path.normpath(p)) for p in walk_rust_files(root / "src")]
    tests = test_only_files(sources, raw_cache)
    wrong: list[str] = []
    for f in sources:
        if f in tests:
            continue
        raw = read_raw(f, raw_cache)
        if raw is None:
            continue
        if (
            b".buf[" not in raw
            and b".shade_rect(" not in raw
            and b".darken_rect(" not in raw
            and b".design()" not in raw
            and b".design_area(" not in raw
        ):
            continue
        name = f.relative_to(root).as_posix()
        wrong.extend(canvas_pixel_findings_in_file(name, raw.decode("utf-8", errors="replace"), bufs, guards))
    return wrong


# ---- 3. shelf_space_off (mirrors tests/shelf_space_off.rs:68) ------------------------------------------

def check_shelf_space(root: Path, raw_cache: dict[Path, bytes] | None = None) -> list[str]:
    problems: list[str] = []
    setup = root / "src/setup.rs"
    if setup.is_file():
        raw = read_raw(setup, raw_cache)
        if raw is not None and b"shelf_space" in raw:
            for i, line in enumerate(rust_lines(raw.decode("utf-8", errors="replace")), 1):
                if "shelf_space" in line:
                    problems.append(f"src/setup.rs:{i}: src/setup.rs must not touch Shelf space")
                    break
    src_dir = root / "src"
    if src_dir.is_dir():
        for p in sorted(src_dir.iterdir()):
            if not p.is_file() or p.suffix != ".rs" or p.name in ("app_crate.rs", "shelf_space.rs"):
                continue
            raw = read_raw(p, raw_cache)
            if raw is None or b".switch_on(" not in raw:
                continue
            txt = raw.decode("utf-8", errors="replace")
            pos = txt.find(".switch_on(")
            line_no = txt[:pos].count("\n") + 1
            problems.append(f"src/{p.name}:{line_no}: Shelf space switched on outside Settings")
    return problems


# ---- 4. PLATFORMS.md & custom themes i18n (mirrors ambient_leds & custom_themes_and_bezels) ------------

def check_platforms_and_themes(root: Path) -> list[str]:
    problems: list[str] = []
    pdoc = root / "docs/PLATFORMS.md"
    if pdoc.is_file():
        txt = pdoc.read_text(encoding="utf-8", errors="replace")
        for needle, label in (
            ("`leds`", "`leds`"),
            ("Cover & console", "Cover & console ambient LEDs"),
            ("candlelight", "Desk charge candlelight"),
            ("themes/*.json", "custom themes (themes/*.json)"),
            ("WCAG AA", "WCAG AA contrast guard"),
            ("frames/", "community bezels (frames/)"),
        ):
            if needle not in txt:
                problems.append(f"docs/PLATFORMS.md:1: missing required documentation for {label}")
    langs = ("de", "es", "fr", "it", "ja", "ko", "pt", "vi", "zh")
    i18n_dir = root / "assets/i18n"
    if i18n_dir.is_dir() and all((i18n_dir / f"{lang}.tsv").is_file() for lang in langs):
        keys = (
            "Themes & bezels",
            "Custom themes",
            "Community bezels",
            "No transparent game window found in this PNG.",
            "Theme saved with automatic contrast fixes.",
        )
        for lang in langs:
            tsv_path = i18n_dir / f"{lang}.tsv"
            lines = rust_lines(tsv_path.read_text(encoding="utf-8", errors="replace"))
            present = {l.split("\t", 1)[0] for l in lines if "\t" in l and not l.startswith("#")}
            for key in keys:
                if key not in present:
                    problems.append(f"assets/i18n/{lang}.tsv:1: missing translation for '{key}'")
    return problems


# ---- 5. Public texts & i18n dashes (mirrors src/doc_checks.rs) -----------------------------------------

def lines_with_disallowed_dashes(text: str) -> list[tuple[int, str]]:
    if "\u2014" not in text and "\u2013" not in text:
        return []
    bad: list[tuple[int, str]] = []
    for idx, line in enumerate(rust_lines(text)):
        if "\u2014" not in line and "\u2013" not in line:
            continue
        hit = False
        n = len(line)
        for i, c in enumerate(line):
            if c == "\u2014":
                hit = True
                break
            if c == "\u2013":
                prev_c = line[i - 1] if i > 0 else None
                next_c = line[i + 1] if i + 1 < n else None
                numeric_range = (
                    (prev_c is not None and prev_c.isascii() and prev_c.isdigit()
                     and next_c is not None and next_c.isascii() and next_c.isdigit())
                    or (prev_c == "}" and next_c == "{")
                )
                if not numeric_range:
                    hit = True
                    break
        if hit:
            bad.append((idx + 1, line))
    return bad


def public_exclude_rules(root: Path) -> list[str]:
    out: list[str] = []
    for rel, only_private in (("scripts/public-exclude.txt", False), ("scripts/public-allow-docs.txt", True)):
        p = root / rel
        if not p.is_file():
            continue
        for l in rust_lines(p.read_text(encoding="utf-8", errors="replace")):
            item = l.split("#", 1)[0].strip()
            if not item:
                continue
            if only_private:
                if item.startswith("private "):
                    out.append(item[len("private "):].strip())
            else:
                out.append(item)
    return out


def is_public_excluded(rel: str, rules: list[str]) -> bool:
    for rule in rules:
        if rule.endswith("/"):
            if rel.startswith(rule):
                return True
        elif "*" in rule:
            pre, suf = rule.split("*", 1)
            if rel.startswith(pre) and rel.endswith(suf):
                return True
        elif rel == rule:
            return True
    return False


def check_dashes(root: Path) -> list[str]:
    excludes = public_exclude_rules(root)
    md_files: set[Path] = set()
    for p in root.iterdir():
        if p.is_file() and p.suffix == ".md":
            md_files.add(p)
    for sub in ("docs", "assets"):
        d = root / sub
        if d.is_dir():
            for p in d.rglob("*.md"):
                if p.is_file():
                    md_files.add(p)
    user_dir = root / "docs/user"
    if user_dir.is_dir():
        for p in user_dir.iterdir():
            if p.is_file() and p.suffix == ".inc":
                md_files.add(p)

    bad: list[str] = []
    em_b = "\u2014".encode("utf-8")
    en_b = "\u2013".encode("utf-8")
    for file in sorted(md_files):
        rel = file.relative_to(root).as_posix()
        if is_public_excluded(rel, excludes):
            continue
        raw = file.read_bytes()
        if em_b not in raw and en_b not in raw:
            continue
        txt = raw.decode("utf-8", errors="replace")
        if rel == "CHANGELOG.md":
            in_unreleased = False
            buf_lines: list[str] = []
            offset = 0
            for idx, line in enumerate(rust_lines(txt)):
                if line.startswith("## ["):
                    if line.startswith("## [Unreleased]"):
                        in_unreleased = True
                        offset = idx
                    elif in_unreleased:
                        break
                if in_unreleased:
                    buf_lines.append(line)
            for n, line in lines_with_disallowed_dashes("\n".join(buf_lines)):
                bad.append(f"{rel}:{offset + n}: disallowed dash in public text: {line.strip()[:100]}")
            continue
        for n, line in lines_with_disallowed_dashes(txt):
            bad.append(f"{rel}:{n}: disallowed dash in public text: {line.strip()[:100]}")

    i18n_dir = root / "assets/i18n"
    if i18n_dir.is_dir():
        for tsv in sorted(i18n_dir.glob("*.tsv")):
            raw = tsv.read_bytes()
            if em_b not in raw and en_b not in raw:
                continue
            rel = tsv.relative_to(root).as_posix()
            for idx, line in enumerate(rust_lines(raw.decode("utf-8", errors="replace")), 1):
                if line.startswith("#"):
                    continue
                if lines_with_disallowed_dashes(line):
                    bad.append(f"{rel}:{idx}: disallowed dash in translation table: {line.strip()[:100]}")
    return bad


# ---- 6. Android manifest & packaging (mirrors tests/android_suite.rs pure checks) ----------------------

ANDROID_NS = "{http://schemas.android.com/apk/res/android}"


def check_android_manifest(root: Path) -> list[str]:
    manifest_path = root / "android/AndroidManifest.xml"
    if not manifest_path.is_file():
        return []
    problems: list[str] = []
    android_dir = root / "android"

    xml_files = [manifest_path]
    res_dir = android_dir / "res"
    if res_dir.is_dir():
        xml_files.extend(sorted(res_dir.rglob("*.xml")))
    manifest_root = None
    for xf in xml_files:
        rel = xf.relative_to(root).as_posix()
        try:
            tree = ET.parse(xf)
            if xf == manifest_path:
                manifest_root = tree.getroot()
        except ET.ParseError as exc:
            problems.append(f"{rel}:{exc.position[0]}: malformed XML: {exc}")
    if manifest_root is None:
        return problems

    manifest_text = manifest_path.read_text(encoding="utf-8", errors="replace")

    v31 = android_dir / "res/values-v31/styles.xml"
    if v31.is_file():
        v31_txt = v31.read_text(encoding="utf-8", errors="replace")
        pos = v31_txt.find('name="PocketTheme"')
        end = v31_txt.find("</style>", pos) if pos != -1 else -1
        pocket = v31_txt[pos:end] if pos != -1 and end != -1 else ""
        if 'windowSplashScreenAnimatedIcon">@drawable/splash_mark' not in pocket:
            problems.append("android/res/values-v31/styles.xml:1: PocketTheme missing splash_mark icon")
        if 'windowSplashScreenBackground">#000000' not in pocket:
            problems.append("android/res/values-v31/styles.xml:1: PocketTheme missing #000000 splash background")
    v_base = android_dir / "res/values/styles.xml"
    if v_base.is_file():
        if "@drawable/splash_window" not in v_base.read_text(encoding="utf-8", errors="replace"):
            problems.append("android/res/values/styles.xml:1: missing @drawable/splash_window")

    not_required = {
        el.attrib.get(f"{ANDROID_NS}name", "")
        for el in manifest_root.iter("uses-feature")
        if el.attrib.get(f"{ANDROID_NS}required") == "false"
    }
    for feat in ("android.hardware.touchscreen", "android.software.leanback", "android.hardware.gamepad"):
        if feat not in not_required:
            problems.append(f"android/AndroidManifest.xml:1: {feat} must have android:required=\"false\"")
    app_el = manifest_root.find("application")
    if app_el is None or app_el.attrib.get(f"{ANDROID_NS}banner") != "@drawable/tv_banner":
        problems.append("android/AndroidManifest.xml:1: application missing android:banner=\"@drawable/tv_banner\"")
    banner = android_dir / "res/drawable-xhdpi/tv_banner.png"
    if banner.is_file():
        raw = banner.read_bytes()
        if len(raw) < 24 or raw[:8] != b"\x89PNG\r\n\x1a\n" or struct.unpack(">II", raw[16:24]) != (320, 180):
            problems.append("android/res/drawable-xhdpi/tv_banner.png:1: must be a 320x180 PNG")
    else:
        problems.append("android/res/drawable-xhdpi/tv_banner.png:1: missing Android TV banner")

    leanback = []
    for tag in ("activity", "activity-alias"):
        for act in manifest_root.iter(tag):
            for cat in act.iter("category"):
                if cat.attrib.get(f"{ANDROID_NS}name") == "android.intent.category.LEANBACK_LAUNCHER":
                    leanback.append(f"{act.attrib.get(f'{ANDROID_NS}name', '')} -> {act.attrib.get(f'{ANDROID_NS}targetActivity', '')}")
    if leanback != [".PocketActivity -> .HandheldActivity"]:
        problems.append(f"android/AndroidManifest.xml:1: LEANBACK_LAUNCHER expected ['.PocketActivity -> .HandheldActivity'], got {leanback}")

    intents_path = android_dir / "java/xyz/pocketui/app/EmulatorIntents.java"
    keys_path = android_dir / "java/xyz/pocketui/app/EmulatorKeys.java"
    if intents_path.is_file() and keys_path.is_file():
        intents = intents_path.read_text(encoding="utf-8", errors="replace")
        keys = keys_path.read_text(encoding="utf-8", errors="replace")

        def recipes(profile: str) -> list[str]:
            marker = f'case "{profile}": return'
            s = intents.find(marker)
            if s == -1:
                return []
            e = intents.find("};", s)
            body = intents[s:e] if e != -1 else intents[s:]
            return [part.split('"', 1)[0] for part in body.split('{"')[1:]]

        ps2 = recipes("ps2")
        for req in ("com.armsx2", "come.nanodata.armsx2", "xyz.aethersx2.android"):
            if req not in ps2:
                problems.append(f"android/java/xyz/pocketui/app/EmulatorIntents.java:1: ps2 missing {req}")
        if all(r in ps2 for r in ("com.armsx2", "come.nanodata.armsx2", "xyz.aethersx2.android")):
            if not (ps2.index("com.armsx2") < ps2.index("xyz.aethersx2.android")
                    and ps2.index("come.nanodata.armsx2") < ps2.index("xyz.aethersx2.android")):
                problems.append("android/java/xyz/pocketui/app/EmulatorIntents.java:1: ARMSX2 must precede NetherSX2")

        want_n64 = [
            "io.github.gopher64.gopher64",
            "com.joeysretro.joey64",
            "org.mupen64plusae.v3.fzurita.pro",
            "org.mupen64plusae.v3.fzurita",
            "org.mupen64plusae.v3.alpha",
            "com.retroarch.aarch64",
            "com.retroarch",
            "com.retroarch.ra32",
        ]
        if recipes("n64") != want_n64:
            problems.append("android/java/xyz/pocketui/app/EmulatorIntents.java:1: n64 recipe list drifted")

        s = intents.find("private static String[][] apps(")
        e = intents.find("default: return", s) if s != -1 else -1
        body = intents[s:e] if s != -1 and e != -1 else ""
        packages = sorted({part.split('", ', 1)[0] for part in body.split('{"')[1:] if '", ' in part})
        if len(packages) < 12:
            problems.append(f"android/java/xyz/pocketui/app/EmulatorIntents.java:1: failed to parse apps() ({len(packages)})")
        for pkg in packages:
            if f'<package android:name="{pkg}"/>' not in manifest_text:
                problems.append(f"android/AndroidManifest.xml:1: {pkg} missing from <queries>")
            if f'"{pkg}"' not in keys:
                problems.append(f"android/java/xyz/pocketui/app/EmulatorKeys.java:1: {pkg} missing from EmulatorKeys.APPS")

    vname = manifest_root.attrib.get(f"{ANDROID_NS}versionName", "")
    vcode_str = manifest_root.attrib.get(f"{ANDROID_NS}versionCode", "")
    try:
        vcode = int(vcode_str)
        ver_s, build_s = vname.split("-android.", 1)
        parts = [int(x) for x in ver_s.split(".")]
        build_n = int(build_s)
        expected_code = parts[0] * 1_000_000 + parts[1] * 10_000 + parts[2] * 100 + build_n
        if len(parts) != 3 or not (1 <= build_n < 100) or vcode != expected_code:
            problems.append(f"android/AndroidManifest.xml:1: versionCode {vcode} does not match {vname} (expected {expected_code})")
    except (ValueError, IndexError):
        problems.append(f"android/AndroidManifest.xml:1: invalid versionName={vname!r} / versionCode={vcode_str!r}")

    package = "xyz.pocketui.app"
    if f'package="{package}"' not in manifest_text:
        problems.append(f"android/AndroidManifest.xml:1: package is not {package}")
    pkg_dir = android_dir / "java" / package.replace(".", "/")
    if pkg_dir.is_dir():
        classes = [p for p in sorted(pkg_dir.iterdir()) if p.is_file()]
        if len(classes) < 2:
            problems.append(f"android/java/{package.replace('.', '/')}:1: expected Java classes")
        for cls in classes:
            if not cls.read_text(encoding="utf-8", errors="replace").startswith(f"package {package};"):
                problems.append(f"{cls.relative_to(root).as_posix()}:1: missing `package {package};`")
        all_java = [
            p for p in (android_dir / "java").rglob("*")
            if p.is_file() and not p.relative_to(root).as_posix().startswith("android/java/moe/shizuku/")
        ]
        if len(all_java) != len(classes):
            extra = [p.relative_to(root).as_posix() for p in all_java if p not in classes]
            problems.append(f"android/java:1: unexpected files outside {package}: {extra[:5]}")
    mangled = f"Java_{package.replace('.', '_')}_"
    natives = 0
    for rel_native in ("android/handheld/app_android.rs", "android/player/src/player.rs"):
        np = root / rel_native
        if not np.is_file():
            continue
        ntxt = np.read_text(encoding="utf-8", errors="replace")
        for idx, line in enumerate(rust_lines(ntxt), 1):
            if 'extern "system" fn ' in line:
                fn_name = line.split('extern "system" fn ', 1)[1].split("(", 1)[0]
                if not fn_name.startswith(mangled):
                    problems.append(f"{rel_native}:{idx}: {fn_name} does not start with {mangled}")
                natives += 1
    if natives < 10:
        problems.append(f"android/handheld/app_android.rs:1: expected >=10 JNI functions, found {natives}")
    build_apk = root / "scripts/android/build-apk.sh"
    if build_apk.is_file():
        btxt = build_apk.read_text(encoding="utf-8", errors="replace")
        if f"android/java/{package.replace('.', '/')}/*.java" not in btxt:
            problems.append("scripts/android/build-apk.sh:1: does not compile android/java/xyz/pocketui/app/*.java")

    handheld_pos = manifest_text.find('android:name=".HandheldActivity"')
    alias_pos = manifest_text.find('<activity-alias android:name=".PocketActivity"')
    if alias_pos == -1 or handheld_pos == -1 or alias_pos <= handheld_pos:
        problems.append("android/AndroidManifest.xml:1: .PocketActivity alias must follow .HandheldActivity")
    else:
        alias_end = manifest_text.find("</activity-alias>", alias_pos)
        if alias_end == -1:
            problems.append("android/AndroidManifest.xml:1: unterminated .PocketActivity alias")
        else:
            alias_blk = manifest_text[alias_pos:alias_end]
            if 'android:targetActivity=".HandheldActivity"' not in alias_blk:
                problems.append("android/AndroidManifest.xml:1: .PocketActivity must target .HandheldActivity")
            home_filters = [f for f in alias_blk.split("<intent-filter>") if "category.HOME" in f]
            if not home_filters or not ("action.MAIN" in home_filters[0] and "category.DEFAULT" in home_filters[0]):
                problems.append("android/AndroidManifest.xml:1: .PocketActivity HOME filter needs MAIN and DEFAULT")
            if "category.LAUNCHER" not in alias_blk:
                problems.append("android/AndroidManifest.xml:1: .PocketActivity missing category.LAUNCHER")
    for act_name, need_single, forbid_home in ((".HandheldActivity", True, False), (".PlayerActivity", False, True)):
        ap = manifest_text.find(f'android:name="{act_name}"')
        if ap == -1:
            problems.append(f"android/AndroidManifest.xml:1: missing {act_name}")
            continue
        rest = manifest_text[ap:]
        # Match tests/android_suite.rs: prefer closing </activity> before self-closing />.
        end = rest.find("</activity>")
        if end == -1:
            end = rest.find("/>")
        if end == -1:
            problems.append(f"android/AndroidManifest.xml:1: unterminated {act_name}")
            continue
        blk = rest[:end]
        if need_single and "singleTask" not in blk:
            problems.append(f"android/AndroidManifest.xml:1: {act_name} must be singleTask")
        if forbid_home and "category.HOME" in blk:
            problems.append(f"android/AndroidManifest.xml:1: {act_name} must not have category.HOME")
    if app_el is None or app_el.attrib.get(f"{ANDROID_NS}hasFragileUserData") != "true":
        problems.append("android/AndroidManifest.xml:1: application missing android:hasFragileUserData=\"true\"")
    mvp_doc = root / "docs/user/android-mvp.md"
    if mvp_doc.is_file() and "Keep app data" not in mvp_doc.read_text(encoding="utf-8", errors="replace"):
        problems.append("docs/user/android-mvp.md:1: missing uninstall save-retention instruction ('Keep app data')")

    return problems


def check_android_build_apk(root: Path) -> list[str]:
    build_apk = root / "scripts/android/build-apk.sh"
    if not build_apk.is_file() or not (root / "android/AndroidManifest.xml").is_file():
        return []
    problems: list[str] = []
    base_env = {k: v for k, v in os.environ.items() if not k.startswith("ANDROID_")}
    with tempfile.TemporaryDirectory(prefix="pui-apk-guard-") as td:
        none = Path(td) / "none"
        none.mkdir()
        p = subprocess.run(
            ["bash", str(build_apk)],
            cwd=root,
            env={**base_env, "ANDROID_SIGNING_DIR": str(none), "ANDROID_BUILD_KEY_CHECK_ONLY": "1"},
            capture_output=True, text=True, timeout=15,
        )
        if p.returncode == 0 or "no signing key" not in p.stderr:
            problems.append("scripts/android/build-apk.sh:1: missing signing key must fail with guidance")
        if any(none.iterdir()):
            problems.append("scripts/android/build-apk.sh:1: key check must not create files in empty dir")
        (none / "release.jks").write_bytes(b"")
        (none / "store-password").write_bytes(b"")
        p2 = subprocess.run(
            ["bash", str(build_apk)],
            cwd=root,
            env={**base_env, "ANDROID_SIGNING_DIR": str(none), "ANDROID_BUILD_KEY_CHECK_ONLY": "1"},
            capture_output=True, text=True, timeout=15,
        )
        if p2.returncode != 0:
            problems.append(f"scripts/android/build-apk.sh:1: folder with signing key refused: {p2.stderr.strip()}")
        fresh = Path(td) / "fresh"
        fresh.mkdir()
        p3 = subprocess.run(
            ["bash", str(build_apk)],
            cwd=root,
            env={**base_env, "ANDROID_SIGNING_DIR": str(fresh), "ANDROID_BUILD_KEY_CHECK_ONLY": "1", "ANDROID_ALLOW_NEW_KEY": "1"},
            capture_output=True, text=True, timeout=15,
        )
        if p3.returncode != 0:
            problems.append(f"scripts/android/build-apk.sh:1: ANDROID_ALLOW_NEW_KEY=1 refused: {p3.stderr.strip()}")

    cases = [
        ("0.11.0", None, "0.11.0-android.1", 110_001),
        ("0.11.0", "20", "0.11.0-android.20", 110_020),
        ("0.11.0.1", None, "0.11.0.1-android.1", 110_021),
        ("0.11.0.1", "2", "0.11.0.1-android.2", 110_022),
        ("0.11.1-beta.1", None, "0.11.1-beta.1-android.1", 110_051),
        ("0.11.1-beta.1", "2", "0.11.1-beta.1-android.2", 110_052),
        ("0.11.1-beta.2", None, "0.11.1-beta.2-android.1", 110_054),
        ("0.11.1-beta.10", None, "0.11.1-beta.10-android.1", 110_078),
        ("0.11.1-rc.1", None, "0.11.1-rc.1-android.1", 110_081),
        ("0.11.1-rc.2", None, "0.11.1-rc.2-android.1", 110_084),
        ("0.11.1", None, "0.11.1-android.1", 110_101),
        ("0.12.0-beta.1", None, "0.12.0-beta.1-android.1", 119_951),
        ("0.12.0", None, "0.12.0-android.1", 120_001),
    ]
    bad_vers = ("0.11", "v0.11.1", "0.11.1-alpha.1", "0.11.1-beta.0", "0.11.1-beta.11", "0.11.1-rc.7", "0.11.1+dev", "0.11.1-rc1", "0.11.0.0", "0.11.0.1.1")
    bad_builds = (("0.11.0", "0"), ("0.11.0", "21"), ("0.11.0", "51"), ("0.11.0.1", "4"), ("0.11.1-beta.1", "4"), ("0.11.1-rc.1", "4"))

    def run_dry(ver: str, build: str | None) -> tuple[int, str, str]:
        env = {**base_env, "ANDROID_ALLOW_NEW_KEY": "1", "ANDROID_VERSION_DRY_RUN": "1", "ANDROID_VERSION": ver}
        if build is not None:
            env["ANDROID_BUILD"] = build
        p = subprocess.run(["bash", str(build_apk)], cwd=root, env=env, capture_output=True, text=True, timeout=15)
        return p.returncode, p.stdout, p.stderr

    with ThreadPoolExecutor(max_workers=8) as pool:
        good_futs = [(case, pool.submit(run_dry, case[0], case[1])) for case in cases]
        bad_v_futs = [(v, pool.submit(run_dry, v, None)) for v in bad_vers]
        bad_b_futs = [(vb, pool.submit(run_dry, vb[0], vb[1])) for vb in bad_builds]
        prev = 0
        for (ver, build, want_name, want_code), fut in good_futs:
            rc, out, err = fut.result()
            want = f"android manifest dry-run: {want_name} ({want_code})"
            if rc != 0 or want not in out or want_code <= prev:
                problems.append(f"scripts/android/build-apk.sh:1: dry-run failed for {ver}/{build}: {out.strip()} {err.strip()}")
                break
            prev = want_code
        for bad, fut in bad_v_futs:
            rc, _, _ = fut.result()
            if rc == 0:
                problems.append(f"scripts/android/build-apk.sh:1: malformed version {bad} must be refused")
                break
        for (ver, build), fut in bad_b_futs:
            rc, _, _ = fut.result()
            if rc == 0:
                problems.append(f"scripts/android/build-apk.sh:1: out-of-range build {ver}-android.{build} must be refused")
                break
    return problems


# ---- 7. External pure script/C/JS guards (mirrors tests/dsperate_* & web_*_page.rs) --------------------

def check_dsperate_gpu_scale(root: Path, cc_override: str | None = None) -> list[str]:
    header = root / "scripts/dsperate/gpu_scale.h"
    if not header.is_file():
        return ["scripts/dsperate/gpu_scale.h:1: missing required header"]
    cc = shutil.which("cc") if cc_override is None else cc_override
    if not cc:
        return ["scripts/dsperate/gpu_scale.h:1: missing C compiler (cc) in PATH"]
    src = f"""#include "{header.as_posix()}"
#include <stdio.h>
int main(void) {{
    struct {{ unsigned wanted; int on; unsigned raster; unsigned want; const char* what; }} c[] = {{
        {{2, 1, 4, 2, "Vulkan raster at 2x"}},
        {{3, 1, 6, 3, "Vulkan raster at 3x"}},
        {{4, 1, 8, 4, "Vulkan raster at 4x"}},
        {{2, 1, 2, 1, "OpenGL ES raster: draws at 1x, so 1x"}},
        {{3, 1, 4, 1, "a raster at another factor than asked: 1x"}},
        {{2, 0, 2, 1, "no GPU raster: the CPU at 1x"}},
        {{1, 1, 2, 1, "Original"}},
        {{0, 1, 2, 1, "nothing chosen"}},
        {{5, 1, 10, 1, "more than the row offers"}},
    }};
    int bad = 0;
    for (unsigned i = 0; i < sizeof c / sizeof *c; i++) {{
        unsigned got = dsperate_effective_scale(c[i].wanted, c[i].on, c[i].raster);
        if (got != c[i].want) {{ printf("%s: got %u, want %u\\n", c[i].what, got, c[i].want); bad = 1; }}
    }}
    return bad;
}}
"""
    with tempfile.TemporaryDirectory(prefix="pui-dsperate-scale-") as td:
        cfile = Path(td) / "check.c"
        exe = Path(td) / "check"
        cfile.write_text(src, encoding="utf-8")
        try:
            c = subprocess.run([cc, str(cfile), "-o", str(exe)], capture_output=True, text=True, timeout=20)
        except (OSError, subprocess.TimeoutExpired) as exc:
            return [f"scripts/dsperate/gpu_scale.h:1: C compiler failed to run: {exc}"]
        if c.returncode != 0:
            msg = (c.stderr or c.stdout).strip()[:200] or f"exit {c.returncode}"
            return [f"scripts/dsperate/gpu_scale.h:1: C compile failed (exit {c.returncode}): {msg}"]
        try:
            r = subprocess.run([str(exe)], capture_output=True, text=True, timeout=15)
        except (OSError, subprocess.TimeoutExpired) as exc:
            return [f"scripts/dsperate/gpu_scale.h:1: check executable failed to run: {exc}"]
        if r.returncode != 0:
            lines = [line for line in (r.stdout + "\n" + r.stderr).splitlines() if line.strip()]
            if not lines:
                return [f"scripts/dsperate/gpu_scale.h:1: check executable exited with status {r.returncode}"]
            return [f"scripts/dsperate/gpu_scale.h:1: {line}" for line in lines[:8]]
    return []


def run_subcheck(root: Path, label: str, cmd: list[str], timeout_s: int = 30) -> list[str]:
    try:
        p = subprocess.run(cmd, cwd=root, capture_output=True, text=True, timeout=timeout_s, errors="replace")
    except subprocess.TimeoutExpired:
        return [f"{label}: timed out after {timeout_s} s"]
    except OSError as exc:
        return [f"{label}: cannot execute: {exc}"]
    if p.returncode == 0:
        return []
    lines = [l for l in (p.stdout + "\n" + p.stderr).splitlines() if l.strip()]
    tail = lines[-6:] if lines else [f"exit {p.returncode}"]
    return [f"{label}: {tail[0]}", *[f"  {l}" for l in tail[1:]]]


def run_all_guards(root: Path) -> list[tuple[str, list[str]]]:
    # Tier 1: pure in-process Python source scans (shared raw cache, ~0.2-0.5 s). Fail fast before subprocesses.
    raw_cache: dict[Path, bytes] = {}
    tier1: list[tuple[str, object]] = [
        ("tmp-hygiene", lambda: check_tmp_hygiene(root, raw_cache)),
        ("canvas-pixels", lambda: check_canvas_pixels(root, raw_cache)),
        ("shelf-space", lambda: check_shelf_space(root, raw_cache)),
        ("platforms-doc", lambda: check_platforms_and_themes(root)),
        ("dashes", lambda: check_dashes(root)),
        ("android-manifest", lambda: check_android_manifest(root)),
    ]
    failures: list[tuple[str, list[str]]] = []
    for name, fn in tier1:
        errs = fn()
        if errs:
            failures.append((name, errs))
    if failures:
        return failures

    # Tier 2: fast external script/C/Node guards in parallel (~1-2 s).
    jobs: list[tuple[str, object]] = [
        ("dsperate-gpu-scale", lambda: check_dsperate_gpu_scale(root)),
        ("android-build-apk", lambda: check_android_build_apk(root)),
    ]

    if (root / "tests/dsperate_package.py").is_file():
        jobs.append(("dsperate-package", lambda: run_subcheck(root, "tests/dsperate_package.py", ["python3", "-I", "tests/dsperate_package.py"])))

    for name, script, extra in (
        ("systems-gen", "scripts/systems-gen.py", ["--check"]),
        ("devices-gen", "scripts/devices-gen.py", ["--check"]),
        ("game-profiles-gen", "scripts/game-profiles-gen.py", ["--check"]),
        ("curator-audit", "scripts/curator-audit.py", ["--check"]),
        ("check-changelog", "scripts/check-changelog.py", ["--no-vetoed"]),
    ):
        if (root / script).is_file():
            jobs.append((name, lambda s=script, a=extra: run_subcheck(root, s, ["python3", "-I", s, *a])))

    node = shutil.which("node")
    if node:
        js_cases = (
            ("phone-upload-js", "tests/phone_upload_page.js", ["assets/phone-upload/app.js"]),
            ("web-customize-js", "tests/web_customize_page.js", ["src/web/page/app.js", "src/web/page/customize.js"]),
            ("web-media-update-js", "tests/web_media_update_page.js", ["src/web/page/media-update.js"]),
            ("web-mobile-polish-js", "tests/web_mobile_polish.js", ["."]),
            ("web-page-texts-js", "tests/web_page_texts.js", [
                "src/web/page/app.js", "src/web/page/cover-diagnostics.js", "src/web/page/table.js", "src/web/page/lens.js",
            ]),
            ("web-upload-pieces-js", "tests/web_upload_pieces.js", ["src/web/page/app.js", "src/web/page/saves.js"]),
            ("web-saves-js", "tests/web_saves_page.js", ["src/web/page/saves.js"]),
        )
        for name, script, args in js_cases:
            if (root / script).is_file() and all((root / a).exists() for a in args):
                jobs.append((name, lambda s=script, a=args: run_subcheck(root, s, [node, s, *a])))

    with ThreadPoolExecutor(max_workers=min(8, max(1, len(jobs)))) as pool:
        futs = [(name, pool.submit(fn)) for name, fn in jobs]
        for name, fut in futs:
            errs = fut.result()
            if errs:
                failures.append((name, errs))
    return failures


# ---- Self-tests with counterexamples (parity proof against the Rust tests) -----------------------------

def self_test() -> int:
    # 1. tmp_hygiene counterexamples (identical to tests/test_tmp_hygiene.rs)
    old_world = (
        '    let tmp = std::env::temp_dir().join(format!("pui-rigs-{name}-{}", std::process::id()));\n'
        '    let _ = std::fs::remove_dir_all(&tmp);\n'
    )
    assert len(tmp_hygiene_findings(old_world, True)) == 1, "pid-named folder"
    two_lines = 'let dir = std::env::temp_dir().join(format!("h700-volume-{}-{}", std::process::id(),\n    nanos));'
    assert len(tmp_hygiene_findings(two_lines, True)) == 1, "two-line pid-named folder"
    kept = 'let dir = tempfile::Builder::new().prefix("pocketui-exit-guard-").tempdir().unwrap().keep();'
    assert len(tmp_hygiene_findings(kept, True)) == 1, "kept tempdir"
    into_p = 'let dir = tempfile::tempdir().unwrap().into_path();'
    assert len(tmp_hygiene_findings(into_p, True)) == 1, "into_path tempdir"
    forgot = 'let dir = tempfile::tempdir().unwrap();\nstd::mem::forget(temp_dir);'
    assert len(tmp_hygiene_findings(forgot, True)) == 1, "mem::forget temp"
    unit = (
        'fn product() { let p = std::env::temp_dir().join(format!("x-{}", std::process::id())); }\n'
        '#[cfg(test)]\nfn helper() {}\n'
        'fn product2() { let q = std::env::temp_dir().join(format!("z-{}", std::process::id())); }\n'
        '#[cfg(test)]\nmod tests {\n'
        ' fn t() { let d = std::env::temp_dir().join(format!("y-{}", std::process::id())); }\n'
        '}\n'
        'fn product3() { let r = std::env::temp_dir().join(format!("w-{}", std::process::id())); }\n'
    )
    uf = tmp_hygiene_findings(unit, False)
    assert len(uf) == 1 and uf[0][0] == 7, f"unit test block only: {uf}"
    good = (
        'let dir = tempfile::Builder::new().prefix("pui-rigs-").tempdir().unwrap();\n'
        'let ok = std::env::temp_dir().join("fixed-name-is-bounded");\n'
        'let kept = tempfile::tempdir().unwrap().keep(); // test-tmp-ok: removed at exit\n'
        '// test-tmp-ok: kept on purpose\n'
        'let kept2 = tempfile::tempdir().unwrap().keep();\n'
    )
    assert not tmp_hygiene_findings(good, True), f"unexpected findings in good: {tmp_hygiene_findings(good, True)}"

    # 2. canvas-pixels counterexamples (identical to src/doc_checks.rs)
    assert call_args("x, y + k, f(a, b), 1, pal().void, 3) more") == [
        "x", " y + k", " f(a, b)", " 1", " pal().void", " 3"
    ]
    bufs = {"src/gfx.rs"}
    guards: set[str] = set()
    bad_buf = "fn paint(c: &mut Canvas) {\n    c.buf[0] = 0;\n}\n"
    bf = canvas_pixel_findings_in_file("src/ui_bad.rs", bad_buf, bufs, guards)
    assert len(bf) == 1 and "src/ui_bad.rs:2:" in bf[0], bf
    assert not canvas_pixel_findings_in_file("src/gfx.rs", bad_buf, bufs, guards)

    bad_shade = "fn edge(c: &mut Canvas) {\n    // comment\n    c.shade_rect(x, y + k, f(a, b), 1, pal().void, 3);\n}\n"
    sf = canvas_pixel_findings_in_file("src/edge.rs", bad_shade, bufs, guards)
    assert len(sf) == 1 and "src/edge.rs:3:" in sf[0], sf
    bad_darken = "fn edge(c: &mut Canvas) {\n    c.darken_rect(0, y, w, 1, 40);\n}\n"
    df = canvas_pixel_findings_in_file("src/edge.rs", bad_darken, bufs, guards)
    assert len(df) == 1 and "src/edge.rs:2:" in df[0], df
    ok_shade = "fn edge(c: &mut Canvas) {\n    c.shade_rect(0, y, w, 2, 0, 40);\n}\n"
    assert not canvas_pixel_findings_in_file("src/edge.rs", ok_shade, bufs, guards)

    bad_guard = "fn draw(c: &mut Canvas) {\n    let _ = c.design();\n}\n"
    gf = canvas_pixel_findings_in_file("src/guard.rs", bad_guard, bufs, guards)
    assert len(gf) == 1 and "src/guard.rs:2:" in gf[0], gf
    bad_guard2 = "fn draw(c: &mut Canvas) {\n    let _ = c.design_area(0, 0, 10, 10);\n}\n"
    gf2 = canvas_pixel_findings_in_file("src/guard.rs", bad_guard2, bufs, guards)
    assert len(gf2) == 1 and "src/guard.rs:2:" in gf2[0], gf2

    in_test_only = (
        "fn ok() {}\n"
        "// c.buf[0] = 1;\n"
        "#[cfg(test)]\n"
        "mod tests {\n"
        "    fn t() {\n"
        "        c.buf[0] = 1;\n"
        "        c.shade_rect(0, 0, 10, 1, 0, 10);\n"
        "        let _ = c.design();\n"
        "    }\n"
        "}\n"
    )
    assert not canvas_pixel_findings_in_file("src/ok.rs", in_test_only, bufs, guards)

    # 3. dashes counterexamples (identical to src/doc_checks.rs)
    assert not lines_with_disallowed_dashes("Takes 2\u20135 min at 48\u201354 fps (1\u20133 players) or {a}\u2013{b}.")
    assert len(lines_with_disallowed_dashes("A sentence \u2014 with an em-dash.")) == 1
    assert len(lines_with_disallowed_dashes("A sentence \u2013 with an en-dash.")) == 1
    assert len(lines_with_disallowed_dashes("Wrong range 2\u20145 min.")) == 1

    # 4. end-to-end temp repo counterexamples (shelf_space, test_only_files, platforms-doc, dsperate-gpu-scale, xml)
    with tempfile.TemporaryDirectory(prefix="pui-source-guards-selftest-") as td:
        r = Path(td)
        (r / "src").mkdir()
        (r / "tests").mkdir()
        (r / "docs").mkdir()
        (r / "tests/code-shape.txt").write_text("only .buf[\tsrc/gfx.rs\n", encoding="utf-8")
        (r / "src/gfx.rs").write_text("fn f() { self.buf[0] = 0; }\n", encoding="utf-8")
        (r / "src/lib.rs").write_text("#[cfg(test)]\n#[path = \"helper_tests.rs\"]\nmod tests;\n", encoding="utf-8")
        (r / "src/helper_tests.rs").write_text("fn t() { c.buf[0] = 0; }\n", encoding="utf-8")
        assert not check_canvas_pixels(r), f"test-only #[path] file must be ignored: {check_canvas_pixels(r)}"
        (r / "src/bad.rs").write_text("fn b() { c.buf[0] = 0; }\n", encoding="utf-8")
        assert len(check_canvas_pixels(r)) == 1
        (r / "src/setup.rs").write_text("fn step() { let _ = shelf_space::on(); }\n", encoding="utf-8")
        assert len(check_shelf_space(r)) == 1
        (r / "src/other.rs").write_text("fn x() { s.switch_on(1); }\n", encoding="utf-8")
        assert len(check_shelf_space(r)) == 2
        (r / "docs/PLATFORMS.md").write_text("incomplete doc\n", encoding="utf-8")
        assert len(check_platforms_and_themes(r)) == 6
        (r / "android").mkdir()
        (r / "android/AndroidManifest.xml").write_text("<manifest><broken></manifest>", encoding="utf-8")
        assert any("malformed XML" in e for e in check_android_manifest(r))

        # AndroidManifest.xml: missing PlayerActivity and PlayerActivity with <meta-data /> before category.HOME must fail.
        valid_head = (
            '<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="xyz.pocketui.app">'
            '<application android:hasFragileUserData="true">'
            '<activity android:name=".HandheldActivity" android:launchMode="singleTask"><meta-data android:name="a" android:value="b" /></activity>'
            '<activity-alias android:name=".PocketActivity" android:targetActivity=".HandheldActivity">'
            '<intent-filter><action android:name="android.intent.action.MAIN" /><category android:name="android.intent.category.LAUNCHER" /></intent-filter>'
            '<intent-filter><action android:name="android.intent.action.MAIN" /><category android:name="android.intent.category.HOME" /><category android:name="android.intent.category.DEFAULT" /></intent-filter>'
            '</activity-alias>'
        )
        (r / "android/AndroidManifest.xml").write_text(valid_head + "</application></manifest>", encoding="utf-8")
        assert any("missing .PlayerActivity" in e for e in check_android_manifest(r)), "missing PlayerActivity must fail"
        player_with_home = (
            '<activity android:name=".PlayerActivity">'
            '<meta-data android:name="x" android:value="y" />'
            '<intent-filter><action android:name="android.intent.action.MAIN" /><category android:name="android.intent.category.HOME" /></intent-filter>'
            '</activity>'
        )
        (r / "android/AndroidManifest.xml").write_text(valid_head + player_with_home + "</application></manifest>", encoding="utf-8")
        assert any(".PlayerActivity must not have category.HOME" in e for e in check_android_manifest(r)), "PlayerActivity category.HOME after /> must fail"

        # dsperate gpu_scale.h: missing header, missing C compiler, and silent crash must all fail.
        assert any("missing required header" in e for e in check_dsperate_gpu_scale(r)), "missing header must fail"
        (r / "scripts/dsperate").mkdir(parents=True)
        (r / "scripts/dsperate/gpu_scale.h").write_text(
            "static unsigned dsperate_effective_scale(unsigned w, int on, unsigned r) { (void)on; (void)r; return w; }\n",
            encoding="utf-8",
        )
        assert any("missing C compiler" in e for e in check_dsperate_gpu_scale(r, cc_override="")), "missing cc must fail"
        if shutil.which("cc"):
            assert check_dsperate_gpu_scale(r), "broken gpu_scale.h must fail"
            (r / "scripts/dsperate/gpu_scale.h").write_text(
                "#include <stdlib.h>\nstatic unsigned dsperate_effective_scale(unsigned w, int on, unsigned r) { (void)w; (void)on; (void)r; abort(); }\n",
                encoding="utf-8",
            )
            crash_errs = check_dsperate_gpu_scale(r)
            assert crash_errs and any("exited with status" in e for e in crash_errs), f"crashing check must fail: {crash_errs}"

    print("source-guards: self-test ok")
    return 0


def main() -> int:
    args = sys.argv[1:]
    if "--self-test" in args:
        return self_test()
    root = Path(args[0]).resolve() if args else Path(__file__).resolve().parent.parent
    t0 = time.time()
    failures = run_all_guards(root)
    dt = time.time() - t0
    if failures:
        for name, errs in failures:
            for e in errs[:10]:
                print(f"[{name}] {e}")
            if len(errs) > 10:
                print(f"[{name}] ... +{len(errs) - 10} more")
        print(f"source-guards: FAIL ({sum(len(e) for _, e in failures)} finding(s), {dt:.2f} s)")
        return 1
    print(f"source-guards: ok ({dt:.2f} s)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
