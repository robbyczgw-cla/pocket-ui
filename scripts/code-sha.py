#!/usr/bin/env python3
"""The code fingerprint of a commit: what a full test run of that commit proves, independent of commit history.

    python3 scripts/code-sha.py [REV] [--repo DIR]                  print code_sha=, version=, free= for REV (default HEAD)
    python3 scripts/code-sha.py --check RECEIPT [REV] [--repo DIR]  may REV carry RECEIPT's green full suite?

code_sha is SHA-256 over the mode, path and content id of every tracked file of REV except the free text: the top-level
README.md and CHANGELOG.md and the store texts under fastlane/. Nothing is compiled from those (a free file that an
include_str!/include_bytes! embeds counts as code again, found from the sources of REV itself). The unit tests and the
gate's fast checks that read them (the document checks, the CHANGELOG guard, the private-data scan) are cheap; a run that
carries a full suite runs those again (scripts/pre-release.sh --carry-full).

Everything else is code, on purpose:
  - Cargo.toml's version and the lock files: the program shows its version and picks its update tour from it
    (update::app_version, features::check_release_has_tour), so another version is another program to test.
  - docs/**: the manual is embedded in the program, and tests read the generated device and system pages.
  - assets/i18n/*: the translation tables are painted on every screen.

--check RECEIPT (a JSON receipt of scripts/full-suite.sh, or of a joined set of shards) passes when the receipt says
kind=full-suite, suite=gate-full-v1, verdict=green, mode=full, a gate or release profile and the same code_sha as REV.
It prints one line, "code-sha: carry ..." or "code-sha: NO ...", and when the receipt's commit is in this repository the
free files that differ. Exit 0 carry, 1 no carry, 2 usage or git error.
"""
import hashlib
import json
import posixpath
import re
import subprocess
import sys

DOMAIN = b"pocket-ui code-sha v1\n"
FREE = re.compile(r"^(README\.md|CHANGELOG\.md|fastlane/.+)$")
INCLUDE = re.compile(r'include_(?:str|bytes)!\s*\(\s*"([^"]+)"\s*\)')


def git(repo, *args):
    return subprocess.run(["git", "-C", repo, *args], check=True, capture_output=True).stdout


def embedded(repo, rev, paths):
    """Free paths that a Rust source of REV embeds with include_str!/include_bytes! (relative to that source)."""
    try:
        out = git(repo, "grep", "-I", "-n", "-E", r"include_(str|bytes)!", rev, "--", "*.rs").decode("utf-8", "replace")
    except subprocess.CalledProcessError as e:
        if e.returncode == 1:   # no match at all
            return set()
        raise
    hits = set()
    for line in out.splitlines():
        # REV:path:line:text
        _, path, _, text = line.split(":", 3)
        for target in INCLUDE.findall(text):
            full = posixpath.normpath(posixpath.join(posixpath.dirname(path), target))
            if full in paths:
                hits.add(full)
    return hits


def fingerprint(repo, rev):
    commit = git(repo, "rev-parse", "--verify", f"{rev}^{{commit}}").decode().strip()
    entries = []
    for raw in git(repo, "ls-tree", "-r", "-z", "--full-tree", commit).split(b"\0"):
        if not raw:
            continue
        meta, path = raw.split(b"\t", 1)
        mode, kind, oid = meta.split(b" ")
        entries.append((path.decode("utf-8", "surrogateescape"), mode.decode(), kind.decode(), oid.decode()))
    free = {p for p, *_ in entries if FREE.match(p)}
    free -= embedded(repo, commit, free)
    h = hashlib.sha256(DOMAIN)
    for path, mode, kind, oid in sorted(entries):
        if path in free:
            continue
        h.update(f"{mode} {kind} {oid}\t{path}\n".encode("utf-8", "surrogateescape"))
    version = ""
    try:
        toml = git(repo, "show", f"{commit}:Cargo.toml").decode()
        m = re.search(r'^version\s*=\s*"([^"]+)"', toml, re.M)
        version = m.group(1) if m else ""
    except subprocess.CalledProcessError:
        pass
    return {"commit": commit, "code_sha": h.hexdigest(), "version": version, "free": sorted(free)}


