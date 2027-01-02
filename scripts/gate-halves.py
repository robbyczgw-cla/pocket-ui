#!/usr/bin/env python3
"""Two hosts share the merge gate's tests, and each builds only the tests it runs (docs/dev/merge-gate.md, "Two hosts").

The library's test program is the largest single compile. For half K it is compiled from a mirror of the source in which
every `#[test]` of the other half's files is switched off (`#[cfg(any())]`, same line, so positions stay). Modules and
their helpers stay, so nothing has to be moved by hand. Integration suites go to one half whole; the programs' own unit
tests go to half 1.

cargo runs the compiler through RUSTC_WORKSPACE_WRAPPER, whose path is part of cargo's file names: a half never replaces or
passes for the whole test program in a shared target folder. The path carries this file's hash, so another way of dividing
is another program too. Which half a file belongs to depends on its own path and text, never on the other files: a half that
cargo still holds from an earlier tree is divided the same way, because cargo compiles both again when that file changes.

usage: gate-halves.py wrapper K             write the compiler wrapper for half K (1 or 2), print its path
       gate-halves.py targets K OPTION...   the cargo target options of half K
       gate-halves.py id OPTION...          one word for the division of this tree: equal on both hosts or the halves don't match
       gate-halves.py names JUNIT           the tests a nextest run executed, one per line
       gate-halves.py rustc K RUSTC ARG...  the wrapper itself"""
import hashlib
import os
import re
import resource
import shutil
import signal
import subprocess
import sys
import tempfile
import time

# The share of the files without a fixed place that half 1 gets, in percent. It runs beside the gate's other stages on the
# slower host: with the fixed ones that is two fifths. SALT was chosen so that lines of test code and test time both agree.
SHARE = 28
SALT = "464"
# The gate's cheap checks run these library filters on half 1's host: doc_checks:: document_check:: manual:: i18n::
CHEAP = re.compile(r"doc_checks|document_check|manual|i18n")
# Tests that check less, or something else, depending on the host: half 1's host has the system's CJK font and node, and is
# not root, whom no file mode stops (0o000, 0o444, 0o555). Elsewhere they would pass without having looked.
HOST_BOUND = re.compile(r'POCKETUI_TEST_CJK_FONT|"node"|geteuid|\b0o0*[0-5][0-7]{2}\b|from_mode\(0\)|libc::(EPERM|EACCES)|PermissionDenied')
MIRRORED = ("src", "android")
SKIPPED = ("target", "build")


def half_of(key, text):
    """The half of a source file (its path) or an integration suite (its name)."""
    if HOST_BOUND.search(text) or key.endswith(".rs") and CHEAP.search(key):
        return 1
    return 1 if int(hashlib.sha256(f"{SALT}:{key}".encode()).hexdigest()[:8], 16) % 100 < SHARE else 2


def rust_files():
    for top in MIRRORED:
        for folder, dirs, files in os.walk(top):
            dirs[:] = sorted(d for d in dirs if d not in SKIPPED)
            for name in sorted(files):
                if name.endswith(".rs"):
                    yield f"{folder}/{name}"


def read(path):
    with open(path, encoding="utf-8", newline="") as f:
        return f.read()


