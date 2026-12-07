#!/bin/sh
# Offline checks of a pocket-ui SD image. Runs in the pocket-image-tools container (scripts/check-image.sh starts
# it), with the repository at /repo. Only reads the image: the FAT partition through mtools, STORAGE as a copy.
#   check.sh IMG VERSION WORKDIR
set -u
. /repo/scripts/image/pins.sh
. /repo/scripts/image/grub-checks.sh
. /repo/scripts/image/card-texts.sh
. /repo/scripts/image/bios-checks.sh
sm8250_pins "${MODEL:-rp-mini-v2}"
IMG=$1
VERSION=$2
W=$3
FAT="$IMG@@$((P1_START * 512))"
fails=0
warns=0

check() {
  if eval "$2"; then
    echo "ok   $1"
  else
    echo "FAIL $1"
    fails=$((fails + 1))
    return 1
  fi
}
warn() {
  if eval "$2"; then
    echo "ok   $1"
  else
    echo "WARN $1"
    warns=$((warns + 1))
  fi
}
md5() { md5sum "$1" 2>/dev/null | cut -d' ' -f1; }
same() { cmp -s "$1" "$2"; }
# Every file of the early picture on the card is the repository's.
early_same() {
  [ -s "$W/lists/early" ] || return 1
  while read -r n src; do
    mcopy -n -i "$FAT" "::/pocket-ui-splash/$n" "$W/early-file" 2>/dev/null && same "$W/early-file" "$src" || { echo "     pocket-ui-splash/$n differs"; return 1; }
  done <"$W/lists/early"
  [ "$(sha256sum /repo/deploy/image/early-splash/pocket-splash-early | cut -d' ' -f1)" = "$(early_splash_pin)" ]
}

rm -rf "$W/fat" "$W/releases" "$W/p2.ext4" "$W/lists"
mkdir -p "$W/fat" "$W/lists"

echo "== partition table"
sfdisk -d "$IMG" >"$W/lists/sfdisk" 2>/dev/null
part() { grep "^$IMG$1 " "$W/lists/sfdisk" | sed 's/^[^:]*: *//; s/, uuid=[^,]*//; s/, attrs="[^"]*"//' | tr -s ' '; }
check "GPT" 'grep -qx "label: gpt" "$W/lists/sfdisk"'
check "exactly two partitions" '[ "$(grep -c "^$IMG[0-9]" "$W/lists/sfdisk")" = 2 ]'
P1_TYPE=$(sm8250_p1_type "${MODEL:-}")
check "p1 system, FAT, ROCKNIX $ROCKNIX_TAG's offsets, type $P1_TYPE" \
  '[ "$(part 1)" = "start= $P1_START, size= $P1_SIZE, type=$P1_TYPE, name=\"system\"" ]'
# Retroid's u-boot lists only bootable partitions (ESP type or this attribute) for its EFI boot.
check "p1 keeps ROCKNIX's LegacyBIOSBootable attribute" 'grep "^${IMG}1 " "$W/lists/sfdisk" | grep -q "attrs=\"LegacyBIOSBootable\""'
check "p2 storage, Linux, start as in ROCKNIX $ROCKNIX_TAG, size $P2_SIZE sectors (pins.sh: 128 MiB)" \
  '[ "$(part 2)" = "start= $P2_START, size= $P2_SIZE, type=0FC63DAF-8483-4772-8E79-3D69D8477DE4, name=\"storage\"" ]'
check "image size: ROCKNIX's, plus the 96 MiB STORAGE grew by ($IMG_BYTES bytes, pins.sh)" '[ "$(stat -c %s "$IMG")" = "$IMG_BYTES" ]'
check "partition table verifies, second GPT/last partition end inside the image (sfdisk -V)" 'sfdisk -V "$IMG" >/dev/null 2>&1'

