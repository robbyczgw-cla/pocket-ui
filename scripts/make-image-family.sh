#!/bin/sh
# Builds the ready-to-flash SD card images of a family that boots ROCKNIX's own way (docs/SD-IMAGE.md, "H700" and
# "SM8550", "RK3566", "RK3566A", "RK3326", "RK3576"), one per model: build/image-<family>/pocket-ui-<version>-<model>.img.xz, the notes (.txt) and SHA256SUMS.
# A new family is a block of pins in scripts/image/pins.sh, its notes (deploy/image/README-<family>.txt.in,
# SOURCE-OFFER-<family>.txt.in, firmware-licences-<family>/) and its boot checks in scripts/image/check-h700.sh.
#
#   scripts/make-image-family.sh --family H700|SM8550|SM4450|RK3566|RK3566A|RK3326|RK3576 [--version V] [--bin-dir DIR] [--models "m1 m2"] [--source TEXT]
#                              [--release-url URL] [--out DIR] [--keep-work] [--no-check] [--storage-once] [--authorized-keys FILE]
#     --family       the block of pins (pins.sh <FAMILY>_*)
#     --version      pocket-ui version (default: Cargo.toml); the binaries are built with POCKETUI_VERSION=V
#     --bin-dir      take pocket-ui, pocket-core and pocket-splash from DIR instead of building them (must answer --version V)
#     --system-file  reuse a repacked SYSTEM only when it matches the family's pinned MD5
#     --ds-core      portable ARM64 DSperate build, including notices and corresponding source
#     --gba-core     pinned ARM64 gpSP build folder, including licence and corresponding source
#     --armgba       pinned ARM64 armGBA build (scripts/build-armgba.sh), with licences and corresponding source; needed when pocket-ui offers it
#     --hakux        pinned hakuX Xbox core build folder (scripts/hakux-files.sh); SM8550 only (refused on other families)
#     --models       image names from pins.sh <FAMILY>_MODELS (default: all of them)
#     --source, --release-url   as for scripts/make-image.sh
#     --out          output directory (default build/image-<family>, gitignored)
#     --keep-work    keep the unpacked images in OUT/work
#     --no-check     skip scripts/check-image-family.sh at the end
#     --storage-once run full grow-check on the first model and reuse it only for siblings with identical canonical STORAGE
#     --authorized-keys  public SSH keys (one per line) for the RK3326 device-test card (pins.sh is_devtest); needed for it, refused
#                    for any other card, never stored in the repository
#
# Starts from the family's official ROCKNIX image (20261001; the RK3566's and RK3576's 20261101), downloaded once into
# downloads/rocknix-<tag>-<family>/ of the main checkout, or ROCKNIX_CACHE; sha256 pinned in scripts/image/pins.sh. It only
# adds files: two initramfs hooks (deploy/image/), the notes, the source offer and the licence texts (pocket-ui-info/),
# pocket-ui on STORAGE, on the H700 dtb.img (the model's device tree); on the RK3566 extlinux.conf names the model's tree (a
# "generic" RK3566 card takes the Generic image's U-Boot and extlinux.conf instead, which pick the tree themselves; on the RK3326
# extlinux.conf names the model's tree, a "b" card takes image b's U-Boot and boot.scr, and the R36S cards' r36s-panels/ holds
# ROCKNIX's prebuilt screen overlays, pinned in pins-rk3326.sh); the
# SM8550 Retroids (pins.sh SM8550_EFI_MODELS) also get GRUB, the Image, their tree and a BLS entry (scripts/make-sd-efi.sh). SYSTEM is repacked without the few files in pins.sh <FAMILY>_SYSTEM_REMOVE; the
# partition table (but p1's type on the SM8550 Retroids: EFI system partition), KERNEL and what boots the card (the H700's
# U-Boot 8 KiB in) stay as shipped.
#
# Only writes files below OUT and the download cache. Never touches a disk: no dd to /dev, no flashing.
# Needs Docker (mtools, debugfs and squashfs-tools run in a container), cargo zigbuild unless --bin-dir.
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
. "$ROOT/scripts/image/pins.sh"
. "$ROOT/scripts/image/tools.sh"
. "$ROOT/scripts/image/card-texts.sh"
UA=pocket-ui-image-build/0.1
TARGET=aarch64-unknown-linux-gnu

