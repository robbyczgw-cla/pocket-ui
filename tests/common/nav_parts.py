"""Plan and validate full-matrix nav shards for scripts/pre-release.sh."""

import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import sys

evidence = runpy.run_path("scripts/nav-evidence.py")


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def partition(names, part):
    require(re.fullmatch(r"[1-9][0-9]*/[1-9][0-9]*", part), "expected K/N")
    k, n = map(int, part.split("/"))
    require(k <= n <= len(names), "empty or out-of-range shard")
    # Each translated case walks six combinations, unlike single-device cases.
    # Spread those first, then settings, overlays and first starts.
    # Group by screen size first so three shards each get all three sizes.
    def order(name):
        language, sep, size = name.partition("_every_page_overlay")
        return (not sep, size, language)

    ordered = sorted(names, key=order)
    return sorted(ordered[k - 1::n])


def check_log(log, expected):
    results = [line for line in log.splitlines() if line.startswith("test result:")]
    passed = sorted(re.findall(r"^test (\S+) \.\.\. ok$", log, re.M))
    require(len(results) == 1 and results[0].startswith(
        f"test result: ok. {len(expected)} passed; 0 failed; 0 ignored;"), "unclean nav result")
    require(passed == expected, "nav results differ from selected cases")


def main(action, listing, commit, tree, *args):
    names, digest = evidence["listed"](listing)
    require(names and len(set(names)) == len(names), "empty or duplicate nav list")
    require(os.environ.get("POCKETUI_FULL_MATRIX") == "1", "full matrix required")
    if action == "select":
        print(*partition(names, args[0]), sep="\n")
        return

    env = evidence["environment"]()
    host = env.pop("nav_host")
    threads = env.pop("nav_threads")
    require(env["nav_rustc"] != "unknown", "unknown toolchain")
    require(evidence["git"]("rev-parse", "HEAD") == commit and
            evidence["git"]("rev-parse", "HEAD^{tree}") == tree and
            not evidence["git"]("status", "--porcelain", "--untracked-files=no"),
            "checkout changed during nav")
    context = dict(kind="nav-part", commit=commit, tree=tree, matrix=1, list_sha256=digest, **env)
    if action == "record":
        part, path = args
        log = Path(path).read_text()
        check_log(log, partition(names, part))
        print(json.dumps(dict(context=context, part=part, host=host, threads=threads,
                              log=log, sha256=hashlib.sha256(log.encode()).hexdigest())))
        return

    require(action == "join" and args, "missing nav receipts")
    covered = []
    for path in args:
        data = json.loads(Path(path).read_text())
        require(data["context"] == context, f"{path}: different tree, list or environment")
        part = data["part"]
        cases = partition(names, part)
        require(int(part.split("/")[1]) == len(args), f"{path}: wrong shard count")
        log = data["log"]
        require(hashlib.sha256(log.encode()).hexdigest() == data["sha256"], f"{path}: changed log")
        check_log(log, cases)
        covered.extend(cases)
        print(f"nav {part} on {data['host']}, {len(cases)} cases, {data['sha256']}")
        print(log)
    require(sorted(covered) == names, "incomplete or overlapping nav shards")
    print(f"nav: all {len(names)} cases passed")


if __name__ == "__main__":
    try:
        main(*sys.argv[1:])
    except (OSError, ValueError, KeyError, TypeError) as error:
        sys.exit(f"nav: {error}")
