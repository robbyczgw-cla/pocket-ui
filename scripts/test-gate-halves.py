#!/usr/bin/env python3
"""scripts/gate-halves.py on a small crate with the real compiler: both halves together are the whole test program, none of
the three passes for another in one target folder, and a half is compiled again when a file of it changes."""
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import time

TOOL = pathlib.Path(__file__).resolve().with_name("gate-halves.py")
with tempfile.TemporaryDirectory() as tmp:
    tree = pathlib.Path(tmp, "tree")
    env = {k: v for k, v in os.environ.items() if not k.startswith(("RUSTC", "CARGO_BUILD", "CARGO_PROFILE", "RUSTFLAGS"))}
    env.update(CARGO_TARGET_DIR=f"{tmp}/target", CARGO_TERM_COLOR="never", CARGO_NET_OFFLINE="true", TMPDIR=f"{tmp}/run")
    os.mkdir(env["TMPDIR"])

    def put(path, text):
        (tree / path).parent.mkdir(parents=True, exist_ok=True)
        (tree / path).write_text(text)

    def tool(*args):
        return subprocess.run([sys.executable, "-I", TOOL, *args], cwd=tree, env=env, check=True, capture_output=True, text=True).stdout.strip()

    def tests(half=None, *flags):
        """(the library's test names, whether cargo compiled, its output)"""
        e = dict(env, RUSTC_WORKSPACE_WRAPPER=tool("wrapper", half)) if half else env
        p = subprocess.run(["cargo", "test", "--offline", "--lib", *flags], cwd=tree, env=e, capture_output=True, text=True)
        return set(re.findall(r"^test (\S+) \.\.\. ok$", p.stdout, re.M)), "Compiling" in p.stderr, p

    put("Cargo.toml", '[package]\nname = "pocket-ui"\nversion = "0.0.0"\nedition = "2021"\n[features]\nbrick = []\n')
    put("assets/word.txt", "word")
    names = [f"m{i}" for i in range(12)] + ["manual", "font", "rights", "locked"]
    put("src/lib.rs", "".join(f"mod {n};\n" for n in names) + '#[cfg(test)]\n#[path = "../android/player/shared.rs"]\nmod shared;\n')
    body = '#[cfg(test)]\nmod tests {\n    #[test]\n    fn works() {\n        assert_eq!(include_str!("../assets/word.txt"), "word");\n        assert!(file!().starts_with("src/"));\n    }\n}\n'
    for n in names:
        put(f"src/{n}.rs", body)
    # Tests whose meaning depends on the host stay on half 1's, whatever their name.
    put("src/font.rs", body + '#[cfg(test)]\npub fn font() -> bool { std::env::var_os("POCKETUI_TEST_CJK_FONT").is_some() }\n')
    put("src/rights.rs", body + "// geteuid\n")
    put("src/locked.rs", body + "// from_mode(0o000)\n")
    put("android/player/shared.rs", "#[test]\nfn shared_works() {}\n")

    whole, _, p = tests()
    assert len(whole) == 17, p.stdout + p.stderr
    one, _, p1 = tests("1")
    two, _, p2 = tests("2")
    assert one and two and not one & two and one | two == whole, (one, two, p1.stderr, p2.stderr)
    assert {f"{n}::tests::works" for n in ("manual", "font", "rights", "locked")} <= one, f"these tests belong to half 1: {one}"
    for half, expected in ((None, whole), ("1", one), ("2", two)):
        found, compiled, _ = tests(half)
        assert found == expected and not compiled, f"half {half} in a shared target folder: {found}, compiled {compiled}"
    assert tests("2", "--features", "brick")[0] == whole, "a Brick build is never divided"

    # Suites start the program by the path cargo names in a variable with a hyphen; a shell in between would drop it.
    put("src/main.rs", "fn main() {}\n")
    put("tests/program.rs", '#[test]\nfn starts() {\n    assert!(std::process::Command::new(env!("CARGO_BIN_EXE_pocket-ui")).status().unwrap().success());\n}\n')
    for half in ("1", "2"):
        _, _, p = tests(half, "--test", "program")
        assert p.returncode == 0 and "test starts ... ok" in p.stdout, f"half {half}: {p.stdout}{p.stderr}"

    time.sleep(1.1)
    changed = next(iter(two)).split("::")[0]
    path = "android/player/shared.rs" if changed == "shared" else f"src/{changed}.rs"
    put(path, (tree / path).read_text() + "#[test]\nfn added() {}\n")
    assert tests("2")[0] == two | {f"{changed}::added"} and tests("1")[0] == one, "a changed file reaches its half"

    for n in range(40):
        put(f"tests/suite_{n}.rs", 'fn main() { std::process::Command::new("node"); }\n' if n % 10 == 0 else "fn main() {}\n")
    suites = ["--lib", "--bins"] + [x for n in range(40) for x in ("--test", f"suite_{n}")]
    a, b = tool("targets", "1", *suites).split(), tool("targets", "2", *suites).split()
    assert "--bins" in a and "--bins" not in b and a[0] == b[0] == "--lib"
    sa, sb = ({x for x in side if x.startswith("suite_")} for side in (a, b))
    assert sa and sb and not sa & sb and len(sa | sb) == 40 and {f"suite_{n}" for n in (0, 10, 20, 30)} <= sa, (sa, sb)
    before = tool("id", *suites)
    assert before == tool("id", *suites) != tool("id", *suites[:-2]), "the division names its suites"
    moved = next(iter(sb))
    put(f"tests/{moved}.rs", '// "node"\nfn main() {}\n')
    assert moved in tool("targets", "1", *suites).split() and tool("id", *suites) != before, "a suite that changes sides changes the division"

    # A compiler killed for memory must look killed: the queue then blames the host, not the change.
    killed = subprocess.run([sys.executable, "-I", TOOL, "rustc", "1", "sh", "-c", "kill -9 $$", "src/lib.rs", "--test"], cwd=tree, env=env)
    assert killed.returncode == -9, killed.returncode
    assert os.listdir(env["TMPDIR"]) == [], "no mirror is left behind"
print("gate-halves: both halves are the whole, apart in one target folder, and follow changes")