echo "== FAT partition (/flash)"
check "label ROCKNIX (boot=LABEL=ROCKNIX, GRUB search --label)" 'mlabel -i "$FAT" -s :: 2>/dev/null | grep -q "Volume label is ROCKNIX"'
# Bare recursive listing: one path per line, directories with a trailing slash.
mdir -/ -b -i "$FAT" ::/ 2>/dev/null | sed 's#^::/##' | sort >"$W/lists/fat"
# The early picture's files (scripts/image/early-splash.sh): exactly the card's, byte for byte as in the repository.
REPO=/repo
. /repo/scripts/image/early-splash.sh
ES_MODEL=${MODEL:-rp-mini-v2}
early_splash_files SM8250 "$ES_MODEL" >"$W/lists/early" 2>/dev/null || : >"$W/lists/early"
cat >"$W/lists/fat.expected" <<EOF
EFI/
EFI/BOOT/
EFI/BOOT/BOOTAA64.EFI
KERNEL
KERNEL.md5
SYSTEM
SYSTEM.md5
boot/
boot/grub/
boot/grub/grub-efi-arm64-bin.version
boot/grub/grub.cfg
boot/pocket/
boot/pocket/Image
boot/pocket/KERNEL.source.md5
boot/pocket/$SM8250_DTB_FILE
loader/
loader/entries/
loader/entries/pocket-ui.conf
mount-storage.sh
pocket-ui-info/
pocket-ui-info/README.txt
pocket-ui-info/SOURCE-OFFER.txt
pocket-ui-info/pocket-ui-os.txt
post-flash.sh
EOF
# The firmware's terms, as in the repository.
echo "pocket-ui-info/firmware-licences/" >>"$W/lists/fat.expected"
for f in /repo/deploy/image/firmware-licences/*; do echo "pocket-ui-info/firmware-licences/${f##*/}" >>"$W/lists/fat.expected"; done
# pocket-ui's LICENSE and NOTICE.md belong on the card as soon as the repository has them.
for f in LICENSE NOTICE.md; do [ ! -f "/repo/$f" ] || echo "pocket-ui-info/$f" >>"$W/lists/fat.expected"; done
# The crates' licence texts and the fonts' OFL (scripts/licence-files.sh); mdir lists the directory too.
echo "pocket-ui-info/licences/" >>"$W/lists/fat.expected"
for f in LICENSE NOTICE.md FONTS-OFL.txt THIRD-PARTY-CRATES.md THIRD-PARTY-LICENSES.txt; do echo "pocket-ui-info/licences/$f" >>"$W/lists/fat.expected"; done
echo "pocket-ui-splash/" >>"$W/lists/fat.expected"
while read -r n _; do echo "pocket-ui-splash/$n" >>"$W/lists/fat.expected"; done <"$W/lists/early"
sort -o "$W/lists/fat.expected" "$W/lists/fat.expected"
# ROCKNIX's LICENSE.md and licenses folder come from the tag at build time; counted and spot-checked below.
grep -v '^pocket-ui-info/rocknix-licenses/' "$W/lists/fat" >"$W/lists/fat.own"
check "exactly the expected files (no rocknix_abl, nothing else)" 'same "$W/lists/fat.own" "$W/lists/fat.expected"' || diff "$W/lists/fat.expected" "$W/lists/fat.own" | sed 's/^/     /'
check "rocknix-licenses/: ROCKNIX's LICENSE.md and its licenses folder ($ROCKNIX_LICENSE_FILES files)" \
  '[ "$(grep -c "^pocket-ui-info/rocknix-licenses/.*[^/]$" "$W/lists/fat")" = "$ROCKNIX_LICENSE_FILES" ] && grep -qx "pocket-ui-info/rocknix-licenses/LICENSE.md" "$W/lists/fat" && grep -qx "pocket-ui-info/rocknix-licenses/licenses/GPL-2.0-only.txt" "$W/lists/fat"'
for f in KERNEL KERNEL.md5 SYSTEM.md5 EFI/BOOT/BOOTAA64.EFI boot/grub/grub.cfg boot/grub/grub-efi-arm64-bin.version \
  boot/pocket/Image boot/pocket/KERNEL.source.md5 boot/pocket/$SM8250_DTB_FILE loader/entries/pocket-ui.conf mount-storage.sh post-flash.sh \
  pocket-ui-info/README.txt pocket-ui-info/pocket-ui-os.txt; do
  mkdir -p "$W/fat/$(dirname "$f")"
  mcopy -n -i "$FAT" "::/$f" "$W/fat/$f" 2>/dev/null
done
check "KERNEL is ROCKNIX $ROCKNIX_TAG (md5 $KERNEL_MD5)" '[ "$(md5 "$W/fat/KERNEL")" = "$KERNEL_MD5" ]'
check "KERNEL.md5 agrees" '[ "$(cut -d" " -f1 "$W/fat/KERNEL.md5")" = "$KERNEL_MD5" ]'
mcopy -n -i "$FAT" ::/SYSTEM "$W/SYSTEM" 2>/dev/null
check "SYSTEM is ROCKNIX $ROCKNIX_TAG's without SYSTEM_REMOVE (md5 $POCKET_SYSTEM_MD5)" '[ "$(md5 "$W/SYSTEM")" = "$POCKET_SYSTEM_MD5" ]'
check "SYSTEM.md5 agrees, in ROCKNIX's format" '[ "$(mtype -i "$FAT" ::/SYSTEM.md5)" = "$POCKET_SYSTEM_MD5  target/SYSTEM" ]'

check "FAT free space is all zeros (no remnant of ROCKNIX's original SYSTEM)" \
  'python3 -I /repo/scripts/image/fat-free-zero.py "$IMG" "$((P1_START * 512))" --check >/dev/null'
dd if="$IMG" of="$W/p1.fat" bs=512 skip="$P1_START" count="$P1_SIZE" status=none
check "FAT file system clean (fsck.vfat -n)" 'fsck.vfat -n "$W/p1.fat" >"$W/lists/fsck.vfat" 2>&1'
rm -f "$W/p1.fat"

echo "== inside SYSTEM"
unsquashfs -lln "$W/SYSTEM" 2>/dev/null | sed -n 's#^.* squashfs-root/##p' >"$W/lists/system"
check "SYSTEM lists its files ($(wc -l <"$W/lists/system") entries)" '[ "$(wc -l <"$W/lists/system")" -gt 60000 ]'
for p in $SYSTEM_REMOVE; do
  check "not in SYSTEM: $p" '! grep -q "^$p\\( \\|/\\|$\\)" "$W/lists/system"'
