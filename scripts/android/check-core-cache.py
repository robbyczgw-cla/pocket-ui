#!/usr/bin/env python3
"""Check an Android core cache before packaging. Only --refresh may write to it."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys


def cores(path):
    records = json.loads(path.read_text())["cores"]
    by_id = {core["id"]: core for core in records}
    if not by_id or len(by_id) != len(records):
        raise ValueError(f"{path}: empty or duplicate core list")
    return by_id


def check(lock, manifest, refresh):
    wanted, cached = cores(lock), cores(manifest)
    missing = sorted(wanted.keys() - cached.keys())
    extra = sorted(cached.keys() - wanted.keys())
    stale = list(missing)
    issues = []
    if missing or extra:
        issues.append(f"missing {missing or '-'}, not in the lock {extra or '-'}")
    for cid in sorted(wanted.keys() & cached.keys()):
        for field in ("revision", "systems"):
            expected = wanted[cid][field]
            actual = cached[cid].get(field)
            # Packaging compares the entire record, including system order.
            if expected != actual:
                issues.append(f"{cid} {field}: expected {expected}, found {actual}")
                stale.append(cid)
    if not issues:
        print(f"core cache ok: {len(wanted)} cores as android/cores.lock.json ({', '.join(sorted(wanted))})")
        return
    targets = " ".join(sorted(set(stale)))
    message = f"RED: core cache {manifest} does not match android/cores.lock.json: " + "; ".join(issues)
    if extra:
        sys.exit(message + ". Use a clean cache.")
    if not refresh:
        sys.exit(message + f". Rebuild with ANDROID_CORES='{targets}' ANDROID_RELEASE_SOURCES=1 scripts/android/build-cores.sh")
    root = Path(__file__).resolve().parents[2]
    if lock.resolve() != (root / "android/cores.lock.json").resolve() or manifest.name != "manifest.json":
        sys.exit("Refresh requires this checkout's lock and a cache manifest.json")
    print(message, file=sys.stderr)
    subprocess.run([str(root / "scripts/android/build-cores.sh")], check=True, cwd=root,
                   env=dict(os.environ, ANDROID_CORES=targets, ANDROID_CORE_CACHE=str(manifest.resolve().parent),
                            ANDROID_RELEASE_SOURCES="1"))
    check(lock, manifest, False)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lock", type=Path)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("--refresh", action="store_true", help="rebuild missing or stale cores in a writable cache")
    args = parser.parse_args()
    try:
        check(args.lock, args.manifest, args.refresh)
    except (OSError, KeyError, TypeError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"RED: cannot check core cache: {error}")
