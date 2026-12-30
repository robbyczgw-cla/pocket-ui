#!/bin/sh
# Rebuilds the zone data of the PaperPlaneOS package (app/zoneinfo): that system has none and is read-only.
# From the IANA database of the build machine (public domain), as slim TZif files; the same selection as the Brick card.
set -eu
src=${1:-/usr/share/zoneinfo}
out=$(dirname "$0")/../deploy/paperplane/frontend/overlay/frontend/pocket-ui/app/zoneinfo
zic=$(command -v zic || echo /usr/sbin/zic)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
"$zic" -b slim -d "$tmp" "$src/tzdata.zi"
version=$(sed -n 's/^# version //p' "$src/tzdata.zi")
rm -rf "$out"
mkdir -p "$out"
# Copies, not links: the image takes none.
for name in Africa America Antarctica Arctic Asia Atlantic Australia Europe Indian Pacific UTC; do
    cp -RL "$tmp/$name" "$out/$name"
done
cp -L "$src/zone.tab" "$src/iso3166.tab" "$out/"
printf 'IANA Time Zone Database %s, public domain. Rebuilt by scripts/paperplane-zoneinfo.sh.\n' "$version" >"$out/SOURCE.txt"
