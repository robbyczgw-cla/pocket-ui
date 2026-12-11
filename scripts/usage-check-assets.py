#!/usr/bin/env python3
"""Single source of truth for per-model / Android (SoC class + RAM) anonymous usage count files.

Since 0.8.2 every version's files live on ONE separate, permanent counter release (tag COUNTER_TAG, a prerelease that is
never Latest), named `update-check-<version>-<slug>.json` (83 files per version since the RG Vita Pro row, `--slugs | wc -l`; ~80 bytes each). GitHub's per-asset
`download_count` gives anonymous daily checks per model (chip + RAM follow from the model) and version with zero server.
0.8.1 builds keep fetching `v0.8.1/update-check-<slug>.json` (that release keeps its old assets).

GitHub allows MAX_ASSETS files per release: one counter release holds about MAX_ASSETS // 83 = 12 versions. When the next
version does not fit, `--plan` fails: bump COUNTER_TAG here and USAGE_COUNTER_TAG in src/update_hint.rs (`usage-2`, ...)
in the release tree; older builds keep counting on the older tag, nothing is ever deleted or overwritten.

Usage:
  scripts/usage-check-assets.py --tag                       the counter release tag devices of this tree fetch from
  scripts/usage-check-assets.py --slugs                     one slug per line
  scripts/usage-check-assets.py --list VERSION              one file name per line
  scripts/usage-check-assets.py --generate OUTDIR VERSION   write the files (deterministic bytes)
  scripts/usage-check-assets.py --plan OUTDIR VERSION GH_TSV
      GH_TSV = the counter release's current assets as "name<TAB>size<TAB>state[<TAB>id]" lines (state is
      required: only it tells a broken "starter" upload from a finished one) (empty file = new
      release). A file of VERSION whose state is not "uploaded" (GitHub leaves an empty "starter" asset after a failed
      upload) counts as missing: the kit deletes it (it never had a count) and uploads the file again.
      Prints the local files still to upload (one path per line). Fails (exit 1) when a file of this version is already
      on the release with another size (never --clobber: that resets its count), or when the release would exceed
      MAX_ASSETS. Warns on stderr when fewer than two more versions fit.
"""
import argparse
import json
import os
import re
import sys

COUNTER_TAG = "usage-1"
MAX_ASSETS = 1000
VERSION_RE = re.compile(r"^[0-9]+(\.[0-9]+)+$")

