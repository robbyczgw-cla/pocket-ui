#!/bin/sh
# Builds the ready-to-flash SD card image for the Retroid Pocket Mini V2 (docs/SD-IMAGE.md):
#   build/image/pocket-ui-<version>-rp-mini-v2.img.xz, its notes (.txt) and SHA256SUMS.
#
#   scripts/make-image.sh [--version V] [--bin-dir DIR] [--source TEXT] [--release-url URL] [--out DIR] [--keep-work] [--no-check]
#     --model        rp-mini-v2 (default), rp5, flip2 (original screen), rp5-visionox or flip2-visionox (the 12 GB units' Visionox screen)
#     --system-file  reuse a repacked SYSTEM only when it matches the pinned MD5
#     --version      pocket-ui version (default: Cargo.toml); the binaries are built with POCKETUI_VERSION=V
#     --bin-dir      take pocket-ui, pocket-core and pocket-splash from DIR instead of building them (must answer --version V)
#     --ds-core      portable ARM64 DSperate build, including notices and corresponding source
#     --gba-core     pinned ARM64 gpSP build folder, including licence and corresponding source
#     --armgba       pinned ARM64 armGBA build (scripts/build-armgba.sh), with licences and corresponding source; needed when pocket-ui offers it
#     --hakux        pinned hakuX Xbox core build folder (scripts/hakux-files.sh); required on SM8250 when pocket-ui supports Xbox
#     --source       where the notes say pocket-ui's source is (default: "the pocket-ui repository, commit <HEAD>");
#                    for a public image the public repository and its tag or commit
#     --release-url  the release page of the source tarball, for the notes and SOURCE-OFFER.txt
#                    (https://github.com/<owner>/pocket-ui/releases/tag/vV; its issues page is where the offer
#                    says to ask; without it the notes name both in words and check-image.sh fails the offer)
#     --out          output directory (default build/image, gitignored)
#     --keep-work    keep the unpacked image in OUT/work
#     --no-check     skip scripts/check-image.sh at the end
#
# Starts from the official ROCKNIX 20261001 SM8250 image (downloaded once into downloads/rocknix-20261001/ of the
# main checkout, or ROCKNIX_CACHE; sha256 pinned in scripts/image/pins.sh) and only adds files: GRUB, kernel and
# device tree on the FAT partition (scripts/make-sd-efi.sh), two initramfs hooks (deploy/image/), the notes, the
# source offer and the licence texts (pocket-ui-info/), pocket-ui on STORAGE. SYSTEM is repacked without the few files
# in scripts/image/pins.sh SYSTEM_REMOVE; partition table and KERNEL stay as ROCKNIX ships them.
#
# Only writes files below OUT and the download cache. Never touches a disk: no dd to /dev, no flashing.
# Needs Docker (mtools, debugfs, fdtput and GRUB run in containers), cargo zigbuild unless --bin-dir.
set -eu
# File modes on the card must not depend on the build machine (a build host with umask 002 gave 664 files the check refuses).
umask 022
ROOT=$(cd "$(dirname "$0")/.." && pwd)
. "$ROOT/scripts/image/pins.sh"
. "$ROOT/scripts/image/tools.sh"
. "$ROOT/scripts/image/card-texts.sh"
UA=pocket-ui-image-build/0.1
TARGET=aarch64-unknown-linux-gnu

MODEL=rp-mini-v2
SYSTEM_FILE=
VERSION=
BIN_DIR=
GBA_CORE_DIR=
ARMGBA_DIR=
DS_CORE_DIR=
HAKUX_DIR=
SOURCE=
RELEASE_URL=
OUT=$ROOT/build/image
KEEP=0
CHECK=1
while [ $# -gt 0 ]; do
  case $1 in
    --model) MODEL=$2; shift ;;
    --system-file) SYSTEM_FILE=$2; shift ;;
    --version) VERSION=$2; shift ;;
    --bin-dir) BIN_DIR=$2; shift ;;
    --gba-core) GBA_CORE_DIR=$2; shift ;;
    --armgba) ARMGBA_DIR=$2; shift ;;
    --ds-core) DS_CORE_DIR=$2; shift ;;
    --hakux) HAKUX_DIR=$2; shift ;;
    --source) SOURCE=$2; shift ;;
    --release-url) RELEASE_URL=$2; shift ;;
    --out) OUT=$2; shift ;;
    --keep-work) KEEP=1 ;;
    --no-check) CHECK=0 ;;
    -h | --help) sed -n '2,23p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done