done
syscat() { unsquashfs -cat "$W/SYSTEM" "$1" 2>/dev/null; }
echo "$SYSTEM_ZIP_REMOVE" | while read -r z glob; do
  [ -n "$z" ] || continue
  syscat "$z" >"$W/lists/zip"
  check "$z: intact, without $glob" \
    'unzip -tq "$W/lists/zip" >/dev/null && [ -z "$(unzip -Z1 "$W/lists/zip" | grep "^$(echo "$glob" | sed "s/\\*/[^\\/]*/g")\$")" ]' || echo "FAILED-ZIP" >>"$W/lists/zipfail"
done
check "every SYSTEM_ZIP_REMOVE archive checked out" '[ ! -e "$W/lists/zipfail" ]'
rm -f "$W/lists/zip" "$W/lists/zipfail"
# Remote access stays off until the player turns it on in pocket-ui (docs/SECURITY-HARDENING.md).
for k in ssh.enabled samba.enabled syncthing.enabled; do
  check "ROCKNIX's default $k=0 (nothing listens until it is turned on)" 'syscat usr/config/system/configs/system.cfg | grep -qx "$k=0"'
done
check "no SSH keys or host keys in SYSTEM (usr/config/ssh/authorized_keys, ssh_host_*)" \
  '! grep -Eq "(^usr/config/ssh/authorized_keys|ssh_host_.*key)" "$W/lists/system"'
check "the kernel command line does not turn SSH on (no ssh word)" '! grep -Eq "^ *linux .* ssh( |$)" "$W/fat/boot/grub/grub.cfg"'
check "the only BIOS file in SYSTEM is ReGBA's open-source GBA BIOS (GPL, md5 $REGBA_BIOS_MD5)" \
  '[ "$(grep -i "bios.*\\.bin$" "$W/lists/system")" = usr/config/nanoboyadvance/bios/gba_bios.bin ] && [ "$(syscat usr/config/nanoboyadvance/bios/gba_bios.bin | md5sum | cut -d" " -f1)" = "$REGBA_BIOS_MD5" ]'
FW=usr/lib/kernel-overlays/base/lib/firmware
unsquashfs -lln "$W/SYSTEM" "$FW" 2>/dev/null | grep '^-' | sed -n "s#^.* squashfs-root/$FW/##p" | sort >"$W/lists/firmware"
check "every firmware file in SYSTEM ($(wc -l <"$W/lists/firmware")) is listed with its terms in firmware-licences/README.txt" \
  '( while read -r f; do grep -q " $f " /repo/deploy/image/firmware-licences/README.txt || { echo "     not listed: $f"; exit 1; }; done <"$W/lists/firmware" )'
# What the first-start simulation below needs from SYSTEM (scripts/image/first-boot-sim.sh takes a folder), before SYSTEM goes.
rm -rf "$W/first-boot-system"
unsquashfs -q -f -d "$W/first-boot-system" "$W/SYSTEM" usr/bin/automount usr/config/system-dirs.conf \
  usr/lib/systemd/system/rocknix-automount.service etc/os-release usr/lib/os-release usr/lib/tmpfiles.d >/dev/null 2>&1
rm -f "$W/SYSTEM"

echo "== boot files"
sm8250_card_text </repo/deploy/sd-efi/grub.cfg >"$W/grub.expected"
check "grub.cfg is the template with this model's name and single tree" 'same "$W/fat/boot/grub/grub.cfg" "$W/grub.expected" && [ "$(grep -c "^ *devicetree " "$W/grub.expected")" = 1 ]'
G=$W/fat/boot/grub/grub.cfg
# Read on its own, not against the template: 0.6.0's Pocket 5 and Flip 2 cards matched it and still named the Mini V2.
check "grub.cfg's comments name this card's model ($SM8250_MODEL_NAME) and tree, and no other SM8250 model (card-texts.sh)" \
  'grub_names_card "$G" "$SM8250_MODEL_NAME" "$SM8250_DTB_FILE" && card_names_no_other "$G" SM8250 "$SM8250_MODEL"'
check "grub.cfg finds the FAT partition by label ROCKNIX" 'grep -Eq "^ *search .*--label ROCKNIX$" "$G"'
check "grub.cfg loads /boot/pocket/Image" 'grep -Eq "^ *linux /boot/pocket/Image " "$G"'
check "grub.cfg loads /boot/pocket/$SM8250_DTB_FILE" 'grep -Eq "^ *devicetree /boot/pocket/$SM8250_DTB_FILE$" "$G"'
check "kernel command line: boot=LABEL=ROCKNIX disk=LABEL=STORAGE" 'grep -Eq "^ *linux .* boot=LABEL=ROCKNIX disk=LABEL=STORAGE " "$G"'
# The quiet start (docs/BOOT-SPLASH.md): no kernel or GRUB text on the screen, and fbcon left as the kernel sets it.
check "kernel command line: quiet loglevel=3 vt.global_cursor_default=0" 'grep -Eq "^ *linux .* rootwait quiet loglevel=3 vt.global_cursor_default=0 " "$G"'
check "grub.cfg prints nothing (no echo) and leaves fbcon alone (no fbcon=; comments may name it)" 'grub_cfg_quiet_clean "$G"'
check "boot-quiet.sh (deploy/grub-quiet.sh) finds this grub.cfg already quiet and would change nothing" \
  'grub_cfg_quiet_for_boot_quiet "$G" /repo/deploy/grub-quiet.sh'
