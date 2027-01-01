#!/usr/bin/env python3
"""Fail-closed merge-gate lane selector and allowlisted script-lane runner.

Selection modes:
  docs     Unembedded Markdown docs and translation bookkeeping notes.
  manual   Embedded user-guide pages under docs/user/ covered by doc_checks, i18n and manual unit tests.
  scripts  Non-critical allowlisted scripts with dedicated fast suites and no Rust references.
  full     Everything else, including mixed lanes, non-content changes, symlinks, embedded/Rust-read paths, and errors.
"""
import json
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import sys

# Known build-script outputs allowed in `OUT_DIR` when explicitly proved by analyzing build scripts.
_KNOWN_BUILD_OUT_FILES = frozenset({
    "screenscraper_dev.txt",
    "i18n-keys.zlib",
    "i18n-splash.rs",
    "i18n.key",
    "gamedb-web.bin",
})
_KNOWN_BUILD_OUT_PATTERNS = (
    re.compile(r"^i18n-\{(?:l|lang)\}\.zlib$"),
    re.compile(r"^\{lib\}\.key$"),
    re.compile(r"^lib\{lib\}\.a$"),
)
_SUSPICIOUS_BUILD_LITERAL = re.compile(r"(?:\.md\b|(^|/)docs(/|$)|readme|skip\.txt|notice\.md)", re.I)

_PP_FRONTEND = "deploy/paperplane/frontend"
_PP_BIN = f"{_PP_FRONTEND}/overlay/frontend/pocket-ui/app/hwroot/usr/bin"

_PP_SHELL_SCRIPTS = frozenset({
    f"{_PP_BIN}/brightness",
    f"{_PP_BIN}/nmcli",
    f"{_PP_BIN}/pactl",
    f"{_PP_BIN}/paperplane-suspend",
    f"{_PP_BIN}/systemctl",
    f"{_PP_BIN}/timedatectl",
    f"{_PP_BIN}/volume",
    f"{_PP_BIN}/wifictl",
})

_PP_ALLOWLIST = frozenset({
    f"{_PP_FRONTEND}/frontend.json",
    "scripts/test-paperplane.py",
}) | _PP_SHELL_SCRIPTS

_CHANGELOG_ALLOWLIST = frozenset({
    "scripts/check-changelog.py",
    "scripts/test-check-changelog.py",
    "scripts/changelog-published.txt",
})

_CURATOR_ALLOWLIST = frozenset({
    "scripts/curator-audit.py",
    "scripts/curator_data.py",
    "scripts/test-curator-data.py",
    "scripts/test-build-curatordb.py",
    "scripts/build-gamedb.py",
})

# Critical paths that must always run the full gate (saves, session shutdown, transfer, SSH, embedded XML).
SCRIPTS_ALWAYS_FULL = frozenset({
    "scripts/device_transfer.py",
    "scripts/test-device-transfer.py",
    f"{_PP_FRONTEND}/overlay/frontend/pocket-ui/start.sh",
    f"{_PP_BIN}/game-end",
    f"{_PP_FRONTEND}/overlay/frontend/pocket-ui/app/es_systems.cfg",
})

# Positive allowlist for the scripts lane. Any entry also embedded or referenced in Rust is forced back to "full".
SCRIPTS_ALLOWLIST = (
    _PP_ALLOWLIST
    | _CHANGELOG_ALLOWLIST
    | _CURATOR_ALLOWLIST
    | frozenset({
        "scripts/test-reader-inventory.py",
        "scripts/test-i18n-extract.py",
    })
)

_MANUAL_PAGE_RE = re.compile(r"^docs/user/[^/]+\.md(?:\.inc)?$")
# Manual pages exercised by integration suites outside the manual unit-test lane stay full.
_MANUAL_FULL_ONLY = frozenset({
    "docs/user/index.md",
    "docs/user/android-mvp.md",
})
_MANUAL_UNIT_READERS = frozenset({
    "doc_checks.rs",
    "document_check.rs",
    "manual.rs",
    "notice.rs",
    "report.rs",
    "systems_tests.rs",
    "i18n.rs",
})
_DOCS_UNIT_READERS = frozenset({
    "doc_checks.rs",
    "i18n.rs",
    "app_community.rs",
    "report.rs",
})
_GATE_TOOLS_RE = re.compile(
    r"^scripts/(?:gate[^/]*|test-gate[^/]*|preflight\.sh|test-preflight\.sh|run-tmp\.sh|test-run-tmp\.sh"
    r"|check-compile\.sh|check-platforms\.sh|check-leaks\.sh|quick-tests\.py|test-timing\.sh"
    r"|full-suite[^/]*|test-full-suite[^/]*|source-guards\.py)$|^\.config/"
)