# (slug, family, chip, ram)
TARGETS = [
    # SM8250 (ROCKNIX)
    ("miniv2", "sm8250", "SM8250", "6 GB"),
    ("mini", "sm8250", "SM8250", "6 GB"),
    ("rp5", "sm8250", "SM8250", "8 GB"),
    ("flip2", "sm8250", "SM8250", "8 GB"),
    # SM4450 (ROCKNIX)
    ("rp-classic", "sm4450", "SM4450", "4-6 GB"),
    # SM8550 (ROCKNIX)
    ("rp6", "sm8550", "SM8550", "8-12 GB"),
    ("nova", "sm8550", "SM8550", "8-12 GB"),
    ("odin2", "sm8550", "SM8550", "8-16 GB"),
    ("odin2mini", "sm8550", "SM8550", "8-12 GB"),
    ("odin2portal", "sm8550", "SM8550", "8-16 GB"),
    # Allwinner H700 (ROCKNIX)
    ("rg28xx", "h700", "H700", "1 GB"),
    ("rg35xx-2024", "h700", "H700", "1 GB"),
    ("rg35xx-plus", "h700", "H700", "1 GB"),
    ("rg35xx-h", "h700", "H700", "1 GB"),
    ("rg35xx-pro", "h700", "H700", "1 GB"),
    ("rg35xx-sp", "h700", "H700", "1 GB"),
    ("rg40xx-h", "h700", "H700", "1 GB"),
    ("rg40xx-v", "h700", "H700", "1 GB"),
    ("rg34xx", "h700", "H700", "1 GB"),
    ("rg34xx-sp", "h700", "H700", "2 GB"),
    ("rg-sp", "h700", "H700", "1 GB"),
    ("rgcubexx", "h700", "H700", "1 GB"),
    # Rockchip RK3566 / RK3568 (ROCKNIX)
    ("rg353m", "rk3566", "RK3566", "2 GB"),
    ("rg353p", "rk3566", "RK3566", "2 GB"),
    ("rg353ps", "rk3566", "RK3566", "1 GB"),
    ("rg353v", "rk3566", "RK3566", "2 GB"),
    ("rg353vs", "rk3566", "RK3566", "1 GB"),
    ("rg503", "rk3566", "RK3566", "1 GB"),
    ("rgb30", "rk3566", "RK3566", "1 GB"),
    ("rgb20sx", "rk3566", "RK3566", "1 GB"),
    ("rk2023", "rk3566", "RK3566", "1 GB"),
    ("rg-arc-d", "rk3566", "RK3566", "2 GB"),
    ("rg-arc-s", "rk3566", "RK3566", "1 GB"),
    ("rgb10max3", "rk3566", "RK3566", "1 GB"),
    ("rgb20-pro", "rk3566", "RK3566", "1 GB"),
    ("miniloong", "rk3566", "RK3566", "2 GB"),
    ("x55", "rk3566", "RK3566", "2 GB"),
    ("rgdsplus", "rk3566", "RK3568", "1 GB"),
    # Rockchip RK3326 (ROCKNIX)
    ("r36s", "rk3326", "RK3326", "1 GB"),
    ("g350", "rk3326", "RK3326", "1 GB"),
    ("eeclone", "rk3326", "RK3326", "1 GB"),
    ("rgb20s", "rk3326", "RK3326", "1 GB"),
    ("rgb10x", "rk3326", "RK3326", "1 GB"),
    # Rockchip RK3576 (ROCKNIX)
    ("rg-vita-pro", "rk3576", "RK3576", "4 GB"),
    # Unisoc (pocket-ui OS / Linux)
    ("rg556", "rg556", "T820", "8 GB"),
    ("rgrotate", "rgrotate", "T618", "3 GB"),
    # TrimUI A133P (pocket-ui TrimUI card)
    ("brick", "brick", "A133P", "1 GB"),
    ("smartpro", "brick", "A133P", "1 GB"),
    ("brickpro", "brick", "A133P", "1 GB"),
    # dArkOS port boards
    ("darkos-rg353m", "darkos", "RK3566", "2 GB"),
    ("darkos-rg353v", "darkos", "RK3566", "1-2 GB"),
    ("darkos-rk2023", "darkos", "RK3566", "1 GB"),
    ("darkos-rg503", "darkos", "RK3566", "1 GB"),
    ("darkos-rgb30", "darkos", "RK3566", "1 GB"),
    ("darkos-rgb20pro", "darkos", "RK3566", "1 GB"),
    ("darkos-miniloong", "darkos", "RK3566", "2 GB"),
    ("darkos-rg351mp", "darkos", "RK3326", "1 GB"),
    ("darkos-g350", "darkos", "RK3326", "1 GB"),
    ("darkos-a10mini", "darkos", "RK3326", "1 GB"),
    ("darkos-r36s", "darkos", "RK3326", "1 GB"),
    ("darkos-rgb10", "darkos", "RK3326", "1 GB"),
    ("darkos-r36splus", "darkos", "RK3326", "1 GB"),
    ("darkos-r36max", "darkos", "RK3326", "1 GB"),
    ("darkos-r36ultra", "darkos", "RK3326", "1 GB"),
    # Per-family unknown-model fallbacks
    ("rocknix-other", "rocknix", "unknown", "unknown"),
    ("brick-other", "brick", "A133P", "unknown"),
    ("darkos-other", "darkos", "unknown", "unknown"),
    ("android-other", "android", "unknown", "unknown"),
]

ANDROID_SOC_CLASSES = [
    ("sm8250", "SM8250"),
    ("sm8550", "SM8550"),
    ("snapdragon", "Snapdragon"),
    ("t820", "T820"),
    ("mediatek", "MediaTek"),
    ("other", "other"),
]

ANDROID_RAM_BUCKETS = [
    ("4gb", "<=4 GB"),
    ("8gb", "6-8 GB"),
    ("12gb", "12+ GB"),
]

for soc_slug, soc_name in ANDROID_SOC_CLASSES:
    for ram_slug, ram_name in ANDROID_RAM_BUCKETS:
        TARGETS.append((f"android-{soc_slug}-{ram_slug}", "android", soc_name, ram_name))


