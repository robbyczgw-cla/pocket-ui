#!/usr/bin/env python3
"""Self-test for scripts/gate-select.py against the real repository tree and adversarial fixtures."""
from pathlib import Path
import importlib.util
import shutil
import sys
import tempfile


def load_gate_select(root):
    spec = importlib.util.spec_from_file_location("gate_select", root / "scripts/gate-select.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def check(mod, root, paths, expected, label):
    got = mod.selection(root, paths)
    if got != expected:
        raise AssertionError(f"FAIL {label}: {paths!r} -> {got!r}, expected {expected!r}")
    print(f"ok {label}")


def copy_minimal_real_tree(src, dst):
    """Copy the real Rust sources, build scripts and docs needed to exercise adversarial mutations."""
    for rel in ("build.rs", "build_i18n.rs", "README.md", "NOTICE.md", "LICENSE"):
        p = src / rel
        if p.exists():
            shutil.copy2(p, dst / rel)
    for rel in ("android/handheld/build.rs", "web/build.rs", "assets/i18n/skip.txt", "docs/dev/merge-gate.md", "docs/user/romm.md"):
        p = src / rel
        if p.exists():
            (dst / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(p, dst / rel)
    for folder in ("src", "tests", "android", "examples"):
        base = src / folder
        if not base.exists():
            continue
        for rs in base.rglob("*.rs"):
            if rs.is_symlink():
                continue
            target = dst / rs.relative_to(src)
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(rs, target)


def main():
    root = Path(sys.argv[1] if len(sys.argv) > 1 else Path(__file__).resolve().parent.parent).resolve()
    mod = load_gate_select(root)

    # Real repository tree checks: prove docs fast-path stays alive on the real codebase
    # while embedded manuals, notices, contracts and source files stay on the full gate.
    check(mod, root, ["README.md"], "docs", "real tree: README.md -> docs")
    check(mod, root, ["docs/dev/merge-gate.md"], "docs", "real tree: docs/dev/merge-gate.md -> docs")
    check(mod, root, ["assets/i18n/skip.txt"], "docs", "real tree: assets/i18n/skip.txt -> docs")
    check(mod, root, ["README.md", "docs/dev/merge-gate.md", "assets/i18n/skip.txt"], "docs", "real tree: combined unembedded docs -> docs")
    check(mod, root, ["docs/user/romm.md"], "full", "real tree: docs/user/romm.md (embedded manual) -> full")
    check(mod, root, ["NOTICE.md"], "full", "real tree: NOTICE.md -> full")
    check(mod, root, ["LICENSE"], "full", "real tree: LICENSE -> full")
    check(mod, root, ["src/main.rs"], "full", "real tree: src/main.rs -> full")
    check(mod, root, ["docs/DEVICES.md"], "full", "real tree: docs/DEVICES.md (checked by devices_tests) -> full")
    check(mod, root, ["docs/ROCKNIX-CONTRACT.md"], "full", "real tree: docs/ROCKNIX-CONTRACT.md (checked by os_compat) -> full")
    check(mod, root, ["README.md", "src/main.rs"], "full", "real tree: docs + source -> full")

    # Fail-closed adversarial mutations on an isolated copy of the real tree.
    with tempfile.TemporaryDirectory(prefix="test-gate-select-") as td:
        tmp = Path(td)
        copy_minimal_real_tree(root, tmp)
        check(mod, tmp, ["README.md"], "docs", "isolated real copy baseline: README.md -> docs")

        # 1. Unknown dynamic include_str!(foo!()) must fail closed to full.
        injected = tmp / "src/injected_unknown_macro.rs"
        injected.write_text("const X: &str = include_str!(foo!());\n")
        check(mod, tmp, ["README.md"], "full", "injected include_str!(foo!()) -> full")
        injected.unlink()

        # 2. Unknown OUT_DIR artifact must fail closed to full.
        injected.write_text('const X: &str = include_str!(concat!(env!("OUT_DIR"), "/mystery.txt"));\n')
        check(mod, tmp, ["README.md"], "full", "injected unknown OUT_DIR embed -> full")
        injected.unlink()

        # 3. Unknown env! embed must fail closed to full.
        injected.write_text('const X: &[u8] = include_bytes!(env!("UNKNOWN_EMBED_PATH"));\n')
        check(mod, tmp, ["README.md"], "full", "injected unknown env! embed -> full")
        injected.unlink()

        # 4. include_str! with .png concat must fail closed (only include_bytes! is allowed for PNGs).
        injected.write_text('macro_rules! m { ($x:literal) => { include_str!(concat!("../assets/systems/", $x, ".png")) }; }\n')
        check(mod, tmp, ["README.md"], "full", "injected include_str!(.png concat) -> full")
        injected.unlink()

        # 5. include_bytes! concat ending in .md must fail closed.
        injected.write_text('macro_rules! m { ($x:literal) => { include_bytes!(concat!("../docs/", $x, ".md")) }; }\n')
        check(mod, tmp, ["README.md"], "full", "injected include_bytes!(.md concat) -> full")
        injected.unlink()

        # 6. Unknown include!(concat!(env!("OUT_DIR"), ...)) must fail closed.
        injected.write_text('include!(concat!(env!("OUT_DIR"), "/generated_docs.rs"));\n')
        check(mod, tmp, ["README.md"], "full", "injected unknown OUT_DIR include! -> full")
        injected.unlink()

        # 7. build.rs reading README.md or docs/ must fail closed.
        orig_build = (tmp / "build.rs").read_text()
        (tmp / "build.rs").write_text(orig_build + '\nfn extra() { let _ = std::fs::read_to_string("README.md"); }\n')
        check(mod, tmp, ["README.md"], "full", "build.rs reading README.md -> full")

        # 8. build.rs writing an unknown OUT_DIR artifact must fail closed.
        (tmp / "build.rs").write_text(orig_build + '\nfn extra(out: &Path) { let _ = std::fs::write(out.join("mystery.bin"), b"x"); }\n')
        check(mod, tmp, ["README.md"], "full", "build.rs writing unknown OUT_DIR artifact -> full")
        (tmp / "build.rs").write_text(orig_build)

        # 9. Removing build_i18n.rs while src/i18n.rs embeds OUT_DIR i18n-*.zlib must fail closed.
        orig_i18n = (tmp / "build_i18n.rs").read_text()
        (tmp / "build_i18n.rs").unlink()
        check(mod, tmp, ["README.md"], "full", "missing build_i18n.rs fails closed -> full")
        (tmp / "build_i18n.rs").write_text(orig_i18n)

        check(mod, tmp, ["README.md"], "docs", "isolated real copy restored -> docs")

    print("all gate-select self-tests passed")


if __name__ == "__main__":
    main()