_RUST_PATH_RE = re.compile(r'(?:^|[^A-Za-z0-9_.-])((?:scripts|deploy)/[A-Za-z0-9_./-]+)')
_RUST_DOC_USER_RE = re.compile(r'(?:^|[^A-Za-z0-9_.-])(docs/user/[A-Za-z0-9_./-]+)')
_RUST_MD_PATH_LIT_RE = re.compile(r'^(?:\{\})?/?(?:\.\./)*([A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*\.md(?:\.inc)?)$')
_TRAIL_PUNCT = ".,:;)]}'\"`!?"


_RUST_SCAN_TOKEN = re.compile(
    r'//[^\n]*'
    r'|/\*'
    r'|(?<![A-Za-z0-9_])b?r(#*)"[\s\S]*?"\1'
    r'|(?<![A-Za-z0-9_])b?"[^"\\]*(?:\\[\s\S][^"\\]*)*"'
    r"|(?<![A-Za-z0-9_])b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|[\s\S])|[^'\\\n])'"
)
_RUST_LINE_COMMENT_TOKEN = re.compile(
    r'(//[^\n]*)'
    r'|(?<![A-Za-z0-9_])b?r(#*)"[\s\S]*?"\2'
    r'|(?<![A-Za-z0-9_])b?"[^"\\]*(?:\\[\s\S][^"\\]*)*"'
    r"|(?<![A-Za-z0-9_])b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|[\s\S])|[^'\\\n])'"
)
_RUST_LIT_TOKEN = re.compile(
    r'(?<![A-Za-z0-9_])b?r(#*)"([\s\S]*?)"\1'
    r'|(?<![A-Za-z0-9_])b?"([^"\\]*(?:\\[\s\S][^"\\]*)*)"'
    r"|(?<![A-Za-z0-9_])b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|[\s\S])|[^'\\\n])'"
)
_INCLUDE_CALL_RE = re.compile(r'\b(include_(?:str|bytes)|include)!\s*([({\[])')
_INCLUDE_LIT_RE = re.compile(r'\binclude_(?:str|bytes)!\s*\(\s*"([^"]+)"')
_DOC_MD_LIT_RE = re.compile(r'"(docs/[^"\n]+\.md)"')


def _replace_line_comment(match):
    if match.group(1) is not None:
        return " " * len(match.group(1))
    return match.group(0)


def strip_rust_comments(text):
    """Return Rust source with `//` and nested `/* */` comments replaced by spaces, preserving literals."""
    has_block = "/*" in text
    if not has_block:
        if "//" not in text:
            return text
        # Fast path when no multiline raw/normal string hides a `//` across lines: check per-line unless quotes span lines.
        if 'r"' not in text and 'r#' not in text and '\\\n' not in text:
            out_lines = []
            in_multiline = False
            for line in text.splitlines(keepends=True):
                if in_multiline:
                    # Multiline quoted string detected; fall back to full-file scan for exactness.
                    return _RUST_LINE_COMMENT_TOKEN.sub(_replace_line_comment, text)
                if "//" in line:
                    cleaned = _RUST_LINE_COMMENT_TOKEN.sub(_replace_line_comment, line)
                    # Detect unclosed quote on this line -> fall back to full-file scan.
                    if cleaned.count('"') % 2 != 0:
                        return _RUST_LINE_COMMENT_TOKEN.sub(_replace_line_comment, text)
                    out_lines.append(cleaned)
                else:
                    if '"' in line and line.count('"') % 2 != 0:
                        # Could be escaped quote or multiline string; check via token regex.
                        rem = _RUST_LINE_COMMENT_TOKEN.sub("", line)
                        if '"' in rem:
                            in_multiline = True
                    out_lines.append(line)
            if not in_multiline:
                return "".join(out_lines)
        return _RUST_LINE_COMMENT_TOKEN.sub(_replace_line_comment, text)
    out = []
    pos = 0
    n = len(text)
    while pos < n:
        m = _RUST_SCAN_TOKEN.search(text, pos)
        if m is None:
            out.append(text[pos:])
            break
        start, end = m.span()
        if start > pos:
            out.append(text[pos:start])
        tok = m.group(0)
        if tok.startswith("//"):
            out.append(" " * len(tok))
            pos = end
        elif tok == "/*":
            depth = 1
            out.append("  ")
            i = end
            while i < n and depth > 0:
                nxt_open = text.find("/*", i)
                nxt_close = text.find("*/", i)
                if nxt_close == -1:
                    chunk = text[i:]
                    out.append(re.sub(r"[^\n]", " ", chunk))
                    i = n
                    break
                if nxt_open != -1 and nxt_open < nxt_close:
                    out.append(re.sub(r"[^\n]", " ", text[i:nxt_open + 2]))
                    depth += 1
                    i = nxt_open + 2
                else:
                    out.append(re.sub(r"[^\n]", " ", text[i:nxt_close + 2]))
                    depth -= 1
                    i = nxt_close + 2
            pos = i
        else:
            out.append(tok)
            pos = end
    return "".join(out)


