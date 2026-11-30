#!/usr/bin/env python3
"""Single source of truth for per-model / Android (SoC class + RAM) anonymous usage assets.

Each GitHub release v<X.Y.Z> attaches one tiny static JSON asset `update-check-<slug>.json`
for every entry below (73 files, ~70 bytes each). GitHub's per-asset `download_count` gives
anonymous daily checks per model (chip + RAM follow from the model) and version with zero server.

Usage:
  scripts/usage-check-assets.py --list
  scripts/usage-check-assets.py --generate OUTDIR VERSION
"""
import argparse
import json
import os
import sys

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
    ("miniloong", "rk3566", "RK3566", "2 GB"),
    ("rgdsplus", "rk3566", "RK3568", "1 GB"),
    # Rockchip RK3326 (ROCKNIX)
    ("r36s", "rk3326", "RK3326", "1 GB"),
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


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--list", action="store_true", help="Print one asset filename per line")
    ap.add_argument("--slugs", action="store_true", help="Print one slug per line")
    ap.add_argument("--generate", nargs=2, metavar=("OUTDIR", "VERSION"), help="Write all JSON files into OUTDIR")
    args = ap.parse_args()
    seen = set()
    for slug, *_ in TARGETS:
        assert slug not in seen, f"duplicate slug {slug}"
        seen.add(slug)
    if args.slugs:
        for slug, *_ in TARGETS:
            print(slug)
    elif args.list:
        for slug, *_ in TARGETS:
            print(f"update-check-{slug}.json")
    elif args.generate:
        outdir, version = args.generate
        os.makedirs(outdir, exist_ok=True)
        for slug, family, chip, ram in TARGETS:
            path = os.path.join(outdir, f"update-check-{slug}.json")
            payload = {"slug": slug, "family": family, "chip": chip, "ram": ram, "version": version}
            with open(path, "w", encoding="utf-8") as f:
                f.write(json.dumps(payload, separators=(",", ":")) + "\n")
    else:
        ap.error("pass --list, --slugs, or --generate OUTDIR VERSION")


if __name__ == "__main__":
    main()