FAMILY=
VERSION=
BIN_DIR=
SYSTEM_FILE=
GBA_CORE_DIR=
ARMGBA_DIR=
DS_CORE_DIR=
HAKUX_DIR=
SOURCE=
RELEASE_URL=
MODELS=
OUT=
KEEP=0
CHECK=1
STORAGE_ONCE=0
KEYS=
while [ $# -gt 0 ]; do
  case $1 in
    --family) FAMILY=$2; shift ;;
    --version) VERSION=$2; shift ;;
    --bin-dir) BIN_DIR=$2; shift ;;
    --system-file) SYSTEM_FILE=$2; shift ;;
    --gba-core) GBA_CORE_DIR=$2; shift ;;
    --armgba) ARMGBA_DIR=$2; shift ;;
    --ds-core) DS_CORE_DIR=$2; shift ;;
    --hakux) HAKUX_DIR=$2; shift ;;
    --models) MODELS=$2; shift ;;
    --source) SOURCE=$2; shift ;;
    --release-url) RELEASE_URL=$2; shift ;;
    --out) OUT=$2; shift ;;
    --keep-work) KEEP=1 ;;
    --no-check) CHECK=0 ;;
    --storage-once) STORAGE_ONCE=1 ;;
    --authorized-keys) KEYS=$2; shift ;;
    -h | --help) sed -n '2,27p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done
case $FAMILY in H700 | SM8550 | SM4450 | RK3566 | RK3566A | RK3326 | RK3576) ;; *) echo "--family must be H700, SM8550, SM4450, RK3566, RK3566A, RK3326 or RK3576, not '$FAMILY'" >&2; exit 2 ;; esac
if [ -n "$HAKUX_DIR" ] && [ "$FAMILY" != SM8550 ]; then
  echo "--hakux is only for Xbox-capable families (SM8550; not $FAMILY)" >&2; exit 2