def rust_string_literals(code):
    """Extract all quoted string literal contents from comment-stripped Rust code."""
    strings = []
    for m in _RUST_LIT_TOKEN.finditer(code):
        if m.group(2) is not None:
            strings.append(m.group(2))
        elif m.group(3) is not None:
            strings.append(m.group(3))
    return strings


def _path_string_literals(code):
    """Extract string literals that can contain scripts/, deploy/, docs/user/ or .md paths."""
    if 'r"' not in code and 'r#' not in code and '\\\n' not in code:
        # Check only lines mentioning a target prefix unless an unclosed quote forces full-file parsing.
        hits = []
        for line in code.splitlines():
            if "scripts/" not in line and "deploy/" not in line and "docs/user/" not in line and ".md" not in line:
                continue
            lits = rust_string_literals(line)
            if lits and any(p in s for s in lits for p in ("scripts/", "deploy/", "docs/user/", ".md")):
                hits.extend(lits)
            else:
                return rust_string_literals(code)
        return hits
    return rust_string_literals(code)


def _extract_balanced_parens(text, start):
    """Given index `start` right after `(`, return `(inner, end_index)` or `None` if unbalanced."""
    depth = 1
    i, n = start, len(text)
    while i < n and depth > 0:
        c = text[i]
        if c == '"':
            i += 1
            while i < n:
                if text[i] == "\\" and i + 1 < n:
                    i += 2
                elif text[i] == '"':
                    i += 1
                    break
                else:
                    i += 1
            continue
        if c == "(":
            depth += 1
        elif c == ")":
            depth -= 1
            if depth == 0:
                return text[start:i], i + 1
        i += 1
    return None


def _is_known_build_out_name(name):
    return name in _KNOWN_BUILD_OUT_FILES or any(p.fullmatch(name) for p in _KNOWN_BUILD_OUT_PATTERNS)


def _normalize_repo_rel(raw):
    cleaned = raw.rstrip(_TRAIL_PUNCT).rstrip("/")
    if not cleaned:
        return None
    parts = PurePosixPath(cleaned).parts
    if not parts or ".." in parts or parts[0].startswith("/"):
        return None
    return "/".join(p for p in parts if p != ".")


