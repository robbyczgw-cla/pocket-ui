#!/usr/bin/env python3
"""Fail closed: only unembedded documentation and translation audit notes use the short gate."""
from pathlib import Path, PurePosixPath
import re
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


def strip_rust_comments(text):
    """Return Rust source with `//` and nested `/* */` comments replaced by spaces, preserving literals."""
    out = []
    i, n = 0, len(text)
    while i < n:
        c = text[i]
        if c == "/" and i + 1 < n and text[i + 1] == "/":
            j = text.find("\n", i)
            if j == -1:
                out.append(" " * (n - i))
                break
            out.append(" " * (j - i) + "\n")
            i = j + 1
        elif c == "/" and i + 1 < n and text[i + 1] == "*":
            depth = 1
            out.append("  ")
            i += 2
            while i < n and depth > 0:
                if text[i:i + 2] == "/*":
                    depth += 1
                    out.append("  ")
                    i += 2
                elif text[i:i + 2] == "*/":
                    depth -= 1
                    out.append("  ")
                    i += 2
                else:
                    out.append("\n" if text[i] == "\n" else " ")
                    i += 1
        elif c in ("r", "b") and i + 1 < n:
            if c == "b" and text[i + 1] == "r":
                j = i + 2
                while j < n and text[j] == "#":
                    j += 1
                if j < n and text[j] == '"':
                    end_tok = '"' + "#" * (j - (i + 2))
                    k = text.find(end_tok, j + 1)
                    end = n if k == -1 else k + len(end_tok)
                    out.append(text[i:end])
                    i = end
                    continue
            elif c == "r" and text[i + 1] in '#"':
                j = i + 1
                while j < n and text[j] == "#":
                    j += 1
                if j < n and text[j] == '"':
                    end_tok = '"' + "#" * (j - (i + 1))
                    k = text.find(end_tok, j + 1)
                    end = n if k == -1 else k + len(end_tok)
                    out.append(text[i:end])
                    i = end
                    continue
            elif c == "b" and text[i + 1] == '"':
                out.append('b"')
                i += 2
                while i < n:
                    if text[i] == "\\" and i + 1 < n:
                        out.append(text[i:i + 2])
                        i += 2
                    elif text[i] == '"':
                        out.append('"')
                        i += 1
                        break
                    else:
                        out.append(text[i])
                        i += 1
                continue
            elif c == "b" and text[i + 1] == "'":
                if i + 2 < n and text[i + 2] == "\\":
                    j = i + 3
                    while j < n:
                        if text[j] == "\\" and j + 1 < n:
                            j += 2
                        elif text[j] == "'":
                            j += 1
                            break
                        else:
                            j += 1
                    out.append(text[i:j])
                    i = j
                    continue
                if i + 3 < n and text[i + 3] == "'":
                    out.append(text[i:i + 4])
                    i += 4
                    continue
            out.append(c)
            i += 1
        elif c == '"':
            out.append('"')
            i += 1
            while i < n:
                if text[i] == "\\" and i + 1 < n:
                    out.append(text[i:i + 2])
                    i += 2
                elif text[i] == '"':
                    out.append('"')
                    i += 1
                    break
                else:
                    out.append(text[i])
                    i += 1
        elif c == "'":
            if i + 1 < n and text[i + 1] == "\\":
                j = i + 2
                while j < n:
                    if text[j] == "\\" and j + 1 < n:
                        j += 2
                    elif text[j] == "'":
                        j += 1
                        break
                    else:
                        j += 1
                out.append(text[i:j])
                i = j
            elif i + 2 < n and text[i + 1] != "\n" and text[i + 2] == "'":
                out.append(text[i:i + 3])
                i += 3
            else:
                out.append(c)
                i += 1
        else:
            out.append(c)
            i += 1
    return "".join(out)