fi
family_pins "$FAMILY"
[ -n "$FAM_IMG" ] || { echo "this tree has no pins for the $FAMILY family" >&2; exit 2; }
FAM=$(echo "$FAMILY" | tr 'A-Z' 'a-z')
[ -n "$OUT" ] || OUT=$ROOT/build/image-$FAM
[ -n "$VERSION" ] || VERSION=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$ROOT/Cargo.toml" | head -1)
case $VERSION in '' | *[!A-Za-z0-9.+-]*) echo "bad version: '$VERSION'" >&2; exit 2 ;; esac
case $OUT in /dev/* | /dev) echo "refusing to write to $OUT" >&2; exit 2 ;; esac
ALL_MODELS=$(echo "$FAM_MODELS" | awk 'NF { printf "%s ", $1 }')
[ -n "$MODELS" ] || MODELS=$ALL_MODELS
for m in $MODELS; do
  case " $ALL_MODELS" in *" $m "*) ;; *) echo "unknown model '$m' (${FAMILY}_MODELS: $ALL_MODELS)" >&2; exit 2 ;; esac
done
# The device-test card's keys: public keys only, and only for that card (pins.sh is_devtest).
DEVTEST_MODELS=
for m in $MODELS; do ! is_devtest "$FAMILY" "$m" || DEVTEST_MODELS="$DEVTEST_MODELS $m"; done
if [ -n "$DEVTEST_MODELS" ]; then
  [ -n "$KEYS" ] && [ -f "$KEYS" ] || { echo "the device-test card(s)$DEVTEST_MODELS need --authorized-keys FILE (public keys)" >&2; exit 2; }
  ! grep -q PRIVATE "$KEYS" && [ -z "$(grep -Ev '^(ssh-ed25519|ssh-rsa|ecdsa-sha2-nistp(256|384|521)) [A-Za-z0-9+/=]+( .*)?$' "$KEYS")" ] && [ -s "$KEYS" ] ||
    { echo "--authorized-keys: $KEYS must hold public keys only, one per line" >&2; exit 2; }
elif [ -n "$KEYS" ]; then
  echo "--authorized-keys is only for a device-test card (pins.sh is_devtest)" >&2; exit 2
fi
mkdir -p "$OUT/work"
OUT=$(cd "$OUT" && pwd)
W=$OUT/work
say() { printf '\n== %s\n' "$*"; }
die() { echo "make-image-family: $*" >&2; exit 1; }
sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
TOOLS=$(tools_image)
in_tools() { docker run --rm -e FAMILY="$FAMILY" -e MODEL="${MODEL:-}" -v "$W:/w" -v "$ROOT:/repo:ro" "$TOOLS" "$@"; }
# model name as ROCKNIX's tree calls it, for the notes ("Anbernic RG35XX Plus")
model_name() { echo "$FAM_MODELS" | awk -v m="$1" '$1 == m { print $4 }' | tr _ ' '; }
model_dtb() { echo "$FAM_MODELS" | awk -v m="$1" '$1 == m { print $2 }'; }

REPO_COMMIT=$(git -C "$ROOT" rev-parse HEAD 2>/dev/null || echo unknown)
[ -z "$(git -C "$ROOT" status --porcelain 2>/dev/null)" ] || REPO_COMMIT=$REPO_COMMIT-dirty
EPOCH=${SOURCE_DATE_EPOCH:-$(git -C "$ROOT" log -1 --format=%ct 2>/dev/null || echo 0)}
[ -n "$SOURCE" ] || SOURCE="the pocket-ui repository, commit $REPO_COMMIT"
if [ -n "$RELEASE_URL" ]; then
  ISSUES="${RELEASE_URL%%/releases*}/issues"
else
  # The notes then name no web address, and the check refuses that at the very end of the build: fine for a card only we test.
  echo "note: no --release-url: scripts/check-image-family.sh will fail SOURCE-OFFER.txt, which must name the issues page" >&2
  RELEASE_URL="the pocket-ui release page for version $VERSION"
  ISSUES="the pocket-ui repository's issues page"
fi
case $SOURCE$RELEASE_URL in *'|'*) die "--source and --release-url must not contain |" ;; esac

# fetch_base IMG URL GZ_SHA256 IMG_SHA256 DEST: ROCKNIX's official image from the cache (or downloaded into it), unpacked to DEST.
fetch_base() {
  gz=$ROCKNIX_CACHE/$1.gz
  if [ -f "$ROCKNIX_CACHE/$1" ] && [ "$(sha "$ROCKNIX_CACHE/$1")" = "$4" ]; then
    echo "cached: $ROCKNIX_CACHE/$1 (sha256 ok)"
    cp "$ROCKNIX_CACHE/$1" "$5"
  else
    if [ ! -f "$gz" ] || [ "$(sha "$gz")" != "$3" ]; then
      echo "downloading $2"
      curl -fL --retry 3 -A "$UA" -o "$gz.part" "$2"
      mv "$gz.part" "$gz"
    fi
    [ "$(sha "$gz")" = "$3" ] || die "$gz: sha256 $(sha "$gz") is not the published $3"
    echo "sha256 of the .img.gz ok, unpacking"
    gzip -dc "$gz" >"$5"
  fi
  [ "$(sha "$5")" = "$4" ] || die "unpacked image $1: sha256 mismatch"
}

say "ROCKNIX $ROCKNIX_TAG ($FAM_IMG)"
if [ -z "${ROCKNIX_CACHE:-}" ]; then
  main=$(cd "$ROOT" && cd "$(git rev-parse --git-common-dir 2>/dev/null || echo .git)/.." && pwd)
  ROCKNIX_CACHE=$(cd "$main/.." && pwd)/downloads/rocknix-$ROCKNIX_TAG-$FAM
  [ -d "$ROCKNIX_CACHE" ] || ROCKNIX_CACHE=$main/downloads/rocknix-$ROCKNIX_TAG-$FAM
fi
mkdir -p "$ROCKNIX_CACHE"
fetch_base "$FAM_IMG" "$FAM_URL" "$FAM_GZ_SHA256" "$FAM_IMG_SHA256" "$W/base.img"
# Models on the DDR3 image (pins.sh, "ddr3" as the fifth field): the card is the DDR4 one with the DDR3 image's first 16 MiB
# and extlinux.conf (scripts/image/build.sh), so that image is only read.
for m in $MODELS; do
  if is_ddr3 "$FAMILY" "$m"; then
    say "ROCKNIX $ROCKNIX_TAG ($H700_DDR3_IMG), for $m"
    fetch_base "$H700_DDR3_IMG" "$H700_DDR3_URL" "$H700_DDR3_GZ_SHA256" "$H700_DDR3_IMG_SHA256" "$W/base-ddr3.img"
    break
  fi
done
# Generic RK3566 models (pins.sh, "generic" as the fifth field): the Specific card with the Generic image's first 16 MiB and
# extlinux.conf (scripts/image/build.sh), so that image too is only read.
for m in $MODELS; do
  if is_generic "$FAMILY" "$m"; then
    say "ROCKNIX $ROCKNIX_TAG ($RK3566_GENERIC_IMG), for $m"
    fetch_base "$RK3566_GENERIC_IMG" "$RK3566_GENERIC_URL" "$RK3566_GENERIC_GZ_SHA256" "$RK3566_GENERIC_IMG_SHA256" "$W/base-generic.img"
    break
  fi
done

# RK3326 "b" models (pins.sh, "b" as the fifth field): the image "a" card with image b's first 16 MiB and boot.scr
# (scripts/image/build.sh), so image b too is only read.
for m in $MODELS; do
  if is_image_b "$FAMILY" "$m"; then
    say "ROCKNIX $ROCKNIX_TAG ($RK3326_B_IMG), for $m"
    fetch_base "$RK3326_B_IMG" "$RK3326_B_URL" "$RK3326_B_GZ_SHA256" "$RK3326_B_IMG_SHA256" "$W/base-b.img"
    break
  fi
done

# RK3326: ROCKNIX's prebuilt R36S screen overlays (pins-rk3326.sh RK3326_PANELS), downloaded once into the cache, checked by sha256;
# only for the R36S cards (rk3326_r36s_card).
rm -rf "$W/panels" "$W/devtest"
PANEL_MODELS=
if [ "$FAMILY" = RK3326 ]; then
  for m in $MODELS; do ! rk3326_r36s_card "$m" || PANEL_MODELS="$PANEL_MODELS $m"; done
fi
if [ -n "$PANEL_MODELS" ]; then
  say "R36S screen overlays ($(echo "$RK3326_PANELS" | grep -c .) files, $RK3326_PANELS_URL)"
  mkdir -p "$ROCKNIX_CACHE/panels" "$W/panels"
  echo "$RK3326_PANELS" | while read -r p want; do
    [ -n "$p" ] || continue
    c=$ROCKNIX_CACHE/panels/mipi-panel.dtbo.$p
    if [ ! -f "$c" ] || [ "$(sha "$c")" != "$want" ]; then
      curl -fsSL --retry 3 -A "$UA" -o "$c.part" "$RK3326_PANELS_URL/mipi-panel.dtbo.$p"
      mv "$c.part" "$c"
    fi
    [ "$(sha "$c")" = "$want" ] || die "$c: sha256 $(sha "$c") is not the pinned $want"
    cp "$c" "$W/panels/$p.dtbo"
  done
  [ "$(ls "$W/panels" | wc -l)" = "$(echo "$RK3326_PANELS" | grep -c .)" ] || die "not every screen overlay is there"
  cp "$ROOT/deploy/image/r36s-panels-README.txt" "$W/panels/README.txt"
fi
if [ -n "$DEVTEST_MODELS" ]; then
  mkdir -p "$W/devtest"
  cp "$KEYS" "$W/devtest/authorized_keys"
fi

if [ -n "$SYSTEM_FILE" ]; then
  [ -f "$SYSTEM_FILE" ] || die "--system-file is not a file"
  SYSTEM_FILE=$(cd "$(dirname "$SYSTEM_FILE")" && pwd)/$(basename "$SYSTEM_FILE")
  [ "$SYSTEM_FILE" = "$W/SYSTEM" ] || cp "$SYSTEM_FILE" "$W/SYSTEM"
  [ "$(in_tools md5sum /w/SYSTEM | cut -d' ' -f1)" = "$FAM_POCKET_SYSTEM_MD5" ] || die "--system-file does not match the pinned SYSTEM"
  say "reusing pinned SYSTEM from $SYSTEM_FILE"
else
  say "SYSTEM without $(echo $FAM_SYSTEM_REMOVE | wc -w) paths (pins.sh ${FAMILY}_SYSTEM_REMOVE; zstd level 19)"
  docker run --rm -e FAMILY="$FAMILY" -e SQUASH_CPUS="${SQUASH_CPUS:-4}" -v "$W:/w" -v "$ROOT:/repo:ro" "$TOOLS" nice -n 19 sh /repo/scripts/image/build.sh strip-system
fi

say "pocket-ui $VERSION"
rm -rf "$W/bin"
mkdir -p "$W/bin"
if [ -n "$BIN_DIR" ]; then
  cp "$BIN_DIR/pocket-ui" "$BIN_DIR/pocket-core" "$BIN_DIR/pocket-splash" "$W/bin/" || die "$BIN_DIR needs pocket-ui, pocket-core and pocket-splash"
  echo "taken from $BIN_DIR"
else
  (cd "$ROOT" && . "$ROOT/scripts/release-rustflags.sh" && POCKETUI_VERSION=$VERSION POCKETUI_COMMIT=$REPO_COMMIT cargo zigbuild --release --target "$TARGET.2.38" --bin pocket-ui --bin pocket-core --bin pocket-splash)
  cp "$ROOT/target/$TARGET/release/pocket-ui" "$ROOT/target/$TARGET/release/pocket-core" "$ROOT/target/$TARGET/release/pocket-splash" "$W/bin/"
fi
sh "$ROOT/scripts/check-binary-paths.sh" "$W/bin/pocket-ui" "$W/bin/pocket-core" "$W/bin/pocket-splash" || die "the binaries carry build paths (scripts/release-rustflags.sh)"
[ -z "$GBA_CORE_DIR" ] || sh "$ROOT/scripts/gba-core-files.sh" "$GBA_CORE_DIR" "$W/bin/cores"
[ -z "$DS_CORE_DIR" ] || python3 -I "$ROOT/scripts/dsperate-files.py" "$DS_CORE_DIR" "$W/bin/cores"
if LC_ALL=C grep -a -q dsperate "$W/bin/pocket-ui"; then
  python3 -I "$ROOT/scripts/dsperate-files.py" --check "$W/bin/cores" || die "DSperate core, source and notices required: pass --ds-core BUILD_DIR"
fi
# armGBA (src/armgba.rs BUNDLED) beside the programs, as in the packages and the app update.
[ -z "$ARMGBA_DIR" ] || sh "$ROOT/scripts/armgba-files.sh" "$ARMGBA_DIR" "$W/bin/cores"
if LC_ALL=C grep -a -q 'cores/armgba_libretro.so' "$W/bin/pocket-ui"; then
  sh "$ROOT/scripts/armgba-files.sh" --check "$W/bin/cores" || die "armGBA core, source and licences required: pass --armgba BUILD_DIR (scripts/build-armgba.sh)"
fi
# hakuX (Xbox): SM8550 only; refused on weaker families above.
if [ "$FAMILY" = SM8550 ]; then
  [ -z "$HAKUX_DIR" ] || sh "$ROOT/scripts/hakux-files.sh" "$HAKUX_DIR" "$W/bin/hakux"
  if LC_ALL=C grep -a -q 'hakux_libretro.so' "$W/bin/pocket-ui"; then
    sh "$ROOT/scripts/hakux-files.sh" --check "$W/bin/hakux" || die "hakuX bundle required on SM8550 image: pass --hakux DIR"
  fi
fi

# ROCKNIX's LICENSE.md and licenses folder at the pinned tag (not inside SYSTEM), checked against the commit.
RL=$ROCKNIX_CACHE/licenses-$ROCKNIX_COMMIT
[ -f "$RL/LICENSE.md" ] || RL=$(dirname "$ROCKNIX_CACHE")/rocknix-$ROCKNIX_TAG/licenses-$ROCKNIX_COMMIT
if [ ! -f "$RL/LICENSE.md" ]; then
  RL=$ROCKNIX_CACHE/licenses-$ROCKNIX_COMMIT
  rm -rf "$RL.git"
  git clone -q --depth 1 --branch "$ROCKNIX_TAG" --filter=blob:none --sparse "https://github.com/$ROCKNIX_REPO.git" "$RL.git"
  [ "$(git -C "$RL.git" rev-parse HEAD)" = "$ROCKNIX_COMMIT" ] || die "ROCKNIX tag $ROCKNIX_TAG is not commit $ROCKNIX_COMMIT"
  git -C "$RL.git" sparse-checkout set licenses
  mkdir -p "$RL.new"
  cp "$RL.git/LICENSE.md" "$RL.new/"
  cp -r "$RL.git/licenses" "$RL.new/licenses"
  rm -rf "$RL.git" "$RL"
  mv "$RL.new" "$RL"
fi

# GRUB for the SM8550 Retroids, built once (scripts/make-sd-efi.sh: Debian's grub-efi-arm64-bin in Docker); each model's
# tree and its two boot entries are put in per model below.
GRUB_VERSION= GRUB_SRC= GRUB_SOURCE_URL=
for m in $MODELS; do
  is_efi_card "$FAMILY" "$m" || continue
  say "GRUB (scripts/make-sd-efi.sh)"
  MODEL=$m in_tools sh /repo/scripts/image/build.sh extract-efi
  sm8550_efi_pins "$m"
  rm -rf "$W/grub"
  sh "$ROOT/scripts/make-sd-efi.sh" "$W/KERNEL" "$W/$EFI_DTB_FILE" "$W/grub" >/dev/null
  [ "$(md5sum "$W/grub/boot/pocket/Image" | cut -d' ' -f1)" = "$SM8550_IMAGE_MD5" ] || die "the Image unpacked from KERNEL is not the pinned one"
  GRUB_VERSION=$(cat "$W/grub/boot/grub/grub-efi-arm64-bin.version")
  GRUB_SRC=$(sed -n 's/.*(source \([^ ]*\) \([^)]*\)).*/\1 \2/p' "$W/grub/boot/grub/grub-efi-arm64-bin.version")
  GRUB_SOURCE_URL="https://snapshot.debian.org/package/${GRUB_SRC% *}/${GRUB_SRC#* }/"
  echo "GRUB: $GRUB_VERSION"
  break