def analyze_build_scripts(root):
    """Inspect build scripts and prove which OUT_DIR / rustc-env embeds cannot depend on docs or skip.txt.

    Returns `(proven_out_dir, proven_env_vars, embedded_docs, build_script_refs)` or `None` (fail closed to `"full"`).
    """
    seeds = [root / p for p in ("build.rs", "android/handheld/build.rs", "web/build.rs") if (root / p).exists()]
    if not seeds:
        return set(), set(), set(), set()

    visited = {}
    queue = list(seeds)
    while queue:
        path = queue.pop(0)
        if path.is_symlink() or any(p.is_symlink() for p in path.parents if p != root and p.is_relative_to(root)):
            return None
        resolved = path.resolve()
        if not resolved.is_relative_to(root):
            return None
        if resolved in visited:
            continue
        try:
            raw = resolved.read_text()
        except OSError:
            return None
        code = strip_rust_comments(raw)
        visited[resolved] = (raw, code)
        for rel in re.findall(r'#\[\s*path\s*=\s*"([^"]+)"\s*\]', code):
            if "\\" in rel:
                return None
            child = resolved.parent / rel
            if not child.exists():
                return None
            queue.append(child)
        for call in re.finditer(r'\binclude!\s*([({\[])', code):
            if call.group(1) != "(":
                return None
            m = re.match(r'\s*"([^"]+)"\s*\)', code[call.end():])
            if not m or "\\" in m.group(1):
                return None
            child = resolved.parent / m.group(1)
            if not child.exists():
                return None
            queue.append(child)

    embedded = set()
    build_script_refs = set()
    wrote_out_files = set()
    set_env_vars = set()

    for path, (_, code) in visited.items():
        # Any dynamic include_str!/include_bytes! inside a build script fails closed.
        for call in re.finditer(r'\binclude_(?:str|bytes)!\s*([({\[])', code):
            if call.group(1) != "(":
                return None
            m = re.match(r'\s*"([^"]+)"\s*\)', code[call.end():])
            if not m or "\\" in m.group(1):
                return None
            target = (path.parent / m.group(1)).resolve()
            if not target.is_relative_to(root):
                return None
            embedded.add(target.relative_to(root).as_posix())

        # Any doc/README/skip.txt literal in build-script code fails closed unless it is only a literal
        # include_str!/include_bytes! already recorded above.
        for lit in rust_string_literals(code):
            for match in _RUST_PATH_RE.finditer(lit):
                norm = _normalize_repo_rel(match.group(1))
                if norm:
                    build_script_refs.add(norm)
            if _SUSPICIOUS_BUILD_LITERAL.search(lit):
                target = (path.parent / lit).resolve() if "/" in lit or lit.lower().endswith(".md") else None
                if target is not None and target.is_relative_to(root) and target.relative_to(root).as_posix() in embedded:
                    continue
                return None

        # Every file written into OUT_DIR via `out.join(...)` or `dir.join(...)` must be a known artifact.
        for m in re.finditer(r'\b(?:out|dir)\.join\(\s*(?:format!\(\s*)?"([^"]+)"', code):
            name = m.group(1)
            if not _is_known_build_out_name(name):
                return None
            wrote_out_files.add(name)
        for m in re.finditer(r'OUT_DIR"\)\s*\.(?:expect\([^)]*\)|unwrap\(\))\s*\)\.join\(\s*(?:format!\(\s*)?"([^"]+)"', code):
            name = m.group(1)
            if not _is_known_build_out_name(name):
                return None
            wrote_out_files.add(name)

        for m in re.finditer(r'cargo:rustc-env=([A-Z0-9_]+)=', code):
            set_env_vars.add(m.group(1))

    proven_out_dir = set()
    proven_env_vars = set()

    build_i18n = (root / "build_i18n.rs").resolve()
    if build_i18n in visited:
        _, i18n_code = visited[build_i18n]
        if (
            "i18n-keys.zlib" in wrote_out_files
            and "i18n-{lang}.zlib" in wrote_out_files
            and '"assets/i18n"' in i18n_code
            and '"{lang}.tsv"' in i18n_code
        ):
            proven_out_dir.add("i18n-*.zlib")
        if "i18n-splash.rs" in wrote_out_files:
            proven_out_dir.add("i18n-splash.rs")

    root_build = (root / "build.rs").resolve()
    if root_build in visited:
        _, root_code = visited[root_build]
        if "screenscraper_dev.txt" in wrote_out_files and "POCKETUI_SCREENSCRAPER_DEVID" in root_code:
            proven_out_dir.add("screenscraper_dev.txt")

    web_build = (root / "web/build.rs").resolve()
    if web_build in visited:
        _, web_code = visited[web_build]
        if (
            "POCKETUI_WEB_GAMEDB" in set_env_vars
            and "gamedb-web.bin" in wrote_out_files
            and "../assets/gamedb.bin" in web_code
        ):
            proven_env_vars.add("POCKETUI_WEB_GAMEDB")

    return proven_out_dir, proven_env_vars, embedded, build_script_refs


def _is_safe_png_concat(inner, text):
    """Prove `include_bytes!(concat!(...))` can only ever resolve to an `assets/**/*.png` path."""
    if "#[macro_export]" in text:
        return False
    m = re.fullmatch(r'\s*concat!\s*\((.*)\)\s*', inner, re.S)
    if not m:
        return False
    parts = [p.strip() for p in m.group(1).split(",")]
    if len(parts) < 2 or any(not p for p in parts):
        return False
    # First part must be a literal under assets/; last part must be a literal ending with .png.
    first = re.fullmatch(r'"([^"\\\n\r]+)"', parts[0])
    last = re.fullmatch(r'"([^"\\\n\r]*\.png)"', parts[-1])
    if not first or not last:
        return False
    prefix = first.group(1)
    if not (prefix.startswith("../assets/") or prefix.startswith("assets/")):
        return False
    if "assets/i18n" in prefix:
        return False
    for part in parts[1:-1]:
        if re.fullmatch(r'"([^"\\\n\r]+)"', part):
            if ".." in part:
                return False
        elif re.fullmatch(r'\$[A-Za-z_][A-Za-z0-9_]*', part):
            continue
        else:
            return False
    return True