for p in $(awk '$1 == "linux" || $1 == "devicetree" || $1 == "initrd" { print $2 }' "$G"); do
  check "file named in grub.cfg exists: $p" '[ -s "$W/fat$p" ]'
done
# OpenABL ("Boot mode: Linux") reads the BLS entry before EFI/BOOT/BOOTAA64.EFI: the same kernel, tree and command line.
# The exact file list above also keeps extlinux/ and boot.scr off the card, which Retroid's u-boot would start before GRUB.
sm8250_card_text </repo/deploy/sd-efi/loader/entries/pocket-ui.conf >"$W/bls.expected"
B=$W/fat/loader/entries/pocket-ui.conf
check "loader/entries/pocket-ui.conf is the template with this model's tree" 'same "$B" "$W/bls.expected"'
check "the BLS entry starts what grub.cfg starts (kernel, $SM8250_DTB_FILE, command line), no initrd" 'bls_matches_grub "$B" "$G"'
check "GRUB is an arm64 EFI application" 'file -b "$W/fat/EFI/BOOT/BOOTAA64.EFI" | grep -q "EFI application.*Aarch64"'
# Built from the pinned packages (pins.sh GRUB_DEB_*), so a difference is a failure, not a warning (22.11.2026: Debian's newest,
# 2.12-9+deb13u4, gave another file and the release refused the cards).
check "GRUB is byte for byte the one on the author's device (md5 $GRUB_EFI_MD5_DEVICE, Debian $GRUB_DEB_VERSION)" '[ "$(md5 "$W/fat/EFI/BOOT/BOOTAA64.EFI")" = "$GRUB_EFI_MD5_DEVICE" ]'
check "GRUB version recorded: $(cat "$W/fat/boot/grub/grub-efi-arm64-bin.version" 2>/dev/null)" 'grep -qx "grub-efi-arm64-bin $GRUB_DEB_VERSION (source grub2 $GRUB_DEB_VERSION)" "$W/fat/boot/grub/grub-efi-arm64-bin.version"'
check "Image is the one on the author's device (md5 $IMAGE_MD5)" '[ "$(md5 "$W/fat/boot/pocket/Image")" = "$IMAGE_MD5" ]'
python3 -I - "$W/fat/KERNEL" "$W/kernel-image" <<'EOF'
import struct, sys, zlib
d = open(sys.argv[1], 'rb').read()
size, page = struct.unpack('<I', d[8:12])[0], struct.unpack('<I', d[36:40])[0]
payload = d[page:page + size]
open(sys.argv[2], 'wb').write(zlib.decompressobj(31).decompress(payload) if payload[:2] == b'\x1f\x8b' else payload)
EOF
check "Image is unpacked from this KERNEL" 'same "$W/kernel-image" "$W/fat/boot/pocket/Image"'
rm -f "$W/kernel-image"
D=$W/fat/boot/pocket/$SM8250_DTB_FILE
check "dtb is the pinned UFS-disabled tree (md5 $DTB_MD5)" '[ "$(md5 "$D")" = "$DTB_MD5" ]'
check "dtb model is $SM8250_MODEL_NAME" '[ "$(fdtget -t s "$D" / model)" = "$SM8250_MODEL_NAME" ]'
check "dtb: internal UFS disabled (Android stays invisible)" \
  '[ "$(fdtget -t s "$D" /soc@0/ufshc@1d84000 status)" = disabled ] && [ "$(fdtget -t s "$D" /soc@0/phy@1d87000 status)" = disabled ]'
check "KERNEL.source.md5 names this KERNEL" '[ "$(cat "$W/fat/boot/pocket/KERNEL.source.md5")" = "$KERNEL_MD5" ]'
check "initramfs hook mount-storage.sh is deploy/image/mount-storage.sh" 'same "$W/fat/mount-storage.sh" /repo/deploy/image/mount-storage.sh'
check "initramfs hook post-flash.sh is deploy/image/post-flash.sh" 'same "$W/fat/post-flash.sh" /repo/deploy/image/post-flash.sh'
check "early picture: a line in cards.txt for this card ($(early_splash_key SM8250 "$ES_MODEL" 2>/dev/null))" '[ -s "$W/lists/early" ]'
check "early picture: its files are the repository's (the pinned program, the card's art)" 'early_same'
check "pocket-ui-info/pocket-ui-os.txt: $POCKET_OS_NAME $VERSION, for Settings > About" \
  '[ "$(cat "$W/fat/pocket-ui-info/pocket-ui-os.txt")" = "$(printf "NAME=%s\nVERSION=%s" "$POCKET_OS_NAME" "$VERSION")" ]'