done

FP_DIR=
if [ "$STORAGE_ONCE" = 1 ] && [ "$CHECK" = 1 ] && [ "${FORCE_PER_MODEL_GROW:-0}" != 1 ]; then
  FP_DIR=$OUT/.storage-once-fp
  rm -rf "$FP_DIR"
  mkdir -p "$FP_DIR"
  trap 'rm -rf "$FP_DIR"' EXIT
fi

NAMES=
for MODEL in $MODELS; do
  NAME=pocket-ui-$VERSION-$MODEL
  MODEL_NAME=$(model_name "$MODEL")
  DTB_NAME=$(model_dtb "$MODEL")
  RAM=DDR4
  ! is_ddr3 "$FAMILY" "$MODEL" || RAM=DDR3
  say "$NAME ($MODEL_NAME)"
  EFI=0 EFI_DTB_FILE=
  rm -rf "$W/sd-efi"
  if is_efi_card "$FAMILY" "$MODEL"; then
    EFI=1
    in_tools sh /repo/scripts/image/build.sh extract-efi
    sm8550_efi_pins "$MODEL"
    cp -r "$W/grub" "$W/sd-efi"
    rm -f "$W/sd-efi/boot/pocket/"*.dtb "$W/sd-efi/SHA256SUMS"
    cp "$W/$EFI_DTB_FILE" "$W/sd-efi/boot/pocket/$EFI_DTB_FILE"
    # Written for the Pocket 6: this card's model and tree go in (scripts/image/card-texts.sh).
    sm8550_efi_card_text <"$ROOT/deploy/sd-efi-sm8550/grub.cfg" >"$W/sd-efi/boot/grub/grub.cfg"
    sm8550_efi_card_text <"$ROOT/deploy/sd-efi-sm8550/loader/entries/pocket-ui.conf" >"$W/sd-efi/loader/entries/pocket-ui.conf"
  fi
  rm -rf "$W/info"
  mkdir -p "$W/info"
  for f in README SOURCE-OFFER; do
    sed -e "s|@VERSION@|$VERSION|g" -e "s|@ROCKNIX_TAG@|$ROCKNIX_TAG|g" -e "s|@ROCKNIX_COMMIT@|$ROCKNIX_COMMIT|g" \
      -e "s|@POCKET_UI_SOURCE@|$SOURCE|g" -e "s|@RELEASE_URL@|$RELEASE_URL|g" -e "s|@ISSUES_URL@|$ISSUES|g" \
      -e "s|@OS_NAME@|$POCKET_OS_NAME|g" -e "s|@MODEL_NAME@|$MODEL_NAME|g" -e "s|@IMAGE_NAME@|$NAME|g" -e "s|@DTB_NAME@|$DTB_NAME|g" \
      -e "s|@RAM@|$RAM|g" -e "s|@GRUB_VERSION@|$GRUB_VERSION|g" -e "s|@GRUB_SOURCE_URL@|$GRUB_SOURCE_URL|g" \
      -e "s|@EFI_DTB_FILE@|${EFI_DTB_FILE:-}|g" -e "s|@HOSTNAME@|$(image_hostname "$MODEL")|g" \
      "$ROOT/deploy/image/$f-$FAM.txt.in" | notes_blocks "$(has_games_drive "$FAMILY" "$MODEL" && echo 1 || echo 0)" "$EFI" \
      "$(is_generic "$FAMILY" "$MODEL" && echo 1 || echo 0)" "$(is_devtest "$FAMILY" "$MODEL" && echo 1 || echo 0)" \
      "$(is_image_b "$FAMILY" "$MODEL" && echo 1 || echo 0)" "$([ "$DTB_NAME" = rk3326-gameconsole-eeclone ] && echo 1 || echo 0)" \
      "$(is_default_fdt "$FAMILY" "$MODEL" && echo 1 || echo 0)" >"$W/info/$f.txt"
    if [ "$RAM" = DDR3 ] && [ "$f" = README ]; then
      { printf '%s\n\n' "Test build for $MODEL_NAME units with DDR3 memory (if the normal image stays black). Not tested on hardware yet."; cat "$W/info/$f.txt"; } >"$W/info/$f.new"
      mv "$W/info/$f.new" "$W/info/$f.txt"
    fi
    ! grep -n '@[A-Z_]*@' "$W/info/$f.txt" || die "placeholder left in $f.txt"
  done
  printf 'NAME=%s\nVERSION=%s\n' "$POCKET_OS_NAME" "$VERSION" >"$W/info/pocket-ui-os.txt"
  mkdir -p "$W/info/rocknix-licenses"
  cp "$RL/LICENSE.md" "$W/info/rocknix-licenses/"
  cp -r "$RL/licenses" "$W/info/rocknix-licenses/licenses"
  # The firmware's terms: the family's folder, plus the licence texts it shares with the SM8250 list.
  mkdir -p "$W/info/firmware-licences"
  cp "$ROOT/deploy/image/firmware-licences-$FAM/"* "$W/info/firmware-licences/"
  for f in $FAM_FW_SHARED; do cp "$ROOT/deploy/image/firmware-licences/$f" "$W/info/firmware-licences/"; done
  for f in LICENSE NOTICE.md; do
    if [ -f "$ROOT/$f" ]; then
      cp "$ROOT/$f" "$W/info/$f"
    else
      echo "WARNING: $f is not in the repository yet: the card goes without it, and the image is not releasable" >&2
    fi
  done
  sh "$ROOT/scripts/licence-files.sh" "$W/info/licences" || die "the licence texts could not be collected"
  find "$W/info" -type f -exec chmod 644 {} + -o -type d -exec chmod 755 {} +

  cp "$W/base.img" "$W/image.img"
  in_tools sh /repo/scripts/image/build.sh assemble "$VERSION" "$EPOCH"
  if [ -n "$FP_DIR" ]; then
    rm -f "$W/storage-fp-$MODEL.json" "$W/storage-fp-$MODEL.err"
    if in_tools python3 -I /repo/scripts/image/storage-fingerprint.py fingerprint \
         --img /w/image.img --family "$FAMILY" --version "$VERSION" --model "$MODEL" \
         --out "/w/storage-fp-$MODEL.json" >/dev/null 2>"$W/storage-fp-$MODEL.err"; then
      in_tools chown "$(id -u):$(id -g)" "/w/storage-fp-$MODEL.json" 2>/dev/null || true
      mv "$W/storage-fp-$MODEL.json" "$FP_DIR/$MODEL.json"
    else
      fp_why=$(head -n 1 "$W/storage-fp-$MODEL.err" 2>/dev/null || true)
      [ -n "$fp_why" ] || fp_why="fingerprint failed"
      echo "storage-once: canonical fingerprint unavailable for $MODEL ($fp_why) -> will run full grow-check"
      rm -f "$W/storage-fp-$MODEL.json"
    fi
    rm -f "$W/storage-fp-$MODEL.err"
  fi
  say "compressing $NAME"
  rm -f "$OUT/$NAME.img.xz"
  in_tools sh -c 'nice -n 19 xz -T"$1" -1 -c /w/image.img >/w/out.img.xz' _ "${XZ_THREADS:-4}"
  in_tools chown -R "$(id -u):$(id -g)" /w 2>/dev/null || true
  mv "$W/out.img.xz" "$OUT/$NAME.img.xz"
  cp "$W/info/README.txt" "$OUT/$NAME.txt"
  NAMES="$NAMES $NAME"