sm8250_pins "$MODEL"
export MODEL
[ -n "$VERSION" ] || VERSION=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$ROOT/Cargo.toml" | head -1)
case $VERSION in '' | *[!A-Za-z0-9.+-]*) echo "bad version: '$VERSION'" >&2; exit 2 ;; esac
case $OUT in /dev/* | /dev) echo "refusing to write to $OUT" >&2; exit 2 ;; esac
mkdir -p "$OUT/work"
OUT=$(cd "$OUT" && pwd)
W=$OUT/work
NAME=pocket-ui-$VERSION-$MODEL
say() { printf '\n== %s\n' "$*"; }
die() { echo "make-image: $*" >&2; exit 1; }
sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
TOOLS=$(tools_image)
in_tools() { docker run --rm -e MODEL="$MODEL" -v "$W:/w" -v "$ROOT:/repo:ro" "$TOOLS" "$@"; }

# The repository's own commit, for the notes; "-dirty" when the files differ from it.
REPO_COMMIT=$(git -C "$ROOT" rev-parse HEAD 2>/dev/null || echo unknown)
[ -z "$(git -C "$ROOT" status --porcelain 2>/dev/null)" ] || REPO_COMMIT=$REPO_COMMIT-dirty
# Every added file gets the commit's time stamp, so a rebuild of the same commit adds the same files.
EPOCH=${SOURCE_DATE_EPOCH:-$(git -C "$ROOT" log -1 --format=%ct 2>/dev/null || echo 0)}
[ -n "$SOURCE" ] || SOURCE="the pocket-ui repository, commit $REPO_COMMIT"
# The public repository's address is not written into the tree (the export allows no owner name): it comes in here.
if [ -n "$RELEASE_URL" ]; then
  ISSUES="${RELEASE_URL%%/releases*}/issues"
else
  RELEASE_URL="the pocket-ui release page for version $VERSION"
  ISSUES="the pocket-ui repository's issues page"
fi
case $SOURCE$RELEASE_URL in *'|'*) die "--source and --release-url must not contain |" ;; esac

say "ROCKNIX $ROCKNIX_TAG ($ROCKNIX_IMG)"
if [ -z "${ROCKNIX_CACHE:-}" ]; then
  main=$(cd "$ROOT" && cd "$(git rev-parse --git-common-dir 2>/dev/null || echo .git)/.." && pwd)
  ROCKNIX_CACHE=$(cd "$main/.." && pwd)/downloads/rocknix-$ROCKNIX_TAG
  [ -d "$ROCKNIX_CACHE" ] || ROCKNIX_CACHE=$main/downloads/rocknix-$ROCKNIX_TAG
fi
mkdir -p "$ROCKNIX_CACHE"
GZ=$ROCKNIX_CACHE/$ROCKNIX_IMG.gz
if [ -f "$ROCKNIX_CACHE/$ROCKNIX_IMG" ] && [ "$(sha "$ROCKNIX_CACHE/$ROCKNIX_IMG")" = "$ROCKNIX_IMG_SHA256" ]; then
  echo "cached: $ROCKNIX_CACHE/$ROCKNIX_IMG (sha256 ok)"
  cp "$ROCKNIX_CACHE/$ROCKNIX_IMG" "$W/base.img"
else
  if [ ! -f "$GZ" ] || [ "$(sha "$GZ")" != "$ROCKNIX_GZ_SHA256" ]; then
    echo "downloading $ROCKNIX_URL"
    curl -fL --retry 3 -A "$UA" -o "$GZ.part" "$ROCKNIX_URL"
    mv "$GZ.part" "$GZ"
  fi
  [ "$(sha "$GZ")" = "$ROCKNIX_GZ_SHA256" ] || die "$GZ: sha256 $(sha "$GZ") is not the published $ROCKNIX_GZ_SHA256"
  echo "sha256 of the .img.gz ok, unpacking"
  gzip -dc "$GZ" >"$W/base.img"
fi
[ "$(sha "$W/base.img")" = "$ROCKNIX_IMG_SHA256" ] || die "unpacked image: sha256 mismatch"
in_tools sh /repo/scripts/image/build.sh extract

say "SYSTEM without $(echo $SYSTEM_REMOVE | wc -w) paths (pins.sh SYSTEM_REMOVE; takes a while: zstd level 19)"
if [ -n "$SYSTEM_FILE" ]; then
  [ "$(md5 -q "$SYSTEM_FILE" 2>/dev/null || md5sum "$SYSTEM_FILE" | cut -d' ' -f1)" = "$POCKET_SYSTEM_MD5" ] || die "--system-file is not the pinned repack"
  cp "$SYSTEM_FILE" "$W/SYSTEM"
else
  docker run --rm -e SQUASH_CPUS="${SQUASH_CPUS:-2}" -v "$W:/w" -v "$ROOT:/repo:ro" "$TOOLS" nice -n 19 sh /repo/scripts/image/build.sh strip-system
fi

say "boot files (scripts/make-sd-efi.sh)"
rm -rf "$W/sd-efi"
sh "$ROOT/scripts/make-sd-efi.sh" "$W/KERNEL" "$W/$SM8250_DTB_FILE" "$W/sd-efi" >/dev/null
[ "$MODEL" = rp-mini-v2 ] || mv "$W/sd-efi/boot/pocket/miniv2-noufs.dtb" "$W/sd-efi/boot/pocket/$SM8250_DTB_FILE"
# The templates are written for the Mini V2: this card's model, image and tree go in (scripts/image/card-texts.sh).
sm8250_card_text <"$ROOT/deploy/sd-efi/grub.cfg" >"$W/sd-efi/boot/grub/grub.cfg"
sm8250_card_text <"$ROOT/deploy/sd-efi/loader/entries/pocket-ui.conf" >"$W/sd-efi/loader/entries/pocket-ui.conf"
[ "$(md5 -q "$W/sd-efi/boot/pocket/Image" 2>/dev/null || md5sum "$W/sd-efi/boot/pocket/Image" | cut -d' ' -f1)" = "$IMAGE_MD5" ] ||
  die "boot/pocket/Image differs from the kernel that booted on the device"
GRUB_VERSION=$(cat "$W/sd-efi/boot/grub/grub-efi-arm64-bin.version")
echo "GRUB: $GRUB_VERSION"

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
# hakuX (Xbox, SM8250 is Xbox-capable): seed beside the release so fresh SM8250 cards have Xbox ready on first boot.
[ -z "$HAKUX_DIR" ] || sh "$ROOT/scripts/hakux-files.sh" "$HAKUX_DIR" "$W/bin/hakux"
if LC_ALL=C grep -a -q 'hakux_libretro.so' "$W/bin/pocket-ui"; then
  sh "$ROOT/scripts/hakux-files.sh" --check "$W/bin/hakux" || die "hakuX bundle required on SM8250 image: pass --hakux DIR"
fi

say "notes and licences"
rm -rf "$W/info"
mkdir -p "$W/info"
GRUB_SRC=$(sed -n 's/.*(source \([^ ]*\) \([^)]*\)).*/\1 \2/p' "$W/sd-efi/boot/grub/grub-efi-arm64-bin.version")
GRUB_SOURCE_URL="https://snapshot.debian.org/package/${GRUB_SRC% *}/${GRUB_SRC#* }/"
for f in README SOURCE-OFFER; do
  sed -e "s|@VERSION@|$VERSION|g" -e "s|@ROCKNIX_TAG@|$ROCKNIX_TAG|g" -e "s|@ROCKNIX_COMMIT@|$ROCKNIX_COMMIT|g" \
    -e "s|@POCKET_UI_SOURCE@|$SOURCE|g" -e "s|@RELEASE_URL@|$RELEASE_URL|g" -e "s|@ISSUES_URL@|$ISSUES|g" -e "s|@GRUB_VERSION@|$GRUB_VERSION|g" \
    -e "s|@GRUB_DEB_VERSION@|${GRUB_SRC#* }|g" -e "s|@GRUB_SOURCE_URL@|$GRUB_SOURCE_URL|g" -e "s|@OS_NAME@|$POCKET_OS_NAME|g" \
    "$ROOT/deploy/image/$f.txt.in" | sm8250_card_text >"$W/info/$f.txt"
  ! grep -n '@[A-Z_]*@' "$W/info/$f.txt" || die "placeholder left in $f.txt"