def _is_proven_generated_embed(kind, inner, proven_out_dir, proven_env_vars):
    """Allow only generated embeds explicitly proved by `analyze_build_scripts`."""
    stripped = inner.strip()
    if kind == "include_bytes":
        m = re.fullmatch(r'concat!\(\s*env!\(\s*"OUT_DIR"\s*\)\s*,\s*"/i18n-(keys|[a-z]{2})\.zlib"\s*\)', stripped)
        if m and "i18n-*.zlib" in proven_out_dir:
            return True
        m = re.fullmatch(r'env!\(\s*"([A-Z0-9_]+)"\s*\)', stripped)
        if m and m.group(1) in proven_env_vars:
            return True
        return False
    if kind == "include_str":
        if re.fullmatch(r'concat!\(\s*env!\(\s*"OUT_DIR"\s*\)\s*,\s*"/screenscraper_dev\.txt"\s*\)', stripped):
            return "screenscraper_dev.txt" in proven_out_dir
        return False
    if kind == "include":
        if re.fullmatch(r'concat!\(\s*env!\(\s*"OUT_DIR"\s*\)\s*,\s*"/i18n-splash\.rs"\s*\)', stripped):
            return "i18n-splash.rs" in proven_out_dir
        return False
    return False


def _git_changes_are_content_only_mods(root, names, base_ref, tip_ref=None):
    """Prove every changed file vs base_ref is an in-place content modification of an existing regular file."""
    target = tip_ref or "HEAD"
    try:
        mb = subprocess.run(
            ["git", "-C", str(root), "merge-base", base_ref, target],
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, timeout=30,
        )
        if mb.returncode != 0 or not mb.stdout.strip():
            return False
        merge_base = mb.stdout.strip()
        cmd = ["git", "-C", str(root), "diff", "--raw", "--no-renames", "-z", merge_base]
        if tip_ref is not None:
            cmd.append(tip_ref)
        diff = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=30)
        if diff.returncode != 0:
            return False
    except (OSError, subprocess.SubprocessError):
        return False

    tokens = diff.stdout.split(b"\0")
    if tokens and tokens[-1] == b"":
        tokens.pop()
    if not tokens or len(tokens) % 2 != 0:
        return False

    seen = set()
    for i in range(0, len(tokens), 2):
        meta = tokens[i].decode("utf-8", errors="replace")
        path = tokens[i + 1].decode("utf-8", errors="replace")
        parts = meta.lstrip(":").split()
        if len(parts) < 5:
            return False
        old_mode, new_mode, status = parts[0], parts[1], parts[4]
        if status != "M" or old_mode != new_mode or new_mode not in ("100644", "100755"):
            return False
        seen.add(path)

    return seen == set(names)