done
rm -rf "$W/image.img" "$W/base-ddr3.img" "$W/base-generic.img" "$W/base-b.img" "$W/grub" "$W/sd-efi" "$W/devtest"
(cd "$OUT" && for n in $NAMES; do shasum -a 256 "$n.img.xz" "$n.txt"; done >SHA256SUMS)
[ $KEEP = 1 ] || rm -rf "$W"
for n in $NAMES; do ls -l "$OUT/$n.img.xz" "$OUT/$n.txt"; done
cat "$OUT/SHA256SUMS"
for n in $NAMES; do
  python3 -I "$ROOT/scripts/image/receipt.py" assemble "$OUT/$n.img.xz" --version "$VERSION"
done

if [ $CHECK = 1 ]; then
  bad=0
  REF_MODEL=
  REF_SHA256=
  REF_RECEIPT=
  FIRST=1
  for MODEL in $MODELS; do
    n=pocket-ui-$VERSION-$MODEL
    say "checking $n (scripts/check-image-family.sh)"
    if [ "$FIRST" = 1 ]; then
      FIRST=0
      if CHECK_WORK=$OUT/check POCKET_GROW_CHECK_REF_SHA256= POCKET_GROW_CHECK_REF_MODEL= POCKET_GROW_CHECK_REF_RECEIPT= \
           sh "$ROOT/scripts/check-image-family.sh" "$OUT/$n.img.xz"; then
        if [ "$STORAGE_ONCE" = 1 ] && [ "${FORCE_PER_MODEL_GROW:-0}" != 1 ]; then
          if [ -n "$FP_DIR" ] && [ -f "$FP_DIR/$MODEL.json" ] \
             && got_sha=$(python3 -I "$ROOT/scripts/image/storage-fingerprint.py" verify-ref \
                  --receipt "$OUT/$n.img.xz.receipt.json" --version "$VERSION" --model "$MODEL" \
                  --expected-json "$FP_DIR/$MODEL.json" --print-sha256 2>"$FP_DIR/verify-ref.err"); then
            REF_MODEL=$MODEL
            REF_SHA256=$got_sha
            REF_RECEIPT=$OUT/$n.img.xz.receipt.json
            echo "storage-once: reference $REF_MODEL verified (canonical STORAGE sha256 $REF_SHA256)"
          else
            why=
            [ -z "$FP_DIR" ] || why=$(head -n 1 "$FP_DIR/verify-ref.err" 2>/dev/null || true)
            [ -n "$why" ] || why="missing canonical STORAGE fingerprint"
            echo "storage-once: reference $MODEL not eligible for reuse ($why) -> siblings will run full grow-check"
          fi
        fi
      else
        bad=1
      fi
      continue
    fi
    if [ "$STORAGE_ONCE" = 1 ] && [ "${FORCE_PER_MODEL_GROW:-0}" != 1 ] \
       && [ -n "$REF_SHA256" ] && [ -n "$REF_MODEL" ] && [ -n "$REF_RECEIPT" ] \
       && [ -n "$FP_DIR" ] && [ -f "$FP_DIR/$REF_MODEL.json" ] && [ -f "$FP_DIR/$MODEL.json" ]; then
      if python3 -I "$ROOT/scripts/image/storage-fingerprint.py" compare-json \
           "$FP_DIR/$REF_MODEL.json" "$FP_DIR/$MODEL.json" >/dev/null 2>"$FP_DIR/compare-$MODEL.err"; then
        echo "storage-once: $MODEL STORAGE matches $REF_MODEL (canonical sha256 $REF_SHA256) -> reusing verified grow-check"
        CHECK_WORK=$OUT/check \
          POCKET_GROW_CHECK_REF_SHA256=$REF_SHA256 \
          POCKET_GROW_CHECK_REF_MODEL=$REF_MODEL \
          POCKET_GROW_CHECK_REF_RECEIPT=$REF_RECEIPT \
          sh "$ROOT/scripts/check-image-family.sh" "$OUT/$n.img.xz" || bad=1
      else
        diff_msg=$(head -n 1 "$FP_DIR/compare-$MODEL.err" 2>/dev/null || true)
        [ -n "$diff_msg" ] || diff_msg="canonical STORAGE differs"
        echo "storage-once: $MODEL STORAGE differs from $REF_MODEL ($diff_msg) -> falling back to full per-model grow-check"
        CHECK_WORK=$OUT/check POCKET_GROW_CHECK_REF_SHA256= POCKET_GROW_CHECK_REF_MODEL= POCKET_GROW_CHECK_REF_RECEIPT= \
          sh "$ROOT/scripts/check-image-family.sh" "$OUT/$n.img.xz" || bad=1
      fi
    else
      if [ "$STORAGE_ONCE" = 1 ] && [ "${FORCE_PER_MODEL_GROW:-0}" != 1 ]; then
        echo "storage-once: $MODEL falling back to full per-model grow-check (no verified reference proof)"
      fi
      CHECK_WORK=$OUT/check POCKET_GROW_CHECK_REF_SHA256= POCKET_GROW_CHECK_REF_MODEL= POCKET_GROW_CHECK_REF_RECEIPT= \
        sh "$ROOT/scripts/check-image-family.sh" "$OUT/$n.img.xz" || bad=1
    fi
  done
  [ -z "$FP_DIR" ] || rm -rf "$FP_DIR"
  [ $bad = 0 ] || exit 1
fi