def name(version, slug):
    return f"update-check-{version}-{slug}.json"


def check_version(version):
    # The plain release base version (what usage_base_version in src/update_hint.rs sends), never -android.N/-rc/-test.
    if not VERSION_RE.match(version):
        sys.exit(f"usage-check-assets: '{version}' is not a plain release version like 0.8.2")


def plan(outdir, version, gh_tsv):
    gh = {}
    ours = {name(version, slug) for slug, *_ in TARGETS}
    for line in open(gh_tsv, encoding="utf-8").read().splitlines():
        if line.strip():
            n, size, *rest = line.split("\t")
            if not rest:
                sys.exit(f"usage-check-assets: {gh_tsv} row '{n}' has no asset state: list name<TAB>size<TAB>state[<TAB>id]")
            if rest[0] != "uploaded" and n in ours:
                print(f"NOTE {n} is a broken upload ({rest[0]}): deleted and uploaded again in go", file=sys.stderr)
                continue
            gh[n] = int(size)
    upload, bad = [], []
    for slug, *_ in TARGETS:
        n = name(version, slug)
        path = os.path.join(outdir, n)
        if not os.path.getsize(path):
            bad.append(f"{path} is empty")
        elif n not in gh:
            upload.append(path)
        elif gh[n] != os.path.getsize(path):
            bad.append(f"{n} is already on {COUNTER_TAG} with {gh[n]} bytes, local {os.path.getsize(path)}")
    total = len(gh) + len(upload)
    per = len(TARGETS)
    if total > MAX_ASSETS:
        bad.append(f"{COUNTER_TAG} would hold {total} files (GitHub limit {MAX_ASSETS}): bump COUNTER_TAG here and "
                   f"USAGE_COUNTER_TAG in src/update_hint.rs to the next usage-N in the release tree")
    for b in bad:
        print("FAIL " + b, file=sys.stderr)
    if bad:
        sys.exit(1)
    left = (MAX_ASSETS - total) // per
    print(f"{COUNTER_TAG}: {len(gh)} files now, {len(upload)} to upload, {len(TARGETS) - len(upload)} of {version} already there; "
          f"room for {left} more version(s) after this", file=sys.stderr)
    if left < 2:
        print(f"NOTE {COUNTER_TAG} is nearly full: move the next release tree to the next usage-N", file=sys.stderr)
    for path in upload:
        print(path)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--tag", action="store_true", help="Print the counter release tag")
    ap.add_argument("--list", metavar="VERSION", help="Print one file name per line for VERSION")
    ap.add_argument("--slugs", action="store_true", help="Print one slug per line")
    ap.add_argument("--generate", nargs=2, metavar=("OUTDIR", "VERSION"), help="Write all JSON files into OUTDIR")
    ap.add_argument("--plan", nargs=3, metavar=("OUTDIR", "VERSION", "GH_TSV"), help="Print the files still to upload")
    args = ap.parse_args()
    seen = set()
    for slug, *_ in TARGETS:
        assert slug not in seen, f"duplicate slug {slug}"
        assert re.fullmatch(r"[a-z0-9]+(-[a-z0-9]+)*", slug), f"bad slug {slug}"
        seen.add(slug)
    if args.tag:
        print(COUNTER_TAG)
    elif args.slugs:
        for slug, *_ in TARGETS:
            print(slug)
    elif args.list:
        check_version(args.list)
        for slug, *_ in TARGETS:
            print(name(args.list, slug))
    elif args.generate:
        outdir, version = args.generate
        check_version(version)
        os.makedirs(outdir, exist_ok=True)
        for slug, family, chip, ram in TARGETS:
            path = os.path.join(outdir, name(version, slug))
            payload = {"slug": slug, "family": family, "chip": chip, "ram": ram, "version": version}
            with open(path, "w", encoding="utf-8") as f:
                f.write(json.dumps(payload, separators=(",", ":")) + "\n")
    elif args.plan:
        outdir, version, gh_tsv = args.plan
        check_version(version)
        plan(outdir, version, gh_tsv)
    else:
        ap.error("pass --tag, --list VERSION, --slugs, --generate OUTDIR VERSION or --plan OUTDIR VERSION GH_TSV")


if __name__ == "__main__":
    main()