def selection(root, names, base_ref=None, tip_ref=None):
    names = [n for n in names if n]
    if not names:
        return "full"
    # Pre-classify candidate lane before scanning Rust sources: anything that can never leave "full" exits immediately.
    candidate_lanes = set()
    for name in names:
        path = PurePosixPath(name)
        if not name or path.is_absolute() or ".." in path.parts or "\n" in name or "\r" in name:
            return "full"
        if _GATE_TOOLS_RE.search(name):
            return "full"
        target = root.joinpath(name)
        if any(p.is_symlink() for p in (target, *target.parents)) or not target.resolve().is_relative_to(root):
            return "full"
        if target.exists() and not target.is_file():
            return "full"
        if (
            name not in ("LICENSE", "NOTICE.md")
            and not name.startswith("docs/user/")
            and ((name.endswith(".md") and (len(path.parts) == 1 or name.startswith("docs/")))
                 or name == "assets/i18n/skip.txt")
        ):
            candidate_lanes.add("docs")
        elif (
            _MANUAL_PAGE_RE.fullmatch(name)
            and name not in _MANUAL_FULL_ONLY
            and not name.startswith("docs/user/brick-")
            and not name.startswith("docs/user/android-")
        ):
            candidate_lanes.add("manual")
        elif name in SCRIPTS_ALLOWLIST and name not in SCRIPTS_ALWAYS_FULL:
            candidate_lanes.add("scripts")
        else:
            return "full"
    if len(candidate_lanes) != 1:
        return "full"
    candidate_lane = next(iter(candidate_lanes))

    if base_ref is not None and not _git_changes_are_content_only_mods(root, names, base_ref, tip_ref):
        return "full"
    build_audit = analyze_build_scripts(root)
    if build_audit is None:
        return "full"
    proven_out_dir, proven_env_vars, embedded, rust_script_refs = build_audit
    rust_dir_refs = set()
    manual_blocked = set(_MANUAL_FULL_ONLY)

    sources = [
        source
        for folder in ("src", "tests", "android", "examples", "mini", "web")
        if root.joinpath(folder).is_dir()
        for source in root.joinpath(folder).rglob("*.rs")
    ]
    for extra in ("build.rs", "build_i18n.rs"):
        if root.joinpath(extra).exists():
            sources.append(root / extra)

    need_docs = candidate_lane == "docs"
    need_manual = candidate_lane == "manual"
    need_scripts = candidate_lane == "scripts"

    for source in sources:
        if source.is_symlink():
            return "full"
        try:
            text = source.read_text()
        except OSError:
            return "full"
        has_inc = "include_" in text or "include!" in text
        has_docs = need_docs and (".md" in text or "docs/" in text)
        has_manual = need_manual and "docs/user/" in text
        has_scripts = need_scripts and ("scripts/" in text or "deploy/" in text)
        if not (has_inc or has_docs or has_manual or has_scripts):
            continue
        code = strip_rust_comments(text)
        in_tests_dir = False
        try:
            in_tests_dir = source.resolve().relative_to(root).parts[0] == "tests"
        except (OSError, ValueError, IndexError):
            pass
        # Any Markdown file read by a Rust test outside the docs lane's unit-test
        # modules stays on the full gate, whether under docs/ or at the repo root.
        if has_docs and (in_tests_dir or source.name not in _DOCS_UNIT_READERS):
            if "docs/" in code:
                embedded.update(_DOC_MD_LIT_RE.findall(code))
            if ".md" in code:
                for lit in _path_string_literals(code):
                    if ".md" not in lit:
                        continue
                    match = _RUST_MD_PATH_LIT_RE.fullmatch(lit)
                    if not match:
                        continue
                    norm = _normalize_repo_rel(match.group(1))
                    if norm:
                        embedded.add(norm)

        if (has_scripts and ("scripts/" in code or "deploy/" in code)) or (has_manual and "docs/user/" in code):
            for lit in _path_string_literals(code):
                if has_scripts and ("scripts/" in lit or "deploy/" in lit):
                    for match in _RUST_PATH_RE.finditer(lit):
                        norm = _normalize_repo_rel(match.group(1))
                        if not norm:
                            continue
                        rust_script_refs.add(norm)
                        cand = root / norm
                        if cand.is_dir():
                            rust_dir_refs.add(norm)
                if has_manual and "docs/user/" in lit and (in_tests_dir or source.name not in _MANUAL_UNIT_READERS):
                    for match in _RUST_DOC_USER_RE.finditer(lit):
                        norm = _normalize_repo_rel(match.group(1))
                        if norm:
                            manual_blocked.add(norm)

        # Unknown macro-generated embed paths cannot prove a document or script harmless.
        if not has_inc or ("include_" not in code and "include!" not in code):
            continue
        for call in _INCLUDE_CALL_RE.finditer(code):
            kind, delim = call.group(1), call.group(2)
            if delim != "(":
                return "full"
            balanced = _extract_balanced_parens(code, call.end())
            if balanced is None:
                return "full"
            inner, _ = balanced
            tail = inner.strip()
            if tail.startswith('"'):
                # Plain string literal handled by the literal path collector below (and must be a single literal).
                if not re.fullmatch(r'"([^"\\]+)"', tail):
                    return "full"
                continue
            if kind == "include":
                if _is_proven_generated_embed(kind, tail, proven_out_dir, proven_env_vars):
                    continue
                return "full"
            if _is_proven_generated_embed(kind, tail, proven_out_dir, proven_env_vars):
                continue
            if kind == "include_bytes" and _is_safe_png_concat(tail, code):
                continue
            # The local two-literal image macro: expand every call rather than
            # assuming that a concat prefix can never escape into a document.
            image = re.fullmatch(r'concat!\(\s*"([^"]+)"\s*,\s*\$(\w+)\s*,\s*"/"\s*,\s*\$(\w+)\s*\)', tail)
            definition = re.search(r'macro_rules!\s+(\w+)\s*\{\s*\(\$(\w+):literal,\s*\$(\w+):literal\)\s*=>\s*\{\s*$', code[:call.start()])
            if not image or not definition or definition.groups()[1:] != image.groups()[1:]:
                return "full"
            macro = definition.group(1)
            uses = re.findall(r'\b' + re.escape(macro) + r'!\s*\(', code)
            arguments = re.findall(r'\b' + re.escape(macro) + r'!\s*\(\s*"([^"]+)"\s*,\s*"([^"]+)"\s*\)', code)
            if len(uses) != len(arguments) or "#[macro_export]" in code:
                return "full"
            for first, second in arguments:
                path = (source.parent / (image.group(1) + first + "/" + second)).resolve()
                if path.is_relative_to(root):
                    embedded.add(path.relative_to(root).as_posix())
        for name in _INCLUDE_LIT_RE.findall(code):
            if "\\" in name:
                return "full"
            path = (source.parent / name).resolve()
            if path.is_relative_to(root):
                embedded.add(path.relative_to(root).as_posix())

    for name in names:
        if candidate_lane == "docs":
            if name in embedded:
                return "full"
        elif candidate_lane == "manual":
            if name in manual_blocked:
                return "full"
        elif candidate_lane == "scripts":
            if (
                name in embedded
                or name in rust_script_refs
                or any(name == d or name.startswith(d + "/") for d in rust_dir_refs)
            ):
                return "full"
    return candidate_lane


