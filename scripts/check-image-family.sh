#!/bin/sh
# Checks a pocket-ui SD card image of a family that boots ROCKNIX's own way (make-image-family.sh) offline, without
# writing anything to a disk (docs/SD-IMAGE.md, "H700", "SM8550", "RK3566", "RK3566A", "RK3326", "RK3576").
#   scripts/check-image-family.sh build/image-<family>/pocket-ui-<version>-<model>.img.xz [--version <version>]
# Partition table, what boots the card, the FAT files (nothing but ROCKNIX's, the hooks and the notes), KERNEL and SYSTEM
# against the family's ROCKNIX release, the initramfs hooks, every file on STORAGE with owner and mode, and that nothing from a
# developer device is on the card. Model and family are read from the file name (pins.sh <FAMILY>_MODELS). Work files go
# to build/image-<family>/check/ (CHECK_WORK). Docker is needed.
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
. "$ROOT/scripts/image/pins.sh"
. "$ROOT/scripts/image/tools.sh"

[ $# -ge 1 ] || { sed -n '2,4p' "$0" >&2; exit 2; }
IN=$1
shift
VERSION=
while [ $# -gt 0 ]; do
  case $1 in
    --version) VERSION=$2; shift ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done
[ -f "$IN" ] || { echo "FAIL no image at $IN"; exit 1; }
IN=$(cd "$(dirname "$IN")" && pwd)/$(basename "$IN")
# pocket-ui-<version>-<model>.img[.xz]
base=$(basename "$IN" | sed 's/\.xz$//; s/\.img$//')
MODEL=
FAMILY=
for fam in H700 SM8550 SM4450 RK3566 RK3566A RK3326 RK3576; do
  family_pins "$fam"
  for m in $(echo "$FAM_MODELS" | awk 'NF { print $1 }'); do
    case $base in pocket-ui-*-"$m") MODEL=$m FAMILY=$fam ;; esac
  done
done
[ -n "$MODEL" ] || { echo "FAIL cannot tell the model from the name $(basename "$IN")" >&2; exit 1; }
family_pins "$FAMILY"
[ -n "$VERSION" ] || VERSION=$(echo "$base" | sed "s/^pocket-ui-//; s/-$MODEL\$//")
case $IN in *.img.xz)
  if [ "${POCKET_IMAGE_RECEIPT_CHILD:-0}" != 1 ] && [ -f "${IN%.img.xz}.txt" ] && [ -f "$(dirname "$IN")/SHA256SUMS" ]; then
    exec python3 -I "$ROOT/scripts/image/receipt.py" run-check "$IN" --version "$VERSION" -- \
      sh "$ROOT/scripts/check-image-family.sh" "$IN" --version "$VERSION"
  fi ;;
esac
W=${CHECK_WORK:-$ROOT/build/image-$(echo "$FAMILY" | tr 'A-Z' 'a-z')/check}
mkdir -p "$W"
W=$(cd "$W" && pwd)
TOOLS=$(tools_image)
fails=0

echo "== $(basename "$IN") (version $VERSION, model $MODEL)"
SUMS=$(dirname "$IN")/SHA256SUMS
if [ -f "$SUMS" ] && grep -q " $(basename "$IN")\$" "$SUMS"; then
  if (cd "$(dirname "$IN")" && grep " $(basename "$IN")\$" SHA256SUMS | shasum -a 256 -c - >/dev/null); then
    echo "ok   SHA256SUMS matches"
  else
    echo "FAIL SHA256SUMS does not match"
    fails=$((fails + 1))
  fi
else
  echo "WARN no SHA256SUMS entry next to the image"
fi

case $IN in
  *.xz)
    echo "unpacking to $W/check.img"
    docker run --rm -v "$(dirname "$IN"):/in:ro" -v "$W:/w" "$TOOLS" \
      sh -c 'xz -dc -T0 "/in/$1" >/w/check.img' sh "$(basename "$IN")"
    RAW=/w/check.img
    MOUNT_IN=
    ;;
  *)
    RAW=/in/$(basename "$IN")
    MOUNT_IN="-v $(dirname "$IN"):/in:ro"
    ;;
esac

VERIFIED_REF_SHA=
VERIFIED_REF_MODEL=
if [ "${FORCE_PER_MODEL_GROW:-0}" != 1 ] && [ -n "${POCKET_GROW_CHECK_REF_SHA256:-}" ]; then
  REF_MODEL=${POCKET_GROW_CHECK_REF_MODEL:-}
  REF_RECEIPT=${POCKET_GROW_CHECK_REF_RECEIPT:-$(dirname "$IN")/pocket-ui-$VERSION-$REF_MODEL.img.xz.receipt.json}
  if [ -n "$REF_MODEL" ] && [ "$REF_MODEL" != "$MODEL" ] \
     && python3 -I "$ROOT/scripts/image/storage-fingerprint.py" verify-ref \
          --receipt "$REF_RECEIPT" --version "$VERSION" --model "$REF_MODEL" \
          --expected-sha256 "$POCKET_GROW_CHECK_REF_SHA256" >/dev/null 2>&1; then
    VERIFIED_REF_SHA=$POCKET_GROW_CHECK_REF_SHA256
    VERIFIED_REF_MODEL=$REF_MODEL
  else
    echo "note reference grow-check proof unavailable or invalid for ${REF_MODEL:-unknown} -> running full per-model grow-check"
  fi
fi

# shellcheck disable=SC2086
docker run --rm $MOUNT_IN -v "$W:/w" -v "$ROOT:/repo:ro" -e CHECK_OWNER="$(id -u):$(id -g)" -e FAMILY="$FAMILY" \
  -e FORCE_PER_MODEL_GROW="${FORCE_PER_MODEL_GROW:-0}" \
  -e POCKET_GROW_CHECK_REF_SHA256="$VERIFIED_REF_SHA" \
  -e POCKET_GROW_CHECK_REF_MODEL="$VERIFIED_REF_MODEL" \
  "$TOOLS" sh /repo/scripts/image/check-h700.sh "$RAW" "$VERSION" /w "$MODEL" ||
  fails=$((fails + 1))

echo "== the programs"
REL=$W/releases/$VERSION
BASE=${POCKETUI_TEST_IMAGE:-pocket-vdev-base:20261001}
if [ ! -d "$REL" ]; then
  echo "FAIL no releases/$VERSION on STORAGE"
  fails=$((fails + 1))
elif docker image inspect "$BASE" >/dev/null 2>&1; then
  for b in pocket-ui pocket-core pocket-splash; do
    got=$(docker run --rm -v "$REL:/b:ro" "$BASE" "/b/$b" --version 2>&1 || true)
    if [ "$got" = "$b $VERSION" ]; then
      echo "ok   $b --version: $got"
    else
      echo "FAIL $b --version: '$got', expected '$b $VERSION'"
      fails=$((fails + 1))
    fi
  done
else
  echo "WARN $BASE missing (scripts/vdev.sh image, needs an aarch64-capable Docker host): --version not checked"
fi

[ -z "$MOUNT_IN" ] && rm -f "$W/check.img"
echo
if [ $fails -eq 0 ]; then echo "IMAGE OK: $(basename "$IN")"; else echo "IMAGE NOT OK: $(basename "$IN")"; exit 1; fi