def check(repo, receipt_path, rev):
    try:
        with open(receipt_path, encoding="utf-8") as f:
            r = json.load(f)
    except (OSError, ValueError) as e:
        return 1, f"code-sha: NO carry: receipt {receipt_path} unreadable ({e})"
    if not isinstance(r, dict):
        return 1, f"code-sha: NO carry: receipt {receipt_path} is not a JSON object"
    want = {"kind": "full-suite", "suite": "gate-full-v1", "verdict": "green", "mode": "full"}
    for key, value in want.items():
        if r.get(key) != value:
            return 1, f"code-sha: NO carry: receipt {key}={r.get(key)!r}, wants {value!r}"
    if r.get("profile") not in ("gate", "release"):
        return 1, f"code-sha: NO carry: receipt profile={r.get('profile')!r}, wants gate or release"
    theirs = r.get("code_sha")
    if not isinstance(theirs, str) or not re.fullmatch(r"[0-9a-f]{64}", theirs):
        return 1, "code-sha: NO carry: the receipt names no code_sha (a suite from before scripts/code-sha.py)"
    mine = fingerprint(repo, rev)
    if theirs != mine["code_sha"]:
        why = ""
        sha = r.get("sha")
        if isinstance(sha, str) and re.fullmatch(r"[0-9a-f]{40}", sha):
            try:
                names = git(repo, "diff", "--name-only", "--no-renames", sha, mine["commit"]).decode().split()
                code = [n for n in names if not FREE.match(n) or n not in mine["free"]]
                why = f"; code changed since {sha[:12]}: {' '.join(code[:8])}{' ...' if len(code) > 8 else ''}"
            except subprocess.CalledProcessError:
                why = f"; the receipt's commit {sha[:12]} is not in this repository"
        return 1, (f"code-sha: NO carry: {mine['commit'][:12]} has code {mine['code_sha'][:12]}, the receipt "
                   f"{str(r.get('sha'))[:12]} has {theirs[:12]}{why}")
    differ = ""
    sha = r.get("sha")
    if isinstance(sha, str) and sha != mine["commit"]:
        try:
            names = git(repo, "diff", "--name-only", "--no-renames", sha, mine["commit"]).decode().split()
            differ = f"; free text differs: {' '.join(names) if names else 'none'}"
        except subprocess.CalledProcessError:
            differ = f"; the receipt's commit {sha[:12]} is not in this repository (content match only)"
    return 0, (f"code-sha: carry the green full suite of {str(sha)[:12]} ({r.get('seconds', '?')} s) to "
               f"{mine['commit'][:12]}: same code {mine['code_sha'][:12]}{differ}")


def main(argv):
    repo, receipt, args = ".", None, []
    it = iter(argv)
    for a in it:
        if a == "--repo":
            repo = next(it, None)
        elif a == "--check":
            receipt = next(it, None)
        elif a.startswith("-") or len(args) >= 1:
            print(__doc__.strip(), file=sys.stderr)
            return 2
        else:
            args.append(a)
    if repo is None or (receipt is None and "--check" in argv):
        print(__doc__.strip(), file=sys.stderr)
        return 2
    rev = args[0] if args else "HEAD"
    try:
        if receipt is not None:
            rc, line = check(repo, receipt, rev)
            print(line)
            return rc
        fp = fingerprint(repo, rev)
    except subprocess.CalledProcessError as e:
        print(f"code-sha: git failed: {' '.join(e.cmd[3:])}: {e.stderr.decode(errors='replace').strip()}", file=sys.stderr)
        return 2
    print(f"commit={fp['commit']}")
    print(f"code_sha={fp['code_sha']}")
    print(f"version={fp['version']}")
    print(f"free={len(fp['free'])} {' '.join(fp['free'])}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