echo "== notes on the card (pocket-ui-info/README.txt)"
R=$W/fat/pocket-ui-info/README.txt
check "names version $VERSION" 'grep -q "pocket-ui $VERSION" "$R"'
check "names this card's model and image ($SM8250_MODEL_NAME, pocket-ui-$VERSION-$SM8250_MODEL.img.xz), no other SM8250 model" \
  'grep -q "for the $SM8250_MODEL_NAME: SD card image" "$R" && grep -qF "Write pocket-ui-$VERSION-$SM8250_MODEL.img.xz " "$R" && card_names_no_other "$R" SM8250 "$SM8250_MODEL"'
check "$POCKET_OS_NAME, built on ROCKNIX, not made or endorsed by its team, with link" 'grep -q "$POCKET_OS_NAME $VERSION" "$R" && grep -q "built on ROCKNIX" "$R" && grep -q "not made or" "$R" && grep -q "https://github.com/ROCKNIX/distribution" "$R"'
check "source offer: ROCKNIX tag $ROCKNIX_TAG and commit" 'grep -q "tag $ROCKNIX_TAG" "$R" && grep -q "$ROCKNIX_COMMIT" "$R"'
check "artwork under CC BY-NC-SA 4.0" 'grep -q "CC BY-NC-SA 4.0" "$R"'
check "free, non-commercial distribution only" 'grep -qi "non-commercial" "$R"'
check "says: no BIOS files, no games" 'grep -q "no BIOS files" "$R"'
check "says what was removed from SYSTEM and why (SKick, extra firmware)" 'grep -q "skick346.lha" "$R" && grep -q "AYN Thor" "$R"'
check "names the GBA BIOS as ReGBA's open-source replacement" 'grep -q "Nebuleon/ReGBA" "$R"'
check "says remote access is off, and that pocket-ui makes the password" 'grep -q "Remote access (SSH), file sharing and Syncthing are off" "$R"'
check "points to the source next to the image and to SOURCE-OFFER.txt" 'grep -q "pocket-ui-info/SOURCE-OFFER.txt" "$R"'
warn "names a clean pocket-ui source (no -dirty commit)" '! grep -q -- "-dirty" "$R"'
mcopy -n -i "$FAT" ::/pocket-ui-info/SOURCE-OFFER.txt "$W/fat/pocket-ui-info/SOURCE-OFFER.txt" 2>/dev/null
O=$W/fat/pocket-ui-info/SOURCE-OFFER.txt
check "SOURCE-OFFER.txt: written offer for three years, how to ask, ROCKNIX tag and commit" \
  'grep -q "^Written offer" "$O" && grep -q "at least three years" "$O" && grep -q "https://github.com/.*/issues" "$O" && grep -q "$ROCKNIX_COMMIT" "$O" && grep -q "pocket-ui $VERSION" "$O"'
check "SOURCE-OFFER.txt: the title names $SM8250_MODEL_NAME, the offer this card's image pocket-ui-$VERSION-$SM8250_MODEL.img.xz, no other model" \
  'offer_names_card "$O" "$VERSION" "$SM8250_MODEL_NAME" "pocket-ui-$VERSION-$SM8250_MODEL" && card_names_no_other "$O" SM8250 "$SM8250_MODEL"'