def rust_string_literals(code):
    """Extract all quoted string literal contents from comment-stripped Rust code."""
    strings = []
    i, n = 0, len(code)
    while i < n:
        c = code[i]
        if c == "'" and i + 1 < n:
            if code[i + 1] == "\\":
                i += 2
                while i < n and code[i] != "'":
                    i += 2 if code[i] == "\\" else 1
                i += 1
                continue
            if i + 2 < n and code[i + 1] != "\n" and code[i + 2] == "'":
                i += 3
                continue
        if c == "r" and i + 1 < n and code[i + 1] in '#"':
            j = i + 1
            while j < n and code[j] == "#":
                j += 1
            if j < n and code[j] == '"':
                end_tok = '"' + "#" * (j - (i + 1))
                k = code.find(end_tok, j + 1)
                if k == -1:
                    break
                strings.append(code[j + 1:k])
                i = k + len(end_tok)
                continue
        if c == '"':
            j = i + 1
            buf = []
            while j < n:
                if code[j] == "\\" and j + 1 < n:
                    buf.append(code[j:j + 2])
                    j += 2
                elif code[j] == '"':
                    break
                else:
                    buf.append(code[j])
                    j += 1
            strings.append("".join(buf))
            i = j + 1
            continue
        i += 1
    return strings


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


def analyze_build_scripts(root):
    """Inspect build scripts and prove which OUT_DIR / rustc-env embeds cannot depend on docs or skip.txt.

    Returns `(proven_out_dir, proven_env_vars, embedded_docs)` or `None` (fail closed to `"full"`).
    """
    seeds = [root / p for p in ("build.rs", "android/handheld/build.rs", "web/build.rs") if (root / p).exists()]
    if not seeds:
        return set(), set(), set()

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

    return proven_out_dir, proven_env_vars, embedded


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


def selection(root, names):
    if not names:
        return "full"
    build_audit = analyze_build_scripts(root)
    if build_audit is None:
        return "full"
    proven_out_dir, proven_env_vars, embedded = build_audit
    sources = [source for folder in ("src", "tests", "android", "examples")
               for source in root.joinpath(folder).rglob("*.rs")]
    sources += [root / "build.rs"] if root.joinpath("build.rs").exists() else []
    for source in sources:
        if source.is_symlink():
            return "full"
        text = source.read_text()
        code = strip_rust_comments(text)
        # A document read by a player contract outside the short tier is also
        # an input, even when Rust reads it from disk rather than embedding it.
        if source.name not in ("doc_checks.rs", "i18n.rs"):
            embedded.update(re.findall(r'"(docs/[^"\n]+\.md)"', code))
        # Unknown macro-generated embed paths cannot prove a document harmless.
        for call in re.finditer(r'\b(include_(?:str|bytes)|include)!\s*([({\[])', code):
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
        for name in re.findall(r'\binclude_(?:str|bytes)!\s*\(\s*"([^"]+)"', code):
            if "\\" in name:
                return "full"
            path = (source.parent / name).resolve()
            if path.is_relative_to(root):
                embedded.add(path.relative_to(root).as_posix())
    for name in names:
        path = PurePosixPath(name)
        if not name or path.is_absolute() or ".." in path.parts or "\n" in name or "\r" in name:
            return "full"
        if name in embedded or name in ("LICENSE", "NOTICE.md") or name.startswith("docs/user/"):
            return "full"
        target = root.joinpath(name)
        if any(p.is_symlink() for p in (target, *target.parents)) or not target.resolve().is_relative_to(root):
            return "full"
        doc = name.endswith(".md") and (len(path.parts) == 1 or name.startswith("docs/"))
        # skip.txt is extraction bookkeeping, never a translation table or a painted string.
        if not doc and name != "assets/i18n/skip.txt":
            return "full"
    return "docs"


if __name__ == "__main__":
    root = Path(sys.argv[1] if len(sys.argv) > 1 else ".").resolve()
    print(selection(root, sys.stdin.read().splitlines()))