def own_hash():
    with open(os.path.abspath(__file__), "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()[:12]


def target_dir():
    return os.path.abspath(os.environ.get("CARGO_TARGET_DIR") or "target")


def wrapper(half):
    folder = os.path.join(target_dir(), "gate-halves", f"{own_hash()}-{half}")
    os.makedirs(folder, exist_ok=True)
    shutil.copyfile(os.path.abspath(__file__), f"{folder}/halves.py.new")
    os.replace(f"{folder}/halves.py.new", f"{folder}/halves.py")
    with open(f"{folder}/rustc.new", "w") as f:
        # No shell in between: dash drops variables with a hyphen, and cargo passes CARGO_BIN_EXE_pocket-ui that way.
        f.write(f"#!{sys.executable} -I\nimport runpy, sys\n"
                f"sys.argv = ['halves.py', 'rustc', '{half}', *sys.argv[1:]]\n"
                f"runpy.run_path({folder + '/halves.py'!r}, run_name='__main__')\n")
    os.chmod(f"{folder}/rustc.new", 0o755)
    os.replace(f"{folder}/rustc.new", f"{folder}/rustc")
    print(f"{folder}/rustc")


def divided(half, options):
    out, rest = [], iter(options)
    for option in rest:
        if option == "--lib":
            out.append(option)
        elif option == "--bins":
            if half == 1:
                out.append(option)
        elif option == "--test":
            suite = next(rest)
            if half_of(suite, read(f"tests/{suite}.rs")) == half:
                out += [option, suite]
        else:
            sys.exit(f"gate-halves: cannot divide {option}")
    return out


def targets(half, options):
    print(" ".join(divided(half, options)))


def division(options):
    h = hashlib.sha256(repr([options, divided(1, options), divided(2, options)]).encode())
    for path in rust_files():
        text = read(path)
        h.update(f"{path} {half_of(path, text)} {text.count('#[test]')}\n".encode())
    print(f"{own_hash()}-{h.hexdigest()[:12]}")


def names(junit):
    import xml.etree.ElementTree as ET
    for suite in ET.parse(junit).getroot().iter("testsuite"):
        for case in suite.findall("testcase"):
            print(suite.get("name"), case.get("name"))


def mirror(tree, half):
    for entry in os.listdir("."):
        if entry not in MIRRORED:
            os.symlink(os.path.abspath(entry), f"{tree}/{entry}")
    for top in MIRRORED:
        for folder, dirs, files in os.walk(top):
            os.makedirs(f"{tree}/{folder}", exist_ok=True)
            linked = [d for d in dirs if d in SKIPPED or os.path.islink(f"{folder}/{d}")]
            dirs[:] = [d for d in dirs if d not in linked]
            for name in files + linked:
                path = f"{folder}/{name}"
                text = read(path) if name.endswith(".rs") and os.path.isfile(path) else ""
                if text and half_of(path, text) != half:
                    off = re.sub(r"(?m)^(\s*)#\[test\]", r"\1#[cfg(any())]", text)
                    if off != text:
                        with open(f"{tree}/{path}", "w", encoding="utf-8", newline="") as f:
                            f.write(off)
                        continue
                os.symlink(os.path.abspath(path), f"{tree}/{path}")


def rustc(half, command):
    library_tests = "--test" in command and "src/lib.rs" in command and 'feature="brick"' not in command
    if not library_tests:
        os.execvp(command[0], command)
    # The source arguments are relative, and every other path cargo passes is absolute: run from the mirror, the compiler
    # names the same relative files in its messages and in the list cargo checks for changes.
    tree = tempfile.mkdtemp(prefix="gate-half.")
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    try:
        mirror(tree, half)
        started = time.time()
        code = subprocess.run(command, cwd=tree).returncode
        peak = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss >> 10
        with open(os.path.join(target_dir(), "gate-halves", "last"), "w") as f:
            f.write(f"compiled in {time.time() - started:.0f} s, peak {peak} MB\n")
    finally:
        shutil.rmtree(tree, ignore_errors=True)
    if code < 0:
        # The caller tells a compiler killed for memory from a broken test by this signal.
        signal.signal(-code, signal.SIG_DFL) if -code != signal.SIGKILL else None
        os.kill(os.getpid(), -code)
    sys.exit(code)


def main(args):
    if len(args) < 2 and args != ["id"]:
        sys.exit(__doc__)
    verb = args[0]
    if verb == "id":
        return division(args[1:])
    if verb == "names":
        return names(args[1])
    if args[1] not in ("1", "2"):
        sys.exit("gate-halves: the half is 1 or 2")
    half = int(args[1])
    if verb == "wrapper":
        return wrapper(half)
    if verb == "targets":
        return targets(half, args[2:])
    if verb == "rustc":
        return rustc(half, args[2:])
    sys.exit(__doc__)


if __name__ == "__main__":
    main(sys.argv[1:])
