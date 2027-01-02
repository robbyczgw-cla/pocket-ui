#!/usr/bin/env python3
"""Self-test for scripts/gate-select.py against the real repository tree and adversarial fixtures."""
from pathlib import Path
import importlib.util
import shutil
import subprocess
import sys
import tempfile


def load_gate_select(root):
    spec = importlib.util.spec_from_file_location("gate_select", root / "scripts/gate-select.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def check(mod, root, paths, expected, label, **kwargs):
    got = mod.selection(root, paths, **kwargs)
    if got != expected:
        raise AssertionError(f"FAIL {label}: {paths!r} -> {got!r}, expected {expected!r}")
    print(f"ok {label}")


def copy_minimal_real_tree(src, dst):
    """Copy the real Rust sources, build scripts and docs needed to exercise adversarial mutations."""
    for rel in ("build.rs", "build_i18n.rs", "README.md", "NOTICE.md", "LICENSE"):
        p = src / rel
        if p.exists():
            shutil.copy2(p, dst / rel)
    for rel in (
        "android/handheld/build.rs",
        "web/build.rs",
        "assets/i18n/skip.txt",
        "docs/dev/merge-gate.md",
        "docs/user/romm.md",
        "docs/user/tour.md",
        "docs/user/android-mvp.md",
        "docs/user/index.md",
        "docs/user/brick-index.md.inc",
        "scripts/test-paperplane.py",
        "scripts/check-changelog.py",
        "scripts/test-check-changelog.py",
        "deploy/paperplane/frontend/frontend.json",
        "deploy/paperplane/frontend/overlay/frontend/pocket-ui/app/hwroot/usr/bin/brightness",
        "deploy/paperplane/frontend/overlay/frontend/pocket-ui/start.sh",
        "deploy/paperplane/frontend/overlay/frontend/pocket-ui/app/hwroot/usr/bin/game-end",
        "deploy/paperplane/frontend/overlay/frontend/pocket-ui/app/es_systems.cfg",
    ):
        p = src / rel
        if p.exists():
            (dst / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(p, dst / rel)
    for folder in ("src", "tests", "android", "examples", "mini", "web"):
        base = src / folder
        if not base.exists():
            continue
        for rs in base.rglob("*.rs"):
            if rs.is_symlink():
                continue
            target = dst / rs.relative_to(src)
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(rs, target)


def git(cwd, *args):
    subprocess.run(
        ["git", "-C", str(cwd), *args],
        check=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env={
            "PATH": "/usr/local/bin:/usr/bin:/bin",
            "GIT_CONFIG_GLOBAL": "/dev/null",
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_AUTHOR_NAME": "Test",
            "GIT_AUTHOR_EMAIL": "t@example.invalid",
            "GIT_COMMITTER_NAME": "Test",
            "GIT_COMMITTER_EMAIL": "t@example.invalid",
        },
    )


def main():
    root = Path(sys.argv[1] if len(sys.argv) > 1 else Path(__file__).resolve().parent.parent).resolve()
    mod = load_gate_select(root)

    # Real repository tree checks: docs, manual, scripts, and fail-closed full cases.
    check(mod, root, ["README.md"], "docs", "real tree: README.md -> docs")
    check(mod, root, ["docs/dev/merge-gate.md"], "docs", "real tree: docs/dev/merge-gate.md -> docs")
    check(mod, root, ["assets/i18n/skip.txt"], "docs", "real tree: assets/i18n/skip.txt -> docs")
    check(mod, root, ["README.md", "docs/dev/merge-gate.md", "assets/i18n/skip.txt"], "docs", "real tree: combined unembedded docs -> docs")

    # Manual lane: embedded docs/user/*.md covered by doc_checks, i18n and manual unit tests.
    check(mod, root, ["docs/user/romm.md"], "manual", "real tree: docs/user/romm.md -> manual")
    check(mod, root, ["docs/user/tour.md"], "manual", "real tree: docs/user/tour.md -> manual")
    check(mod, root, ["docs/user/systems.md", "docs/user/troubleshooting.md"], "manual", "real tree: multiple manual pages -> manual")
    # Manual pages read by integration tests or Brick feature stay full.
    check(mod, root, ["docs/user/android-mvp.md"], "full", "real tree: docs/user/android-mvp.md (android_suite) -> full")
    check(mod, root, ["docs/user/index.md"], "full", "real tree: docs/user/index.md (android_handheld_pages) -> full")
    check(mod, root, ["docs/user/brick-index.md.inc"], "full", "real tree: docs/user/brick-index.md.inc (brick feature) -> full")
    check(mod, root, ["docs/user/android-index.md.inc"], "full", "real tree: docs/user/android-index.md.inc (android_handheld_pages) -> full")
    check(mod, root, ["docs/user/pictures/shelf.webp"], "full", "real tree: docs/user/pictures/shelf.webp -> full")

    # Scripts lane: allowlisted non-critical scripts with dedicated fast suites and zero Rust references.
    pp_bin = "deploy/paperplane/frontend/overlay/frontend/pocket-ui/app/hwroot/usr/bin"
    check(mod, root, [f"{pp_bin}/brightness"], "scripts", "real tree: PaperPlane brightness -> scripts")
    check(mod, root, [f"{pp_bin}/timedatectl", "deploy/paperplane/frontend/frontend.json"], "scripts", "real tree: PaperPlane helper + frontend.json -> scripts")
    check(mod, root, ["scripts/test-paperplane.py"], "scripts", "real tree: scripts/test-paperplane.py -> scripts")
    check(mod, root, ["scripts/check-changelog.py", "scripts/test-check-changelog.py"], "scripts", "real tree: changelog scripts -> scripts")
    check(mod, root, ["scripts/test-reader-inventory.py"], "scripts", "real tree: test-reader-inventory.py -> scripts")
    check(mod, root, ["scripts/curator-audit.py", "scripts/test-curator-data.py"], "scripts", "real tree: curator audit/tests -> scripts")

    # Fail-closed full cases: critical scripts, embedded/Rust-referenced files, mixed lanes, unknown scripts.
    check(mod, root, ["deploy/paperplane/frontend/overlay/frontend/pocket-ui/start.sh"], "full", "real tree: PaperPlane start.sh (critical) -> full")
    check(mod, root, [f"{pp_bin}/game-end"], "full", "real tree: PaperPlane game-end (critical) -> full")
    check(mod, root, ["scripts/device_transfer.py"], "full", "real tree: scripts/device_transfer.py (critical) -> full")
    check(mod, root, ["scripts/test-device-transfer.py"], "full", "real tree: scripts/test-device-transfer.py (critical) -> full")
    check(mod, root, ["deploy/paperplane/frontend/overlay/frontend/pocket-ui/app/es_systems.cfg"], "full", "real tree: PaperPlane es_systems.cfg (embedded/user_journeys) -> full")
    check(mod, root, ["scripts/reader-inventory.py"], "full", "real tree: scripts/reader-inventory.py (read by data_sources) -> full")
    check(mod, root, ["scripts/i18n-extract.py"], "full", "real tree: scripts/i18n-extract.py (read by i18n_snapshots) -> full")
    check(mod, root, ["scripts/wayland-stub.py"], "full", "real tree: scripts/wayland-stub.py (used by Rust tests) -> full")
    check(mod, root, ["scripts/gate.sh"], "full", "real tree: scripts/gate.sh -> full")
    check(mod, root, ["scripts/build-curatordb.py"], "full", "real tree: scripts/build-curatordb.py (referenced in curatordb.rs) -> full")
    check(mod, root, ["NOTICE.md"], "full", "real tree: NOTICE.md -> full")
    check(mod, root, ["LICENSE"], "full", "real tree: LICENSE -> full")
    check(mod, root, ["src/main.rs"], "full", "real tree: src/main.rs -> full")
    check(mod, root, ["docs/DEVICES.md"], "full", "real tree: docs/DEVICES.md (checked by devices_tests) -> full")
    check(mod, root, ["docs/ROCKNIX-CONTRACT.md"], "full", "real tree: docs/ROCKNIX-CONTRACT.md (checked by os_compat) -> full")
    check(mod, root, ["README.md", "src/main.rs"], "full", "real tree: docs + source -> full")
    check(mod, root, ["README.md", "docs/user/tour.md"], "full", "real tree: mixed docs + manual -> full")
    check(mod, root, ["README.md", "scripts/test-paperplane.py"], "full", "real tree: mixed docs + scripts -> full")
    check(mod, root, ["docs/user/tour.md", f"{pp_bin}/brightness"], "full", "real tree: mixed manual + scripts -> full")
    check(mod, root, [f"{pp_bin}/brightness", "deploy/paperplane/frontend/overlay/frontend/pocket-ui/start.sh"], "full", "real tree: allowlisted + critical script -> full")

    # Fail-closed adversarial mutations on an isolated copy of the real tree.
    with tempfile.TemporaryDirectory(prefix="test-gate-select-") as td:
        tmp = Path(td)
        copy_minimal_real_tree(root, tmp)
        check(mod, tmp, ["README.md"], "docs", "isolated real copy baseline: README.md -> docs")
        check(mod, tmp, ["docs/user/tour.md"], "manual", "isolated real copy baseline: docs/user/tour.md -> manual")
        check(mod, tmp, [f"{pp_bin}/brightness"], "scripts", "isolated real copy baseline: brightness -> scripts")

        # 1. Unknown dynamic include_str!(foo!()) must fail closed to full for all lanes.
        injected = tmp / "src/injected_unknown_macro.rs"
        injected.write_text("const X: &str = include_str!(foo!());\n")
        check(mod, tmp, ["README.md"], "full", "injected include_str!(foo!()) -> full (docs)")
        check(mod, tmp, ["docs/user/tour.md"], "full", "injected include_str!(foo!()) -> full (manual)")
        check(mod, tmp, [f"{pp_bin}/brightness"], "full", "injected include_str!(foo!()) -> full (scripts)")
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

        # 10. Dynamically injecting a Rust reference to an allowlisted script or manual page forces full.
        injected_test = tmp / "tests/injected_ref.rs"
        injected_test.write_text(f'const S: &str = "{pp_bin}/brightness";\n')
        check(mod, tmp, [f"{pp_bin}/brightness"], "full", "injected Rust test ref to brightness -> full")
        injected_test.write_text('const M: &str = "{ROOT}/docs/user/tour.md";\n')
        check(mod, tmp, ["docs/user/tour.md"], "full", "injected Rust test ref to docs/user/tour.md -> full")
        injected_test.unlink()

        # 11. Git --base proof: content-only M passes; add, delete, rename, mode change fail closed to full.
        git(tmp, "init", "-q", "-b", "main")
        git(tmp, "add", "-A")
        git(tmp, "commit", "-qm", "base")

        # Content-only modification of existing regular file.
        (tmp / "README.md").write_text((tmp / "README.md").read_text() + "\nextra\n")
        check(mod, tmp, ["README.md"], "docs", "git --base: content-only M README.md -> docs", base_ref="main")
        git(tmp, "checkout", "--", "README.md")

        # Mode change (chmod +x) must fail closed to full.
        (tmp / "README.md").chmod(0o755)
        check(mod, tmp, ["README.md"], "full", "git --base: mode change on README.md -> full", base_ref="main")
        (tmp / "README.md").chmod(0o644)

        # Deleted file must fail closed to full.
        (tmp / "docs/user/tour.md").unlink()
        check(mod, tmp, ["docs/user/tour.md"], "full", "git --base: deleted docs/user/tour.md -> full", base_ref="main")
        git(tmp, "checkout", "--", "docs/user/tour.md")

        # Newly added file must fail closed to full.
        new_doc = tmp / "docs/dev/brand-new.md"
        new_doc.write_text("# New\n")
        git(tmp, "add", "docs/dev/brand-new.md")
        check(mod, tmp, ["docs/dev/brand-new.md"], "full", "git --base: newly added doc -> full", base_ref="main")
        git(tmp, "rm", "-qf", "docs/dev/brand-new.md")

        # Committed content-only change checked with --base and --tip.
        (tmp / pp_bin / "brightness").write_text((tmp / pp_bin / "brightness").read_text() + "\n# note\n")
        git(tmp, "checkout", "-qb", "script-branch")
        git(tmp, "commit", "-qam", "edit brightness")
        check(mod, tmp, [f"{pp_bin}/brightness"], "scripts", "git --base --tip: committed M brightness -> scripts", base_ref="main", tip_ref="HEAD")
        git(tmp, "checkout", "-q", "main")

        # 12. --run-scripts rejects missing save-guard, 0 tests, and syntax errors.
        bad_tree = tmp / "scripts-runner-check"
        (bad_tree / "scripts").mkdir(parents=True)
        (bad_tree / "scripts/test-paperplane.py").write_text("import sys\nprint('Ran 0 tests in 0.001s\\n\\nOK')\n")
        rc = mod.run_scripts_lane(bad_tree, ["scripts/test-paperplane.py"])
        assert rc != 0, "0-test PaperPlane stub must fail"
        print("ok scripts-runner rejects 0-test PaperPlane suite")

        (bad_tree / "scripts/test-paperplane.py").write_text(
            "import sys\nprint('test_other (__main__.Frontend) ... ok\\nRan 1 test in 0.001s\\n\\nOK')\n"
        )
        rc = mod.run_scripts_lane(bad_tree, ["scripts/test-paperplane.py"])
        assert rc != 0, "PaperPlane stub without test_game_saves_before_the_session_ends must fail"
        print("ok scripts-runner rejects PaperPlane suite missing save-before-session-end guard")

        (bad_tree / "scripts/test-paperplane.py").write_text(
            "import sys\nprint('test_game_saves_before_the_session_ends (__main__.Frontend) ... ok\\nRan 2 tests in 0.001s\\n\\nOK')\n"
        )
        rc = mod.run_scripts_lane(bad_tree, ["scripts/test-paperplane.py"])
        assert rc == 0, "valid PaperPlane stub with save-guard must pass"
        print("ok scripts-runner accepts PaperPlane suite with save-guard")

        (bad_tree / "scripts/test-paperplane.py").write_text("def broken(:\n")
        rc = mod.run_scripts_lane(bad_tree, ["scripts/test-paperplane.py"])
        assert rc != 0, "Python syntax error must fail scripts-runner"
        print("ok scripts-runner rejects Python syntax error")

        # 12b. Inverted docs rule: any Rust test outside _DOCS_UNIT_READERS reading a root .md forces it to full.
        extra_reader = tmp / "src/extra_readme_reader.rs"
        extra_reader.write_text('fn check() { let _ = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md")); }\n')
        check(mod, tmp, ["README.md"], "full", "extra Rust reader of /README.md -> full")
        extra_reader.write_text('fn check() { let _ = format!("{}/CONTRIBUTING.md", env!("CARGO_MANIFEST_DIR")); }\n')
        check(mod, tmp, ["CONTRIBUTING.md"], "full", "extra Rust reader of {}/CONTRIBUTING.md -> full")
        extra_reader.unlink()

        check(mod, tmp, ["scripts/source-guards.py"], "full", "gate/pre-queue guard scripts/source-guards.py -> full")
        check(mod, tmp, ["README.md"], "docs", "isolated real copy restored -> docs")

    print("all gate-select self-tests passed")


if __name__ == "__main__":
    main()
