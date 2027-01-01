#!/usr/bin/env python3
"""build-scripts-fresh.py TARGET_DIR CRATE_DIR... -- COMMAND...: build scripts fresh by content, not by file time.

cargo compiles a crate's build.rs into a program and builds that program again only when one of its source files has a
newer file time than the last compile. Where one target folder serves several source trees (the gate and the build
wrappers rsync worktrees with their file times to one path), a newer build.rs can carry an older time: cargo then runs
the OLD program. 27.11.2026 (twice on a gate machine): android/handheld's build script, which takes the root build.rs
in with `#[path = "../../build.rs"]`, came from a build.rs before screenscraper_dev existed, wrote no
`$OUT_DIR/screenscraper_dev.txt`, and `src/screenscraper.rs` did not compile.

This hashes the build script's sources (CRATE_DIR/build.rs and every file it takes in through `#[path]`, `include!`,
`include_str!` or `include_bytes!`, followed through those files) and keeps, in TARGET_DIR/.build-scripts-fresh/, the
hash the last COMMAND of this kind ran with: per crate (its path in the repository, as cargo shares a build script's
program between checkouts at other paths) and per kind of build (profile, target, features: each has a program of its
own). A different hash, or none yet: CRATE_DIR/build.rs gets the time now (newer than any program in the folder), so
cargo compiles the script again; the shared files keep their times. The same when the last COMMAND of this kind ran for
another checkout: cargo names a crate by its path inside the repository and compares file times only, so a checkout
whose files are older than the other one's build would be taken for built, with the other one's result (an error that is
only in this one would pass). A build script that runs again makes cargo look at everything that depends on it. Then
COMMAND runs, under a lock on the folder (cargo's own lock covers only cargo, and another tree's compile between our
look and our build would be taken as fresh). The hash is kept only after COMMAND succeeded; after a failed or a killed
build there is none (cargo may have compiled this tree's script before it failed), so the next build of any tree looks
again. Name every crate whose build script the build compiles (android/'s launcher builds the root crate's too:
`. android`).
Exit: COMMAND's; 2 on a usage error or when the sources can't be read or touched.
"""
import fcntl
import hashlib
import os
import re
import subprocess
import sys
import time

TAKES_IN = re.compile(r'#\[path\s*=\s*r?#*"([^"]+)"|\binclude(?:_str|_bytes)?!\s*[({\[]\s*r?#*"([^"]+)"')
# The arguments that pick a build script's program (not: quiet, locked, manifest, which crate's tests).
KIND_ARGS = re.compile(r"^--(release|profile|target|features|all-features|no-default-features)(=.*)?$")


def sources(build_rs):
    """build.rs and every file it takes in, each once, in a stable order."""
    seen, todo = [], [os.path.realpath(build_rs)]
    while todo:
        p = todo.pop(0)
        if p in seen or not os.path.isfile(p):
            continue
        seen.append(p)
        text = open(p, encoding="utf-8", errors="replace").read()
        for m in TAKES_IN.finditer(text):
            rel = m.group(1) or m.group(2)
            todo.append(os.path.realpath(os.path.join(os.path.dirname(p), rel)))
    return seen


def digest(files, base):
    h = hashlib.sha256()
    for p in files:
        h.update(os.path.relpath(p, base).encode() + b"\0")
        with open(p, "rb") as f:
            h.update(f.read() + b"\0")
    return h.hexdigest()


def kind(command):
    """The build's kind from cargo's arguments ("--release" is "--profile release")."""
    command = [x for c in command for x in (["--profile", "release"] if c == "--release" else [c])]
    out, take = [], False
    for x in command:
        if take:
            out.append(x)
            take = False
        elif KIND_ARGS.match(x):
            out.append(x)
            take = "=" not in x and x not in ("--release", "--all-features", "--no-default-features")
    return " ".join(out)


def repo_root(start):
    """The checkout's root: the closest folder at or above the crate that has this script in scripts/, so a crate's name
    is the same in every checkout and no two crates share one (android/handheld lies in a folder without a Cargo.toml).
    A crate outside such a checkout is its own root."""
    d = here = os.path.realpath(start)
    while not os.path.isfile(os.path.join(d, "scripts", "build-scripts-fresh.py")):
        if os.path.dirname(d) == d:
            return here
        d = os.path.dirname(d)
    return d


def refresh(stamps, crate, command):
    """(stamp, hash) to keep once the build succeeded, when the build script was made to compile again; else None."""
    build_rs = os.path.join(crate, "build.rs")
    if not os.path.isfile(build_rs):
        return None
    root = repo_root(crate)
    files = sources(build_rs)
    now = digest(files, root)
    now += " " + root   # the sources and the checkout they were built from
    name = os.path.relpath(os.path.realpath(crate), root) + "\0" + kind(command)
    stamp = os.path.join(stamps, hashlib.sha256(name.encode()).hexdigest()[:24])
    try:
        kept = open(stamp).read()
    except OSError:
        kept = None
    if kept == now + "\n":   # with its line end: a stamp that was cut off counts for nothing
        return None
    # From here on the folder no longer holds what the stamp says, also when this run is killed.
    if kept is not None:
        os.remove(stamp)
    t = time.time()
    os.utime(build_rs, (t, t))
    same_sources = kept is not None and kept.split(" ", 1)[0] == now.split(" ", 1)[0]
    why = "new to this target folder" if kept is None else "another checkout was built here" if same_sources else "its sources changed by content"
    print(f"build-scripts-fresh: {os.path.relpath(crate)} ({kind(command) or 'default'}): build script compiled again ({why})",
          file=sys.stderr)
    return stamp, now


def main(argv):
    if "--" not in argv or argv.index("--") < 2 or len(argv) < argv.index("--") + 2:
        sys.stderr.write(__doc__)
        return 2
    cut = argv.index("--")
    target, crates, command = argv[0], argv[1:cut], argv[cut + 1:]
    stamps = os.path.join(target, ".build-scripts-fresh")
    try:
        os.makedirs(stamps, exist_ok=True)
        lock = open(os.path.join(stamps, "lock"), "w")
        fcntl.flock(lock, fcntl.LOCK_EX)
        keep = [k for k in (refresh(stamps, c, command) for c in crates) if k]
    except OSError as e:
        print(f"build-scripts-fresh: {e}", file=sys.stderr)
        return 2
    # the lock is held while COMMAND runs (Python's files are not inherited: the child holds no copy of it)
    rc = subprocess.call(command)
    for stamp, now in keep:
        if rc == 0:
            with open(stamp, "w") as f:
                f.write(now + "\n")
        else:
            # cargo may have compiled this tree's build script before it failed: whatever was kept no longer says what
            # the folder holds, so the next build of any tree looks again
            try:
                os.remove(stamp)
            except FileNotFoundError:
                pass
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