def _syntax_check(root, names):
    """Validate syntax of each changed file in the scripts lane without writing cache files."""
    busybox = shutil.which("busybox")
    for name in names:
        target = root / name
        if not target.is_file() or target.is_symlink():
            print(f"gate-scripts: missing or non-regular file: {name}", file=sys.stderr)
            return False
        if name.endswith(".py"):
            try:
                compile(target.read_text(encoding="utf-8"), str(target), "exec")
            except (OSError, SyntaxError, UnicodeDecodeError) as exc:
                print(f"gate-scripts: Python syntax check FAILED ({name}): {exc}", file=sys.stderr)
                return False
        elif name.endswith(".json"):
            try:
                json.loads(target.read_text(encoding="utf-8"))
            except (OSError, ValueError) as exc:
                print(f"gate-scripts: JSON check FAILED ({name}): {exc}", file=sys.stderr)
                return False
        elif name in _PP_SHELL_SCRIPTS or name.endswith(".sh"):
            shells = [["sh", "-n", str(target)]]
            if busybox:
                shells.append([busybox, "sh", "-n", str(target)])
            for cmd in shells:
                p = subprocess.run(cmd, cwd=root, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=30)
                if p.returncode != 0:
                    print(f"gate-scripts: shell syntax check FAILED ({' '.join(cmd)}):\n{p.stdout}", file=sys.stderr)
                    return False
        else:
            try:
                target.read_text(encoding="utf-8")
            except (OSError, UnicodeDecodeError) as exc:
                print(f"gate-scripts: text read FAILED ({name}): {exc}", file=sys.stderr)
                return False
    return True


def _parse_unittest_count(output):
    matches = re.findall(r"^Ran (\d+) tests?\b", output, re.M)
    if not matches:
        return 0
    if not re.search(r"^OK\b", output, re.M):
        return 0
    return sum(int(m) for m in matches)


def run_paperplane(root):
    """Run PaperPlane Frontend and BusyBox suites in parallel and verify save-before-session-end coverage."""
    script = root / "scripts/test-paperplane.py"
    if not script.is_file():
        print("gate-paperplane: missing scripts/test-paperplane.py", file=sys.stderr)
        return 1, 0
    procs = {}
    for cls in ("Frontend", "BusyBox"):
        procs[cls] = subprocess.Popen(
            [sys.executable, "-I", str(script), cls],
            cwd=root, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        )
    total = 0
    failed = []
    for cls, proc in procs.items():
        try:
            out, _ = proc.communicate(timeout=600)
        except subprocess.TimeoutExpired:
            proc.kill()
            out, _ = proc.communicate()
            print(f"gate-paperplane: {cls} timed out after 600 s", file=sys.stderr)
            failed.append(cls)
            continue
        ran = _parse_unittest_count(out)
        has_save_guard = bool(re.search(r"\btest_game_saves_before_the_session_ends\b[^\n]*\bok\s*$", out, re.M))
        if proc.returncode != 0 or ran <= 0 or not has_save_guard:
            reason = f"exit {proc.returncode}" if proc.returncode != 0 else (
                "ran 0 tests" if ran <= 0 else "missing passing test_game_saves_before_the_session_ends"
            )
            print(f"gate-paperplane: {cls} FAILED ({reason}):", file=sys.stderr)
            print("\n".join(out.splitlines()[-25:]), file=sys.stderr)
            failed.append(cls)
        else:
            print(f"gate-paperplane: {cls} ok ({ran} tests, save-guard verified)")
            total += ran
    if failed:
        return 1, 0
    print(f"gate-paperplane: ok ({total} passed)")
    return 0, total


def _run_unittest_script(root, rel_script):
    target = root / rel_script
    if not target.is_file():
        print(f"gate-scripts: required test script missing: {rel_script}", file=sys.stderr)
        return False, 0
    p = subprocess.run(
        [sys.executable, "-I", str(target)],
        cwd=root, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=300,
    )
    ran = _parse_unittest_count(p.stdout)
    if p.returncode != 0 or ran <= 0:
        reason = f"exit {p.returncode}" if p.returncode != 0 else "ran 0 tests (expected unittest OK output)"
        print(f"gate-scripts: {rel_script} FAILED ({reason}):", file=sys.stderr)
        print("\n".join(p.stdout.splitlines()[-25:]), file=sys.stderr)
        return False, 0
    print(f"gate-scripts: {rel_script} ok ({ran} tests)")
    return True, ran