done
if [ "$MODEL" != rp-mini-v2 ]; then
  python3 - "$W/info/README.txt" "$SM8250_MODEL_NAME" "$SM8250_DTB_FILE" "$MODEL" <<'PYNOTES'
from pathlib import Path
import sys
p=Path(sys.argv[1]); s=p.read_text()
s=s.replace('Retroid Pocket Mini V2', sys.argv[2]).replace('the Mini V2', 'the device').replace('a Mini V2', 'a device')
s=s.replace('miniv2-noufs.dtb', sys.argv[3])
s=s.replace('FAT partition "ROCKNIX" (readable on any computer):', 'FAT partition "ROCKNIX" (an EFI system partition: Linux shows it, Windows and macOS hide it):').replace('-rp-mini-v2.img.xz', '-'+sys.argv[4]+'.img.xz')
a=s.index('These steps are for'); b=s.index('1. Write',a)
screen=('Visionox screen only (the 12 GB units): a unit with the original screen stays black with this card, don\'t\n'
'flash it there.' if sys.argv[4].endswith('-visionox') else 'Original screen only: 12 GB units with the Visionox screen stay black\n'
'with this card; they have a card of their own.')
s=s[:a]+('BETA: no boot on real hardware confirmed yet; testers wanted. '+screen+'\n'
'This image itself flashes no bootloader.\n'
'Power off, hold Volume Down + Power. Menu shows "Loader"? Pick Boot mode: Loader, Start. Nothing gets flashed.\n'
'Only Android and UEFI? Retroid\'s UEFI does not start this card; OpenABL is needed once. Risk: it overwrites abl_a and\n'
'abl_b. An interrupted or bad flash can stop the device from starting and may require EDL recovery.\n'
'This card has no flashing scripts: write ROCKNIX SM8250 (20261101 or newer) to a card, copy its openabl folder to\n'
'/sdcard/openabl, battery above 50%, run backup_abl.sh as root exactly once before flashing. Running it again after\n'
'flashing overwrites the original backup on the handheld. Check both abl_a.img and abl_b.img are non-empty and copy them\n'
'to your computer. Then run flash_abl.sh (don\'t switch off), check that ROCKNIX starts, and write this card. Choose\n'
'Boot mode: Linux, Boot source: SD card. Back to Android: Boot mode: Android (with OpenABL also Volume Up at power on).\n'
'Undo: restore_backup_abl.sh as\n'
'root, from the same folder, while the device still starts Android.\n'
'The bundled GRUB and OpenABL entries disable internal UFS. If OpenABL starts /KERNEL, Linux can see internal UFS and\n'
'ROCKNIX can mount a qualifying partition read-write.\n'
'Every step: https://pocketui.xyz/install#rp5-uefi and https://rocknix.org/devices/retroid/\n\n')+s[b:]
p.write_text(s)
PYNOTES
fi
# The system's name and version for Settings > About (src/update.rs os_brand_line).
printf 'NAME=%s\nVERSION=%s\n' "$POCKET_OS_NAME" "$VERSION" >"$W/info/pocket-ui-os.txt"
# ROCKNIX's LICENSE.md and licenses folder at the pinned tag (they are not inside SYSTEM), checked against the commit.
RL=$ROCKNIX_CACHE/licenses-$ROCKNIX_COMMIT
if [ ! -f "$RL/LICENSE.md" ]; then
  rm -rf "$RL.git"
  git clone -q --depth 1 --branch "$ROCKNIX_TAG" --filter=blob:none --sparse https://github.com/ROCKNIX/distribution.git "$RL.git"
  [ "$(git -C "$RL.git" rev-parse HEAD)" = "$ROCKNIX_COMMIT" ] || die "ROCKNIX tag $ROCKNIX_TAG is not commit $ROCKNIX_COMMIT"
  git -C "$RL.git" sparse-checkout set licenses
  mkdir -p "$RL.new"
  cp "$RL.git/LICENSE.md" "$RL.new/"
  cp -r "$RL.git/licenses" "$RL.new/licenses"
  rm -rf "$RL.git" "$RL"
  mv "$RL.new" "$RL"