mkdir -p "$W/fat/pocket-ui-info/firmware-licences"
for f in /repo/deploy/image/firmware-licences/*; do
  mcopy -n -i "$FAT" "::/pocket-ui-info/firmware-licences/${f##*/}" "$W/fat/pocket-ui-info/firmware-licences/${f##*/}" 2>/dev/null
done
check "firmware-licences/ is deploy/image/firmware-licences/" 'diff -r -q "$W/fat/pocket-ui-info/firmware-licences" /repo/deploy/image/firmware-licences >/dev/null'
check "pocket-ui licensed GPL-2.0-or-later, credits in NOTICE.md" \
  'grep -q "GNU GPL version 2 or later (pocket-ui-info/LICENSE)" "$R" && grep -q "pocket-ui-info/NOTICE.md" "$R"'
for f in LICENSE NOTICE.md; do
  if [ -f "/repo/$f" ]; then
    mcopy -n -i "$FAT" "::/pocket-ui-info/$f" "$W/fat/pocket-ui-info/$f" 2>/dev/null
    check "pocket-ui-info/$f is the repository's" 'same "$W/fat/pocket-ui-info/$f" "/repo/$f"'
  else
    warn "pocket-ui-info/$f: the repository has no $f yet (the image is not releasable without it)" false
  fi
done

for f in LICENSE NOTICE.md FONTS-OFL.txt THIRD-PARTY-CRATES.md THIRD-PARTY-LICENSES.txt; do
  mkdir -p "$W/fat/pocket-ui-info/licences"
  mcopy -n -i "$FAT" "::/pocket-ui-info/licences/$f" "$W/fat/pocket-ui-info/licences/$f" 2>/dev/null
  check "pocket-ui-info/licences/$f is not empty" '[ -s "$W/fat/pocket-ui-info/licences/$f" ]'
done
check "pocket-ui-info/licences/FONTS-OFL.txt is assets/fonts/OFL.txt" 'same "$W/fat/pocket-ui-info/licences/FONTS-OFL.txt" /repo/assets/fonts/OFL.txt'

echo "== STORAGE partition"
dd if="$IMG" of="$W/p2.ext4" bs=512 skip="$P2_START" count="$P2_SIZE" status=none
check "label STORAGE (disk=LABEL=STORAGE)" '[ "$(e2label "$W/p2.ext4")" = STORAGE ]'
check "file system clean (e2fsck -fn)" 'e2fsck -fn "$W/p2.ext4" >"$W/lists/e2fsck" 2>&1'
check "STORAGE survives the first boot's resize on any card, 8 GB to 2 TB (grow-check.sh)" 'P2_START=$P2_START sh /repo/scripts/image/grow-check.sh "$W/p2.ext4"'
# Dumped inside the container, not to the bind mount, so owners and modes are the ones in the image.
S=/tmp/storage
rm -rf "$S"
mkdir -p "$S"
debugfs -R "rdump / $S" "$W/p2.ext4" >/dev/null 2>&1
(cd "$S" && find . -printf '%m %U:%G %y %p %l\n' | sed 's/ $//' | sort) >"$W/lists/storage"
V=$VERSION
sort >"$W/lists/storage.expected" <<EOF
755 0:0 d .
700 0:0 d ./lost+found
644 0:0 f ./.please_resize_me
755 0:0 d ./.pocket-seed
755 0:0 d ./.pocket-seed/.config
755 0:0 d ./.pocket-seed/.config/autostart
755 0:0 f ./.pocket-seed/.config/autostart/pocket-ui-image-defaults
755 0:0 d ./.pocket-seed/.config/system.d
755 0:0 d ./.pocket-seed/.config/system.d/essway.service.d
644 0:0 f ./.pocket-seed/.config/system.d/essway.service.d/10-pocket-ui.conf
644 0:0 f ./.pocket-seed/.config/system.d/pocket-splash.service
755 0:0 d ./.pocket-seed/.config/system.d/rocknix-automount.service.d
644 0:0 f ./.pocket-seed/.config/system.d/rocknix-automount.service.d/20-pocket-games-card.conf
755 0:0 d ./.pocket-seed/.config/system.d/sysinit.target.wants
777 0:0 l ./.pocket-seed/.config/system.d/sysinit.target.wants/pocket-splash.service ../pocket-splash.service
777 0:0 l ./.pocket-seed/.config/system.d/rocknix-report-stats.timer /dev/null
777 0:0 l ./.pocket-seed/.config/system.d/rocknix-report-stats.service /dev/null
777 0:0 l ./.pocket-seed/.config/system.d/rpcbind.socket /dev/null
777 0:0 l ./.pocket-seed/.config/system.d/rpcbind.service /dev/null
777 0:0 l ./.pocket-seed/.config/system.d/wsdd2.service /dev/null
755 0:0 d ./pocket-ui
755 0:0 f ./pocket-ui/games-card.sh
755 0:0 f ./pocket-ui/run-pocket-ui.sh
777 0:0 l ./pocket-ui/current releases/$V
777 0:0 l ./pocket-ui/pocket-ui current/pocket-ui
777 0:0 l ./pocket-ui/pocket-core current/pocket-core
777 0:0 l ./pocket-ui/portmaster-setup.sh current/portmaster-setup.sh
777 0:0 l ./pocket-ui/licences /flash/pocket-ui-info/licences
755 0:0 d ./pocket-ui/releases
755 0:0 d ./pocket-ui/releases/$V
755 0:0 f ./pocket-ui/releases/$V/pocket-ui
755 0:0 f ./pocket-ui/releases/$V/pocket-core
755 0:0 f ./pocket-ui/releases/$V/pocket-splash
755 0:0 f ./pocket-ui/releases/$V/portmaster-setup.sh
EOF
if [ -f "$S/pocket-ui/releases/$V/cores/gpsp_libretro.so" ]; then
  check "bundled gpSP is the pinned ARM64 core with intact licence, source and recipe" \
    'sh /repo/scripts/image/gba-checks.sh --validate "$S/pocket-ui/releases/$V/cores"'
  sh /repo/scripts/image/gba-checks.sh --files "$V" >>"$W/lists/storage.expected"
  sort -u -o "$W/lists/storage.expected" "$W/lists/storage.expected"
fi
if LC_ALL=C grep -a -q dsperate "$S/pocket-ui/releases/$V/pocket-ui"; then
  check "DSperate core, matching source and notices are intact" \
    'python3 -I /repo/scripts/dsperate-files.py --check "$S/pocket-ui/releases/$V/cores"'
  python3 -I /repo/scripts/image/ds-checks.py "$S/pocket-ui/releases/$V/cores" "$V" >>"$W/lists/storage.expected"
  sort -u -o "$W/lists/storage.expected" "$W/lists/storage.expected"
fi
# armGBA (scripts/armgba-files.sh, staged by make-image.sh --armgba): the verified core, its licences, source and recipe;
# the expected list is the core, the folder and exactly the files its SHA256SUMS covers (an extra file there fails the list).
# 03.12.2026: as check-h700.sh since 1ca69b6c2; an SM8250 card built with --armgba failed "exactly the expected files" here.
if [ -f "$S/pocket-ui/releases/$V/cores/armgba_libretro.so" ] || LC_ALL=C grep -a -q 'cores/armgba_libretro.so' "$S/pocket-ui/releases/$V/pocket-ui"; then
  check "armGBA core is the pinned build with its licences, source and recipe (scripts/armgba-files.sh --check)" \
    'sh /repo/scripts/armgba-files.sh --check "$S/pocket-ui/releases/$V/cores"'
  sh /repo/scripts/armgba-files.sh --expected "$V" "$S/pocket-ui/releases/$V/cores" >>"$W/lists/storage.expected"
  sort -u -o "$W/lists/storage.expected" "$W/lists/storage.expected"
fi
# hakuX (Xbox, SM8250 is Xbox-capable): must be intact beside the release whenever pocket-ui supports Xbox.
if [ -d "$S/pocket-ui/releases/$V/hakux" ] || LC_ALL=C grep -a -q 'hakux_libretro.so' "$S/pocket-ui/releases/$V/pocket-ui"; then
  check "hakuX Xbox core is intact on SM8250 card (scripts/hakux-files.sh --check)" \
    'sh /repo/scripts/hakux-files.sh --check "$S/pocket-ui/releases/$V/hakux"'
  if [ -d "$S/pocket-ui/releases/$V/hakux" ]; then
    sh /repo/scripts/hakux-files.sh --expected "$V" "$S/pocket-ui/releases/$V/hakux" >>"$W/lists/storage.expected"
    sort -u -o "$W/lists/storage.expected" "$W/lists/storage.expected"
  fi
fi
check "no GPL source.tar.gz on STORAGE (written SOURCE-OFFER.txt replaces bundled source archives)" \
  '[ -z "$(find "$S" -name "source.tar.gz")" ]'
# 25.11.2026: the font files every package carries (scripts/shipped-fonts.sh, as scripts/image/build.sh puts them in), byte for
# byte; the 0.7.1 cards failed "exactly the expected files" because this list did not know the fonts/ folder
SHIPPED_FONTS=$(sed -n 's/^FONTS="\(.*\)"$/\1/p' /repo/scripts/shipped-fonts.sh 2>/dev/null)
if [ -n "$SHIPPED_FONTS" ]; then
  check "the shipped font files are assets/fonts', byte for byte" 'sh /repo/scripts/shipped-fonts.sh --check "$S/pocket-ui/releases/$V"'
  { echo "755 0:0 d ./pocket-ui/releases/$V/fonts"; for f in $SHIPPED_FONTS; do echo "644 0:0 f ./pocket-ui/releases/$V/fonts/$f"; done; } >>"$W/lists/storage.expected"
  sort -u -o "$W/lists/storage.expected" "$W/lists/storage.expected"
fi
check "exactly the expected files, owners and modes" 'same "$W/lists/storage" "$W/lists/storage.expected"' ||
  diff "$W/lists/storage.expected" "$W/lists/storage" | sed 's/^/     /'
check ".please_resize_me there: ROCKNIX grows STORAGE at the first boot" '[ -f "$S/.please_resize_me" ]'
check "no /storage/.config or .cache yet (fs-resize would refuse to grow)" '[ ! -e "$S/.config" ] && [ ! -e "$S/.cache" ]'
check "drop-in waiting in .pocket-seed is deploy/essway-pocket-ui.conf" \
  'same "$S/.pocket-seed/.config/system.d/essway.service.d/10-pocket-ui.conf" /repo/deploy/essway-pocket-ui.conf'
check "boot screen unit waiting in .pocket-seed is deploy/pocket-splash.service" \
  'same "$S/.pocket-seed/.config/system.d/pocket-splash.service" /repo/deploy/pocket-splash.service'
check "an ArkOS card in the second slot: deploy/image/games-card.sh, started by the seed's automount drop-in" \
  'same "$S/pocket-ui/games-card.sh" /repo/deploy/image/games-card.sh && same "$S/.pocket-seed/.config/system.d/rocknix-automount.service.d/20-pocket-games-card.conf" /repo/deploy/image/rocknix-automount-games-card.conf'
# deploy/image/image-defaults.sh with the model's hostname on its NAME line (image_hostname, pins.sh), a valid name that is not
# ROCKNIX's default.
HOST=$(image_hostname "$MODEL")
sed "s/^NAME=pocket-ui\$/NAME=$HOST/" /repo/deploy/image/image-defaults.sh >"$W/lists/image-defaults.expected"
check "first-start settings waiting in .pocket-seed are deploy/image/image-defaults.sh with the hostname $HOST" \
  'same "$S/.pocket-seed/.config/autostart/pocket-ui-image-defaults" "$W/lists/image-defaults.expected" && grep -qx "NAME=$HOST" "$S/.pocket-seed/.config/autostart/pocket-ui-image-defaults" && printf %s "$HOST" | grep -Eq "^[a-z][a-z0-9-]{0,23}\$" && [ "$HOST" != ROCKNIX ]'
check "licence texts: STORAGE links to the FAT partition's copy, which has the repository's LICENSE and NOTICE.md, the fonts' OFL, the crates' texts" \
  '[ "$(readlink "$S/pocket-ui/licences")" = /flash/pocket-ui-info/licences ] && same "$W/fat/pocket-ui-info/licences/LICENSE" /repo/LICENSE && same "$W/fat/pocket-ui-info/licences/NOTICE.md" /repo/NOTICE.md && same "$W/fat/pocket-ui-info/licences/FONTS-OFL.txt" /repo/assets/fonts/OFL.txt && [ -s "$W/fat/pocket-ui-info/licences/THIRD-PARTY-CRATES.md" ] && grep -q "^adler2 " "$W/fat/pocket-ui-info/licences/THIRD-PARTY-LICENSES.txt"'
check "launcher is deploy/run-pocket-ui.sh" 'same "$S/pocket-ui/run-pocket-ui.sh" /repo/deploy/run-pocket-ui.sh'
check "portmaster-setup.sh is deploy/portmaster-setup.sh" 'same "$S/pocket-ui/releases/$V/portmaster-setup.sh" /repo/deploy/portmaster-setup.sh'
for b in pocket-ui pocket-core pocket-splash; do
  check "$b is an aarch64 Linux program" 'file -b "$S/pocket-ui/releases/$V/$b" | grep -q "ELF 64-bit LSB.*ARM aarch64"'
done
echo "-- first start, nothing from a developer device:"
check "no pocket-ui settings (first-start setup runs)" '[ -z "$(find "$S" -path "*/.config/pocket-ui*")" ]'
check "no dev-ssh marker, no SSH keys" '[ -z "$(find "$S" -name dev-ssh -o -name .ssh -o -name "*authorized_keys*" -o -name "ssh_host_*")" ]'
check "no Wi-Fi credentials (iwd, NetworkManager, wpa_supplicant)" \
  '[ -z "$(find "$S" -name "*.psk" -o -name "*.8021x" -o -name "*.nmconnection" -o -name "wpa_supplicant*" -o -path "*/iwd*")" ]'
check "no recents, saves or games" '[ -z "$(find "$S" -name "recents*" -o -name roms -o -name "*.srm" -o -name "*.state*")" ]'
check "no BIOS files" 'no_bios_files "$S" "$W/lists/fat" "$V"'
check "no update left pending (update-pending, previous, dev.env)" \
  '[ ! -e "$S/pocket-ui/update-pending" ] && [ ! -L "$S/pocket-ui/previous" ] && [ ! -e "$S/pocket-ui/dev.env" ]'
# 01.12.2026 (the Pocket 1 test1 card came up with 0 system folders in roms/): the first start and two more, simulated with this
# card's own SYSTEM, STORAGE and initramfs hook (scripts/image/first-boot-sim.sh): roms/ must show every folder of system-dirs.conf
# and a card with games must not change.
FB=$W/first-boot-flash; rm -rf "$FB"; mkdir -p "$FB"
for f in $(mdir -b -i "$FAT" ::/ 2>/dev/null | sed 's#^::/##' | grep -E '^(mount-storage\.sh|games-first-start\.sh|resize_storage_[0-9]+G)$'); do
  mcopy -n -i "$FAT" "::/$f" "$FB/$f" 2>/dev/null
done
GD=; [ "${GAMES:-0}" = 0 ] || GD=--games-drive
bash /repo/scripts/image/first-boot-sim.sh "$W/first-boot-system" "$S" "$FB" /tmp/first-boot $GD >"$W/lists/first-boot" 2>&1 || fails=$((fails + 1))
cat "$W/lists/first-boot"
# The programs grow with every release and STORAGE stays $((P2_SIZE / 2048)) MiB until the first boot grows it (debugfs fails when full: 0.3.1).
# A finished image has to keep P2_MIN_HEADROOM_BLOCKS free, about two releases of growth: a failure, not a warning.
FREE=$(dumpe2fs -h "$W/p2.ext4" 2>/dev/null | sed -n 's/^Free blocks: *//p')
echo "STORAGE before the first boot: $(du -sh "$S" | cut -f1) used of $((P2_SIZE / 2048)) MB, ${FREE:-?} of $P2_FREE_BLOCKS blocks (4 KiB) free"
check "STORAGE keeps at least $P2_MIN_HEADROOM_BLOCKS blocks ($((P2_MIN_HEADROOM_BLOCKS * 4)) KiB) free for the programs to grow" '[ "${FREE:-0}" -ge "$P2_MIN_HEADROOM_BLOCKS" ]'
# For the --version check outside (scripts/check-image.sh).
[ -d "$S/pocket-ui/releases" ] && cp -r "$S/pocket-ui/releases" "$W/releases"

# The work files back to the user who started the check (CHECK_OWNER, uid:gid): root's directories in a bind mount
# could not be removed without root on a Linux machine.
[ -z "${CHECK_OWNER:-}" ] || chown -R "$CHECK_OWNER" "$W" 2>/dev/null || true

echo
if [ $fails -eq 0 ]; then
  echo "all checks passed ($warns warnings)"
else
  echo "$fails checks failed ($warns warnings)"
  exit 1
fi