def _run_audit_script(root, rel_script, *extra_args):
    target = root / rel_script
    if not target.is_file():
        print(f"gate-scripts: required audit script missing: {rel_script}", file=sys.stderr)
        return False
    p = subprocess.run(
        [sys.executable, "-I", str(target), *extra_args],
        cwd=root, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=300,
    )
    if p.returncode != 0:
        print(f"gate-scripts: {rel_script} {' '.join(extra_args)} FAILED (exit {p.returncode}):", file=sys.stderr)
        print("\n".join(p.stdout.splitlines()[-25:]), file=sys.stderr)
        return False
    print(f"gate-scripts: {rel_script} {' '.join(extra_args)} ok".strip())
    return True


def run_scripts_lane(root, names):
    """Execute syntax checks and the union of mandatory suites for allowlisted scripts-lane files."""
    names = [n for n in names if n]
    if not names:
        print("gate-scripts: empty change list", file=sys.stderr)
        return 1
    disallowed = [n for n in names if n not in SCRIPTS_ALLOWLIST or n in SCRIPTS_ALWAYS_FULL]
    if disallowed:
        print(f"gate-scripts: refused non-allowlisted path(s): {', '.join(disallowed)}", file=sys.stderr)
        return 1
    if not _syntax_check(root, names):
        return 1

    name_set = set(names)
    total_passed = 0
    suites = []

    if name_set & _PP_ALLOWLIST:
        rc, n = run_paperplane(root)
        if rc != 0 or n <= 0:
            return 1
        total_passed += n
        suites.append("test-paperplane.py")

    if name_set & _CHANGELOG_ALLOWLIST:
        if not _run_audit_script(root, "scripts/check-changelog.py", "--no-vetoed"):
            return 1
        ok, n = _run_unittest_script(root, "scripts/test-check-changelog.py")
        if not ok:
            return 1
        total_passed += n
        suites.append("test-check-changelog.py")

    if "scripts/test-reader-inventory.py" in name_set:
        if not _run_audit_script(root, "scripts/reader-inventory.py"):
            return 1
        ok, n = _run_unittest_script(root, "scripts/test-reader-inventory.py")
        if not ok:
            return 1
        total_passed += n
        suites.append("test-reader-inventory.py")

    if "scripts/test-i18n-extract.py" in name_set:
        if not _run_audit_script(root, "scripts/i18n-extract.py", "--check"):
            return 1
        ok, n = _run_unittest_script(root, "scripts/test-i18n-extract.py")
        if not ok:
            return 1
        total_passed += n
        suites.append("test-i18n-extract.py")

    if name_set & _CURATOR_ALLOWLIST:
        if not _run_audit_script(root, "scripts/curator-audit.py", "--check"):
            return 1
        for test_script in ("scripts/test-curator-data.py", "scripts/test-build-curatordb.py"):
            ok, n = _run_unittest_script(root, test_script)
            if not ok:
                return 1
            total_passed += n
            suites.append(Path(test_script).name)

    if not suites or total_passed <= 0:
        print("gate-scripts: no mandatory suite ran for changed paths", file=sys.stderr)
        return 1

    print(f"gate-scripts: ok ({total_passed} passed across {len(suites)} suite(s): {', '.join(suites)})")
    return 0


def main(argv):
    args = list(argv[1:])
    root_arg = "."
    base_ref = None
    tip_ref = None
    action = "select"

    if args and not args[0].startswith("-"):
        root_arg = args.pop(0)
    i = 0
    while i < len(args):
        a = args[i]
        if a == "--base" and i + 1 < len(args):
            base_ref = args[i + 1]
            i += 2
        elif a == "--tip" and i + 1 < len(args):
            tip_ref = args[i + 1]
            i += 2
        elif a == "--run-scripts":
            action = "run-scripts"
            i += 1
        elif a == "--run-paperplane":
            action = "run-paperplane"
            i += 1
        else:
            print(f"usage: gate-select.py [root] [--base REF [--tip REF] | --run-scripts | --run-paperplane]", file=sys.stderr)
            return 2

    root = Path(root_arg).resolve()
    if action == "run-paperplane":
        rc, _ = run_paperplane(root)
        return rc
    if action == "run-scripts":
        return run_scripts_lane(root, sys.stdin.read().splitlines())
    print(selection(root, sys.stdin.read().splitlines(), base_ref=base_ref, tip_ref=tip_ref))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