fi
mkdir -p "$W/info/rocknix-licenses"
cp "$RL/LICENSE.md" "$W/info/rocknix-licenses/"
cp -r "$RL/licenses" "$W/info/rocknix-licenses/licenses"
# The firmware's terms (deploy/image/firmware-licences/README.txt says which file needs which).
cp -r "$ROOT/deploy/image/firmware-licences" "$W/info/firmware-licences"
# pocket-ui's licence (GPL-2.0-or-later) and its third-party credits go onto the card as they are in the repository.
for f in LICENSE NOTICE.md; do
  if [ -f "$ROOT/$f" ]; then
    cp "$ROOT/$f" "$W/info/$f"
  else
    echo "WARNING: $f is not in the repository yet: the card goes without it, and the image is not releasable" >&2
  fi
done
# The texts that have to travel with the programs: the crates' licences and the fonts' OFL (scripts/licence-files.sh).
sh "$ROOT/scripts/licence-files.sh" "$W/info/licences" || die "the licence texts could not be collected"
find "$W/info" -type f -exec chmod 644 {} + -o -type d -exec chmod 755 {} +

say "assembling"
cp "$W/base.img" "$W/image.img"
in_tools sh /repo/scripts/image/build.sh assemble "$VERSION" "$EPOCH"

say "compressing"
rm -f "$OUT/$NAME.img.xz"
in_tools nice -n 19 sh -c 'xz -T"$1" -1 -c /w/image.img >/w/out.img.xz' _ "${XZ_THREADS:-2}"
# Release raw working copies immediately, including with --keep-work.
in_tools rm -f /w/image.img /w/base.img
# What the containers wrote (KERNEL, the device tree, the image) back to the user running this: on Linux it is root's.
in_tools chown -R "$(id -u):$(id -g)" /w 2>/dev/null || true
mv "$W/out.img.xz" "$OUT/$NAME.img.xz"
cp "$W/info/README.txt" "$OUT/$NAME.txt"
(cd "$OUT" && shasum -a 256 "$NAME.img.xz" "$NAME.txt" >SHA256SUMS)
[ $KEEP = 1 ] || rm -rf "$W"
ls -l "$OUT/$NAME.img.xz" "$OUT/$NAME.txt" "$OUT/SHA256SUMS"
cat "$OUT/SHA256SUMS"
python3 -I "$ROOT/scripts/image/receipt.py" assemble "$OUT/$NAME.img.xz" --version "$VERSION"

if [ $CHECK = 1 ]; then
  say "checking (scripts/check-image.sh)"
  sh "$ROOT/scripts/check-image.sh" "$OUT/$NAME.img.xz"
fi
