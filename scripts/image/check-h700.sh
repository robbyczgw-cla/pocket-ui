#!/bin/sh
# Offline checks of a pocket-ui SD image of a family that boots ROCKNIX's own way: FAMILY=H700, SM8550, RK3566, RK3566A, RK3326 or RK3576 (the other half
# of scripts/image/check.sh). Runs in the pocket-image-tools container (scripts/check-image-family.sh starts it), with the
# repository at /repo. Only reads the image: the FAT partition through mtools, STORAGE as a copy.
#   FAMILY=H700 check-h700.sh IMG VERSION WORKDIR MODEL
set -u
. /repo/scripts/image/pins.sh
. /repo/scripts/image/grub-checks.sh
. /repo/scripts/image/card-texts.sh
. /repo/scripts/image/bios-checks.sh
. /repo/scripts/image/p2-table.sh
. /repo/scripts/image/tools.sh
IMG=$1
VERSION=$2
W=$3
MODEL=$4
FAMILY=${FAMILY:-H700}
FAM=$(echo "$FAMILY" | tr 'A-Z' 'a-z')
family_pins "$FAMILY"
# The RK3326 device-test card (pins.sh is_devtest): the USB network preset, SSH on and a public key; never on any other card.
DEVTEST=0
[ "$FAMILY" != RK3326 ] || ! is_devtest RK3326 "$MODEL" || DEVTEST=1
# RK3326: a card on ROCKNIX's image b (pins.sh is_image_b: its U-Boot and boot.scr), and the R36S cards (r36s-panels/, the screen hook).
IMAGEB=0 R36S=0
[ "$FAMILY" != RK3326 ] || ! is_image_b RK3326 "$MODEL" || IMAGEB=1
[ "$FAMILY" != RK3326 ] || ! rk3326_r36s_card "$MODEL" || R36S=1
# This model's card makes a GAMES drive (pins.sh); every other one is ROCKNIX's layout, with none of its files on it.
GAMES=0
has_games_drive "$FAMILY" "$MODEL" && GAMES=1
# This model's card also starts through UEFI and OpenABL's BLS entry (pins.sh SM8550_EFI_MODELS): GRUB, its files, p1 an ESP.
EFI=0
P1_TYPE=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7
if is_efi_card "$FAMILY" "$MODEL"; then
  EFI=1
  sm8550_efi_pins "$MODEL"
  P1_TYPE=$SM8250_ESP_TYPE
fi
set -- $(echo "$FAM_MODELS" | awk -v m="$MODEL" '$1 == m { print $2, $3, $4 }')
[ $# = 3 ] || { echo "FAIL $MODEL is not in ${FAMILY}_MODELS"; exit 1; }
DTB_NAME=$1
DTB_MD5_WANT=$2
DT_MODEL=$(echo "$3" | tr _ ' ')
# The family's pins under the names the shared checks use.
SYSTEM_REMOVE=$FAM_SYSTEM_REMOVE
SYSTEM_ZIP_REMOVE=$FAM_SYSTEM_ZIP_REMOVE
POCKET_SYSTEM_MD5=$FAM_POCKET_SYSTEM_MD5
KERNEL_MD5=$FAM_KERNEL_MD5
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
part() { grep "^$IMG$1 " "$W/lists/sfdisk" | sed 's/^[^:]*: *//; s/, uuid=[^,]*//' | tr -s ' '; }
check "exactly two partitions" '[ "$(grep -c "^$IMG[0-9]" "$W/lists/sfdisk")" = 2 ]'
# An MBR on the H700, RK3326 and RK3566A (pins-rk3566a.sh RK3566A_TABLE=dos).
if [ "$FAMILY" = H700 ] || [ "$FAMILY" = RK3326 ] || [ "${FAM_TABLE:-gpt}" = dos ]; then
check "MBR (dos), as ROCKNIX's $FAMILY image" 'grep -qx "label: dos" "$W/lists/sfdisk"'
check "p1 FAT32 (LBA), bootable, as in ROCKNIX $ROCKNIX_TAG" \
  '[ "$(part 1)" = "start= $P1_START, size= $P1_SIZE, type=c, bootable" ]'
check "p2 Linux, start as in ROCKNIX $ROCKNIX_TAG, size $P2_SIZE sectors (pins.sh: 128 MiB)" '[ "$(part 2)" = "start= $P2_START, size= $P2_SIZE, type=83" ]'
else
check "GPT, as ROCKNIX's $FAMILY image" 'grep -qx "label: gpt" "$W/lists/sfdisk"'
[ $EFI = 0 ] || echo "     (p1 typed as EFI system partition: Retroid's \"UEFI\" starts GRUB from it)"
check "p1 \"system\", as in ROCKNIX $ROCKNIX_TAG (type $P1_TYPE)" \
  '[ "$(part 1)" = "start= $P1_START, size= $P1_SIZE, type=$P1_TYPE, name=\"system\", attrs=\"LegacyBIOSBootable\"" ]'
check "p2 \"storage\", start as in ROCKNIX $ROCKNIX_TAG, size $P2_SIZE sectors (pins.sh: 128 MiB)" '[ "$(part 2)" = "start= $P2_START, size= $P2_SIZE, type=0FC63DAF-8483-4772-8E79-3D69D8477DE4, name=\"storage\"" ]'
fi
check "image size: ROCKNIX's, plus the 96 MiB STORAGE grew by ($IMG_BYTES bytes, pins.sh)" '[ "$(stat -c %s "$IMG")" = "$IMG_BYTES" ]'
check "partition table verifies, second GPT/last partition end inside the image (sfdisk -V)" 'sfdisk -V "$IMG" >/dev/null 2>&1'
# ROCKNIX's U-Boot sits before the first partition at 8 KiB (dd seek=8, bootloader/update.sh): the card's boot chain.
tail -c +8193 "$IMG" | head -c 666105 >"$W/lists/uboot"
DDR3=0
[ "$FAMILY" != H700 ] || ! is_ddr3 H700 "$MODEL" || DDR3=1
if [ "$FAMILY" = H700 ] && [ $DDR3 = 0 ]; then
  check "ROCKNIX's DDR4 U-Boot is 8 KiB into the card, unchanged" '[ "$(md5 "$W/lists/uboot")" = f7008775f3e7b5fa45f869288752d3a3 ]'
  check "the first 16 MiB (partition table, U-Boot) are the DDR4 image's, but for p2's size" '[ "$(loader_md5 "$IMG")" = "$H700_LOADER_MD5" ]'
elif [ $DDR3 = 1 ]; then
  check "ROCKNIX's DDR3 U-Boot is 8 KiB into the card, unchanged (the whole first 16 MiB are the DDR3 image's, but for p2's size)" '[ "$(loader_md5 "$IMG")" = "$H700_DDR3_LOADER_MD5" ]'
fi
# RK3566: ROCKNIX's idbloader and U-Boot sit in the 16 MiB before the first partition, with the GPT (the Generic card: the
# Generic image's).
GENERIC=0
[ "$FAMILY" != RK3566 ] || ! is_generic RK3566 "$MODEL" || GENERIC=1
if [ "$FAMILY" = RK3566 ] && [ $GENERIC = 0 ]; then
  check "ROCKNIX's idbloader, U-Boot and GPT (the card's first 16 MiB) unchanged, but for p2's size" \
    '[ "$(loader_md5 "$IMG")" = "$RK3566_LOADER_MD5" ]'
elif [ $GENERIC = 1 ]; then
  check "the Generic image's idbloader, U-Boot (anbernic-rgxx3) and GPT (the card's first 16 MiB) unchanged, but for p2's size" \
    '[ "$(loader_md5 "$IMG")" = "$RK3566_GENERIC_LOADER_MD5" ]'
elif [ "$FAMILY" = RK3566A ]; then
  check "AURKNIX's idbloader, U-Boot and MBR (the card's first 16 MiB) unchanged, but for p2's size" \
    '[ "$(loader_md5 "$IMG")" = "$RK3566A_LOADER_MD5" ]'
fi

# RK3576: ROCKNIX's idbloader, U-Boot and GPT, as on the RK3566.
if [ "$FAMILY" = RK3576 ]; then
  check "ROCKNIX's idbloader, U-Boot and GPT (the card's first 16 MiB) unchanged, but for p2's size" \
    '[ "$(loader_md5 "$IMG")" = "$RK3576_LOADER_MD5" ]'
fi

# RK3326: ROCKNIX's legacy U-Boot (image "a") in the 16 MiB before the first partition; a "b" card: image b's mainline U-Boot.
if [ "$FAMILY" = RK3326 ] && [ $IMAGEB = 0 ]; then
  check "ROCKNIX's legacy U-Boot and the MBR (the card's first 16 MiB) unchanged, but for p2's size" \
    '[ "$(loader_md5 "$IMG")" = "$RK3326_LOADER_MD5" ]'
elif [ $IMAGEB = 1 ]; then
  check "image b's mainline U-Boot and MBR (the card's first 16 MiB, $RK3326_B_IMG) unchanged, but for p2's size" \
    '[ "$(loader_md5 "$IMG")" = "$RK3326_B_LOADER_MD5" ]'
fi

echo "== FAT partition (/flash)"
# The base image's label (ROCKNIX; AURKNIX on RK3566A, which boots by UUID: RK3566A_APPEND below).
FAT_LABEL=${FAM_BOOT_LABEL:-ROCKNIX}
check "label $FAT_LABEL (the base image's)" 'mlabel -i "$FAT" -s :: 2>/dev/null | grep -q "Volume label is $FAT_LABEL"'
# Bare recursive listing: one path per line, directories with a trailing slash.
mdir -/ -b -i "$FAT" ::/ 2>/dev/null | sed 's#^::/##' | sort >"$W/lists/fat"
# The early picture's files (scripts/image/early-splash.sh): exactly the card's, byte for byte as in the repository.
REPO=/repo
. /repo/scripts/image/early-splash.sh
ES_MODEL=$MODEL
early_splash_files "$FAMILY" "$ES_MODEL" >"$W/lists/early" 2>/dev/null || : >"$W/lists/early"
cat >"$W/lists/fat.expected" <<EOF
KERNEL
KERNEL.md5
SYSTEM
SYSTEM.md5
device_trees/
dtb.img
extlinux/
extlinux/extlinux.conf
mount-storage.sh
overlays/
overlays/sun50i-h700-anbernic-rg35xx-2024-ddr3.dtbo
pocket-ui-info/
pocket-ui-info/README.txt
pocket-ui-info/SOURCE-OFFER.txt
pocket-ui-info/pocket-ui-os.txt
post-flash.sh
EOF
mdir -b -i "$FAT" ::/device_trees 2>/dev/null | sed 's#.*/#device_trees/#' >>"$W/lists/fat.expected"
# SM8550: ROCKNIX's ABL in the handheld starts KERNEL, so the card has none of the H700's boot files (and no rocknix_abl).
if [ "$FAMILY" = SM8550 ] || [ "$FAMILY" = SM4450 ]; then
  grep -Ev '^(device_trees/|dtb\.img|extlinux/|overlays/|games-first-start\.sh)' "$W/lists/fat.expected" >"$W/lists/fat.expected.new"
  mv "$W/lists/fat.expected.new" "$W/lists/fat.expected"
fi
if [ "$FAMILY" = SM4450 ]; then
  printf 'dtbs/\nloader/\nloader/entries/\nloader/entries/rocknix.conf\n' >>"$W/lists/fat.expected"
  echo "$SM4450_TREES" | awk 'NF { print "dtbs/" $1 ".dtb" }' >>"$W/lists/fat.expected"
fi
# The SM8550 Retroids: GRUB and what it starts, and OpenABL's entry; no extlinux/ or boot.scr (exact list).
if [ $EFI = 1 ]; then
  printf '%s\n' EFI/ EFI/BOOT/ EFI/BOOT/BOOTAA64.EFI boot/ boot/grub/ boot/grub/grub-efi-arm64-bin.version boot/grub/grub.cfg \
    boot/pocket/ boot/pocket/Image boot/pocket/KERNEL.source.md5 "boot/pocket/$EFI_DTB_FILE" loader/ loader/entries/ \
    loader/entries/pocket-ui.conf >>"$W/lists/fat.expected"
fi
# RK3566 / RK3566A: extlinux.conf names the model's tree in device_trees/ (no dtb.img); three undervolt overlays.
if [ "$FAMILY" = RK3566 ] || [ "$FAMILY" = RK3566A ]; then
  grep -Ev '^(dtb\.img|overlays/sun50i-)' "$W/lists/fat.expected" >"$W/lists/fat.expected.new"
  printf 'overlays/rk3566-undervolt-cpu-l%s.dtbo\n' 1 2 3 >>"$W/lists/fat.expected.new"
  # Extra FAT files the base image keeps (pins-rk3566a.sh RK3566A_FAT_KEEP); its FAT_DROP ones must be gone.
  for f in ${FAM_FAT_KEEP:-}; do echo "$f" >>"$W/lists/fat.expected.new"; done
  mv "$W/lists/fat.expected.new" "$W/lists/fat.expected"
fi
# RK3576: extlinux.conf names the one tree in device_trees/ (no dtb.img), no overlays.
if [ "$FAMILY" = RK3576 ]; then
  grep -Ev '^(dtb\.img|overlays/)' "$W/lists/fat.expected" >"$W/lists/fat.expected.new"
  mv "$W/lists/fat.expected.new" "$W/lists/fat.expected"
fi
# RK3326: the trees in the FAT root (FDTDIR /), boot.scr, ROCKNIX's extlinux variants and READMEs, and on the R36S cards
# r36s-panels/; no overlay.
if [ "$FAMILY" = RK3326 ]; then
  grep -Ev '^(device_trees/|dtb\.img|overlays/sun50i-)' "$W/lists/fat.expected" >"$W/lists/fat.expected.new"
  printf '%s\n' boot.scr extlinux/README.txt extlinux/extlinux.conf.g350 extlinux/extlinux.conf.r36s extlinux/extlinux.conf.rgb20s \
    overlays/README.txt stock/ stock/README.txt >>"$W/lists/fat.expected.new"
  if [ $R36S = 1 ]; then
    printf '%s\n' r36s-panels/ r36s-panels/README.txt >>"$W/lists/fat.expected.new"
    echo "$RK3326_PANELS" | awk 'NF { print "r36s-panels/" $1 ".dtbo" }' >>"$W/lists/fat.expected.new"
  fi
  mdir -b -i "$FAT" ::/ 2>/dev/null | sed -n 's#^::/\(.*\.dtb\)$#\1#p' >>"$W/lists/fat.expected.new"
  mv "$W/lists/fat.expected.new" "$W/lists/fat.expected"
fi
# The firmware's terms, as in the repository.
echo "pocket-ui-info/firmware-licences/" >>"$W/lists/fat.expected"
FWL=firmware-licences-$FAM
for f in $(ls "/repo/deploy/image/$FWL") $FAM_FW_SHARED; do echo "pocket-ui-info/firmware-licences/$f" >>"$W/lists/fat.expected"; done
# pocket-ui's LICENSE and NOTICE.md belong on the card as soon as the repository has them.
for f in LICENSE NOTICE.md; do [ ! -f "/repo/$f" ] || echo "pocket-ui-info/$f" >>"$W/lists/fat.expected"; done
# The crates' licence texts and the fonts' OFL (scripts/licence-files.sh); mdir lists the directory too.
echo "pocket-ui-info/licences/" >>"$W/lists/fat.expected"
for f in LICENSE NOTICE.md FONTS-OFL.txt THIRD-PARTY-CRATES.md THIRD-PARTY-LICENSES.txt; do echo "pocket-ui-info/licences/$f" >>"$W/lists/fat.expected"; done
[ $GAMES = 0 ] || echo games-first-start.sh >>"$W/lists/fat.expected"
echo "pocket-ui-splash/" >>"$W/lists/fat.expected"
while read -r n _; do echo "pocket-ui-splash/$n" >>"$W/lists/fat.expected"; done <"$W/lists/early"
sort -o "$W/lists/fat.expected" "$W/lists/fat.expected"
# ROCKNIX's LICENSE.md and licenses folder come from the tag at build time; counted and spot-checked below.
grep -v '^pocket-ui-info/rocknix-licenses/' "$W/lists/fat" >"$W/lists/fat.own"
check "exactly the expected files (ROCKNIX's, dtb.img, the hooks, pocket-ui-info/; nothing else)" 'same "$W/lists/fat.own" "$W/lists/fat.expected"' || diff "$W/lists/fat.expected" "$W/lists/fat.own" | sed 's/^/     /'
check "rocknix-licenses/: ROCKNIX's LICENSE.md and its licenses folder ($ROCKNIX_LICENSE_FILES files)" \
  '[ "$(grep -c "^pocket-ui-info/rocknix-licenses/.*[^/]$" "$W/lists/fat")" = "$ROCKNIX_LICENSE_FILES" ] && grep -qx "pocket-ui-info/rocknix-licenses/LICENSE.md" "$W/lists/fat" && grep -qx "pocket-ui-info/rocknix-licenses/licenses/GPL-2.0-only.txt" "$W/lists/fat"'
for f in KERNEL KERNEL.md5 SYSTEM.md5 dtb.img extlinux/extlinux.conf mount-storage.sh post-flash.sh games-first-start.sh \
  pocket-ui-info/README.txt pocket-ui-info/pocket-ui-os.txt boot.scr extlinux/extlinux.conf.r36s extlinux/extlinux.conf.g350 \
  extlinux/extlinux.conf.rgb20s; do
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
check "SYSTEM lists its files ($(wc -l <"$W/lists/system") entries)" '[ "$(wc -l <"$W/lists/system")" -gt 50000 ]'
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
if [ "$FAMILY" = H700 ] || [ "$FAMILY" = RK3566 ] || [ "$FAMILY" = RK3566A ] || [ "$FAMILY" = RK3326 ] || [ "$FAMILY" = RK3576 ]; then
[ "$FAMILY" != H700 ] || check "the kernel command line does not turn SSH on (no ssh word)" '! grep -Eq "^ *APPEND .* ssh( |$)" "$W/fat/extlinux/extlinux.conf"'
check "the only BIOS files in SYSTEM are DraStic's open replacement pair (BSD, drastic_bios_arm7/arm9.bin)" \
  '[ "$(grep -i "bios.*\\.bin$" "$W/lists/system" | sort | tr "\n" " ")" = "usr/config/drastic/system/drastic_bios_arm7.bin usr/config/drastic/system/drastic_bios_arm9.bin " ]'
elif [ "$FAMILY" = SM4450 ]; then
check "the only BIOS in SM4450 SYSTEM is ReGBA's open replacement" \
  '[ "$(grep -i "bios.*\\.bin$" "$W/lists/system" | sort | tr "\n" " ")" = "usr/config/nanoboyadvance/bios/gba_bios.bin " ] && [ "$(syscat usr/config/nanoboyadvance/bios/gba_bios.bin | md5sum | cut -d" " -f1)" = "$REGBA_BIOS_MD5" ]'
check "no OpenABL payload in SM4450 SYSTEM" '! grep -Eq "abl_signed|rocknix_abl|bootloader/openabl" "$W/lists/system"'
else
check "the only BIOS files in SYSTEM are DraStic's open pair and ReGBA's open GBA BIOS (GPL, md5 $REGBA_BIOS_MD5)" \
  '[ "$(grep -i "bios.*\\.bin$" "$W/lists/system" | sort | tr "\n" " ")" = "usr/config/drastic/system/drastic_bios_arm7.bin usr/config/drastic/system/drastic_bios_arm9.bin usr/config/nanoboyadvance/bios/gba_bios.bin " ] && [ "$(syscat usr/config/nanoboyadvance/bios/gba_bios.bin | md5sum | cut -d" " -f1)" = "$REGBA_BIOS_MD5" ]'
# ROCKNIX's update.sh runs updateabl, which flashes the ABL from this folder: without the file it cannot (exit 1, "ABL update not found").
check "no ABL anywhere in SYSTEM: nothing on this card can flash the handheld's bootloader" '! grep -q "abl_signed\|rocknix_abl\|openabl" "$W/lists/system"'
fi
if [ "$FAMILY" != SM4450 ]; then
check "DraStic is there unchanged with its permission texts (usr/config/drastic: drastic, LICENSE.pdf)" \
  'grep -qx "usr/config/drastic/drastic" "$W/lists/system" && grep -qx "usr/config/drastic/LICENSE.pdf" "$W/lists/system"'
check "ROCKNIX's licenses/DRASTIC.pdf is on the card" '[ -n "$(mdir -b -i "$FAT" ::/pocket-ui-info/rocknix-licenses/licenses 2>/dev/null | grep DRASTIC.pdf)" ]'
fi
if [ "$FAMILY" = RK3566A ]; then
check "libmali EULA (LES-PRE-20769) is in SYSTEM and on the card" \
  'grep -qx "usr/share/licenses/libmali/END_USER_LICENCE_AGREEMENT.txt" "$W/lists/system" && [ -n "$(mdir -b -i "$FAT" ::/pocket-ui-info/rocknix-licenses/licenses 2>/dev/null | grep LicenseRef-ARM-Mali-EULA.txt)" ]'
fi
FW=usr/lib/kernel-overlays/base/lib/firmware
unsquashfs -lln "$W/SYSTEM" "$FW" 2>/dev/null | grep '^-' | sed -n "s#^.* squashfs-root/$FW/##p" | sort >"$W/lists/firmware"
check "every firmware file in SYSTEM ($(wc -l <"$W/lists/firmware")) is listed with its terms in $FWL/README.txt" \
  '( while read -r f; do grep -q " $f\\( \\|\$\\)" /repo/deploy/image/$FWL/README.txt || { echo "     not listed: $f"; exit 1; }; done <"$W/lists/firmware" )'
if [ $GAMES = 1 ]; then
  # The GAMES drive's first start (deploy/image/games-first-start.sh) replaces this file for one boot and goes back to it.
  check "SYSTEM has ROCKNIX's fs-resize, its service, and what the first start and the drive's mount run" \
    'for p in usr/lib/rocknix/fs-resize usr/lib/systemd/system/fs-resize.service usr/lib/systemd/system/rocknix-automount.service usr/bin/automount usr/config/system-dirs.conf usr/sbin/parted usr/sbin/partprobe usr/sbin/mkfs.exfat usr/sbin/fsck.exfat usr/sbin/e2fsck usr/sbin/resize2fs usr/sbin/tune2fs usr/sbin/blkid usr/bin/timeout; do grep -q "^$p\\( \\|\$\\)" "$W/lists/system" || { echo "     not in SYSTEM: $p"; exit 1; }; done'
  syscat usr/bin/automount >"$W/lists/automount"
  check "ROCKNIX's automount takes an unmounted partition of a card over 8 GB, highest device first (a second card wins over GAMES)" \
    'grep -qF "\${SIZE} <= 8388608" "$W/lists/automount" && grep -qF "sort -r" "$W/lists/automount" && grep -qF "/fat/" "$W/lists/automount"'
fi
# What the first-start simulation below needs from SYSTEM (scripts/image/first-boot-sim.sh takes a folder), before SYSTEM goes.
rm -rf "$W/first-boot-system"
unsquashfs -q -f -d "$W/first-boot-system" "$W/SYSTEM" usr/bin/automount usr/config/system-dirs.conf \
  usr/lib/systemd/system/rocknix-automount.service etc/os-release usr/lib/os-release usr/lib/tmpfiles.d >/dev/null 2>&1
rm -f "$W/SYSTEM"

echo "== boot files"
# check_tree_firmware TREE [none-ok]: none-ok for a tree that asks for no firmware at all (the R36S's: no Wi-Fi, no Bluetooth).
check_tree_firmware() {
  dtc -q -I dtb -O dts "$1" 2>/dev/null | python3 -I /repo/scripts/image/tree-firmware.py | sed '/^$/d' >"$W/lists/tree-firmware"
  pu_none_ok=${2:-} pu_tree=$1
  check "every firmware the tree asks for ($(wc -l <"$W/lists/tree-firmware") files) is in SYSTEM" \
    '{ [ -s "$W/lists/tree-firmware" ] || { [ "$pu_none_ok" = none-ok ] && fdtget -t s "$pu_tree" / model >/dev/null 2>&1; }; } && ( while read -r f; do grep -qx "usr/lib/kernel-overlays/base/lib/firmware/$f" "$W/lists/system" || { echo "     missing: $f"; exit 1; }; done <"$W/lists/tree-firmware" )'
}
boot_sm4450() {
  mkdir -p "$W/fat/dtbs" "$W/fat/loader/entries"
  mcopy -n -i "$FAT" ::/loader/entries/rocknix.conf "$W/fat/loader/entries/rocknix.conf" 2>/dev/null
  bls="$W/fat/loader/entries/rocknix.conf"
  check "KERNEL has the ARM64 EFI-stub header" '[ "$(od -An -tx1 -N2 "$W/fat/KERNEL" | tr -d "[:space:]")" = 4d5a ] && [ "$(od -An -tx1 -j56 -N4 "$W/fat/KERNEL" | tr -d "[:space:]")" = 41524d64 ]'
  # Every Classic tree of pins.sh SM4450_TREES: OpenABL starts whichever the device model names, so each must be safe.
  echo "$SM4450_TREES" | while read -r t want m; do [ -n "$t" ] && echo "$t $want $m"; done >"$W/lists/sm4450-trees"
  # A shortened pin list must not shrink the check with it: the three Classic trees of 20261101, each once.
  check "dtbs/ holds the three Classic trees (Classic, Rev Q, 6 Rev Q)" '[ "$(awk "{ print \$1 }" "$W/lists/sm4450-trees" | sort -u | tr "\n" " ")" = "sm4450-retroid-pocket-classic sm4450-retroid-pocket-classic-6-revq sm4450-retroid-pocket-classic-revq " ] && [ "$(grep -c "^dtbs/..*\.dtb\$" "$W/lists/fat")" = 3 ]'
  while read -r t want m; do
    mcopy -n -i "$FAT" "::/dtbs/$t.dtb" "$W/fat/dtbs/$t.dtb" 2>/dev/null
    tree="$W/fat/dtbs/$t.dtb" DT_MODEL=$(echo "$m" | tr _ ' ') DTB_MD5_WANT=$want
    check "$t: the pinned November tree ($DT_MODEL)" '[ "$(md5 "$tree")" = "$DTB_MD5_WANT" ] && [ "$(fdtget -t s "$tree" / model)" = "$DT_MODEL" ]'
    check "$t: internal eMMC is disabled; removable SD is enabled" '[ "$(fdtget -t s "$tree" /soc@0/mmc@7c4000 status)" = disabled ] && [ "$(fdtget -t s "$tree" /soc@0/mmc@8804000 status)" = okay ]'
    check_tree_firmware "$tree"
  done <"$W/lists/sm4450-trees"
  DT_MODEL=$(echo "$FAM_MODELS" | awk -v m="$MODEL" '$1 == m { print $4 }' | tr _ ' ')
  check "BLS is the pinned November entry for /KERNEL and the card labels" '[ "$(md5 "$bls")" = "$SM4450_BLS_MD5" ] && grep -Eq "^linux +/KERNEL$" "$bls" && grep -Eq "^options +boot=LABEL=ROCKNIX disk=LABEL=STORAGE " "$bls" && ! grep -Eq "( |^)ssh( |$)" "$bls"'
  check "no OpenABL payload, GRUB or added boot helper on FAT" '! grep -Eq "^(openabl|rocknix_abl|EFI|boot)/" "$W/lists/fat"'
}
boot_sm8550() {
  # ROCKNIX's ABL starts KERNEL, an Android boot image: the words after boot= are its kernel command line.
  head -c 2048 "$W/fat/KERNEL" | tr -d '\000' | grep -a -o 'boot=LABEL[ -~]*' >"$W/lists/cmdline"
  check "KERNEL is an Android boot image: boot=LABEL=ROCKNIX disk=LABEL=STORAGE" '[ "$(head -c 8 "$W/fat/KERNEL")" = "ANDROID!" ] && grep -q "^boot=LABEL=ROCKNIX disk=LABEL=STORAGE " "$W/lists/cmdline"'
  check "the kernel command line does not turn SSH on (no ssh word)" '! grep -Eq "( |^)ssh( |$)" "$W/lists/cmdline"'
  if [ $EFI = 1 ]; then
    check "no rocknix_abl/ (nothing on the card flashes the handheld)" '! grep -q "^rocknix_abl/" "$W/lists/fat"'
    boot_sm8550_efi
  else
    check "no GRUB, no EFI folder, no boot/ folder, no rocknix_abl/ (nothing on the card flashes or boots but KERNEL)" '! grep -Eq "^(EFI|boot|rocknix_abl)/" "$W/lists/fat"'
  fi
  check "KERNEL holds the tree of the $DT_MODEL" 'python3 -I /repo/scripts/make-test-bootimg.py "$W/fat/KERNEL" "$W/lists/boot.img" "$DT_MODEL" >/dev/null 2>&1 && [ "$(fdtget -t s "$W/lists/boot.img.orig.dtb" / model)" = "$DT_MODEL" ]'
  check_tree_firmware "$W/lists/boot.img.orig.dtb"
  rm -f "$W/lists/boot.img"*
}
boot_h700() {
X=$W/fat/extlinux/extlinux.conf
# ROCKNIX's U-Boot reads extlinux/extlinux.conf: kernel /KERNEL, tree /dtb.img. It is ROCKNIX's file, unchanged.
check "extlinux.conf: LINUX /KERNEL, FDT /dtb.img, boot=LABEL=ROCKNIX disk=LABEL=STORAGE" \
  'grep -qx "  LINUX /KERNEL" "$X" && grep -qx "  FDT /dtb.img" "$X" && grep -Eq "^  APPEND boot=LABEL=ROCKNIX disk=LABEL=STORAGE " "$X"'
[ $DDR3 = 0 ] || check "extlinux.conf is the DDR3 image's (md5 $H700_DDR3_EXTLINUX_MD5, with its FDTOVERLAYS line)" \
  '[ "$(md5 "$X")" = "$H700_DDR3_EXTLINUX_MD5" ] && grep -qx "  FDTOVERLAYS /overlays/sun50i-h700-anbernic-rg35xx-2024-ddr3.dtbo" "$X"'
[ $DDR3 = 1 ] || check "extlinux.conf has no FDTOVERLAYS line (DDR4)" '! grep -q FDTOVERLAYS "$X"'
check "no GRUB, no EFI folder, no boot/ folder (ROCKNIX's U-Boot boots it)" '! grep -Eq "^(EFI|boot)/" "$W/lists/fat"'
check "dtb.img is device_trees/$DTB_NAME.dtb (md5 $DTB_MD5_WANT)" '[ "$(md5 "$W/fat/dtb.img")" = "$DTB_MD5_WANT" ]'
mcopy -n -i "$FAT" "::/device_trees/$DTB_NAME.dtb" "$W/fat/tree.dtb" 2>/dev/null
check "dtb.img is byte for byte that tree on the card" 'same "$W/fat/dtb.img" "$W/fat/tree.dtb"'
check "dtb model is $DT_MODEL" '[ "$(fdtget -t s "$W/fat/dtb.img" / model)" = "$DT_MODEL" ]'
check "dtb.img is a device tree ROCKNIX ships and this model's only: no other model's dtb.img would match" \
  '[ "$(for d in $(mdir -b -i "$FAT" ::/device_trees | sed "s#.*/##"); do mcopy -n -i "$FAT" "::/device_trees/$d" - | cmp -s - "$W/fat/dtb.img" && echo "$d"; done)" = "$DTB_NAME.dtb" ]'
}
boot_rk3566() {
X=$W/fat/extlinux/extlinux.conf
if [ $GENERIC = 1 ]; then
# The Generic card: the Generic image's extlinux.conf as it is. Its U-Boot finds the handheld by an ADC value and sets fdtfile;
# FDTDIR makes extlinux take that tree from device_trees/.
check "extlinux.conf is the Generic image's, unchanged (md5 $RK3566_GENERIC_EXTLINUX_MD5): LINUX /KERNEL, FDTDIR /device_trees, no FDT line" \
  '[ "$(md5 "$X")" = "$RK3566_GENERIC_EXTLINUX_MD5" ] && grep -qx "  LINUX /KERNEL" "$X" && grep -qx "  FDTDIR /device_trees" "$X" && ! grep -q "^ *FDT " "$X"'
check "the kernel command line does not turn SSH on (no ssh word)" '! grep -Eq "^ *APPEND .* ssh( |$)" "$X"'
check "no GRUB, no EFI folder, no boot/ folder, no dtb.img (ROCKNIX's U-Boot boots it)" '! grep -Eq "^(EFI|boot)/|^dtb\.img$" "$W/lists/fat"'
while read -r t m n; do
  [ -n "$t" ] || continue
  mcopy -n -i "$FAT" "::/device_trees/$t.dtb" "$W/fat/tree.dtb" 2>/dev/null
  check "device_trees/$t.dtb is ROCKNIX's (md5 $m), model $(echo "$n" | tr _ ' ') as pocket-ui's profile" \
    '[ "$(md5 "$W/fat/tree.dtb")" = "$m" ] && [ "$(fdtget -t s "$W/fat/tree.dtb" / model)" = "$(echo "$n" | tr _ " ")" ]'
done <<TREES
$RK3566_GENERIC_TREES
TREES
return
fi
# ROCKNIX/AURKNIX U-Boot reads extlinux/extlinux.conf. Ours has one line changed: the FDT names this model's tree;
# on the X55's card (pins.sh is_default_fdt) ROCKNIX's as it is, since that line already names the X55's tree.
# RK3566A (AURKNIX) boots by the FAT's serial and STORAGE's UUID (pins-rk3566a.sh RK3566A_APPEND), both kept by the build.
APPEND=${FAM_APPEND:-boot=LABEL=ROCKNIX disk=LABEL=STORAGE}
check "extlinux.conf: LINUX /KERNEL, FDT /device_trees/$DTB_NAME.dtb, $APPEND" \
  'grep -qx "  LINUX /KERNEL" "$X" && grep -qx "  FDT /device_trees/$DTB_NAME.dtb" "$X" && grep -Eq "^  APPEND $APPEND " "$X"'
if [ -n "${FAM_APPEND:-}" ]; then
  check "the FAT's serial is the one extlinux.conf boots (boot=UUID=)" \
    '[ "$(mlabel -i "$FAT" -s :: >/dev/null 2>&1; minfo -i "$FAT" :: 2>/dev/null | sed -n "s/^ *serial number: *//p" | tr a-f A-F | sed "s/^\(....\)\(....\)$/\1-\2/")" = "$(echo "$FAM_APPEND" | sed -n "s/.*boot=UUID=\([^ ]*\).*/\1/p" | tr a-f A-F)" ]'
fi
if is_default_fdt "$FAMILY" "$MODEL"; then
check "extlinux.conf is the base's, unchanged (md5 $FAM_EXTLINUX_MD5, FDT $FAM_DEFAULT_FDT)" \
  '[ "$(md5 "$X")" = "$FAM_EXTLINUX_MD5" ] && [ "/device_trees/$DTB_NAME.dtb" = "$FAM_DEFAULT_FDT" ]'
else
check "extlinux.conf is the base's with only that line changed (back from $FAM_DEFAULT_FDT)" \
  '[ "$(sed "s#^  FDT /device_trees/$DTB_NAME.dtb\$#  FDT $FAM_DEFAULT_FDT#" "$X" | md5sum | cut -d" " -f1)" = "$FAM_EXTLINUX_MD5" ]'
fi
check "the kernel command line does not turn SSH on (no ssh word)" '! grep -Eq "^ *APPEND .* ssh( |$)" "$X"'
check "no GRUB, no EFI folder, no boot/ folder, no dtb.img (ROCKNIX's U-Boot boots it)" '! grep -Eq "^(EFI|boot)/|^dtb\.img$" "$W/lists/fat"'
mcopy -n -i "$FAT" "::/device_trees/$DTB_NAME.dtb" "$W/fat/tree.dtb" 2>/dev/null
# The model compared without letter case: the X55's tree says "Powkiddy x55" (the installers' lists hold that exact string).
check "device_trees/$DTB_NAME.dtb is ROCKNIX's (md5 $DTB_MD5_WANT), model $DT_MODEL" \
  '[ "$(md5 "$W/fat/tree.dtb")" = "$DTB_MD5_WANT" ] && [ "$(fdtget -t s "$W/fat/tree.dtb" / model | tr A-Z a-z)" = "$(echo "$DT_MODEL" | tr A-Z a-z)" ]'
}
boot_rk3576() {
X=$W/fat/extlinux/extlinux.conf
# ROCKNIX's U-Boot reads extlinux/extlinux.conf, which already names the RG Vita Pro's tree, the only one in device_trees/:
# the card keeps it byte for byte (pins.sh is_default_fdt).
check "extlinux.conf is ROCKNIX's, unchanged (md5 $RK3576_EXTLINUX_MD5): LINUX /KERNEL, FDT $RK3576_DEFAULT_FDT, boot=LABEL=ROCKNIX disk=LABEL=STORAGE" \
  '[ "$(md5 "$X")" = "$RK3576_EXTLINUX_MD5" ] && grep -qx "  LINUX /KERNEL" "$X" && grep -qx "  FDT /device_trees/$DTB_NAME.dtb" "$X" && [ "/device_trees/$DTB_NAME.dtb" = "$RK3576_DEFAULT_FDT" ] && grep -Eq "^  APPEND boot=LABEL=ROCKNIX disk=LABEL=STORAGE " "$X"'
check "the kernel command line does not turn SSH on (no ssh word)" '! grep -Eq "^ *APPEND .* ssh( |$)" "$X"'
check "no GRUB, no EFI folder, no boot/ folder, no dtb.img, no overlays (ROCKNIX's U-Boot boots it)" '! grep -Eq "^(EFI|boot|overlays)/|^dtb\.img$" "$W/lists/fat"'
check "device_trees/ holds the RG Vita Pro's tree only" '[ "$(grep "^device_trees/." "$W/lists/fat")" = "device_trees/$DTB_NAME.dtb" ]'
mcopy -n -i "$FAT" "::/device_trees/$DTB_NAME.dtb" "$W/fat/tree.dtb" 2>/dev/null
check "device_trees/$DTB_NAME.dtb is ROCKNIX's (md5 $DTB_MD5_WANT), model $DT_MODEL, compatible anbernic,rg-vita-pro (pocket-ui's profile)" \
  '[ "$(md5 "$W/fat/tree.dtb")" = "$DTB_MD5_WANT" ] && [ "$(fdtget -t s "$W/fat/tree.dtb" / model)" = "$DT_MODEL" ] && fdtget -t s "$W/fat/tree.dtb" / compatible | grep -qw "anbernic,rg-vita-pro"'
check_tree_firmware "$W/fat/tree.dtb" none-ok
}
boot_rk3326() {
X=$W/fat/extlinux/extlinux.conf
# ROCKNIX's legacy U-Boot runs boot.scr (no R36S branch), then extlinux.conf. Ours is ROCKNIX's with its "# FDT" comment made into
# the model's FDT line, which is what ROCKNIX's own extlinux.conf.r36s says. A "b" card: image b's U-Boot runs image b's boot.scr.
if [ $IMAGEB = 1 ]; then
  check "boot.scr is image b's (md5 $RK3326_B_BOOTSCR_MD5)" '[ "$(md5 "$W/fat/boot.scr")" = "$RK3326_B_BOOTSCR_MD5" ]'
else
  check "boot.scr is ROCKNIX's (md5 $RK3326_BOOTSCR_MD5)" '[ "$(md5 "$W/fat/boot.scr")" = "$RK3326_BOOTSCR_MD5" ]'
fi
check "extlinux.conf: LINUX /KERNEL, FDT /$DTB_NAME.dtb (no space after it), FDTOVERLAYS /overlays/mipi-panel.dtbo, ROCKNIX's APPEND" \
  'grep -qx "  LINUX /KERNEL" "$X" && [ "$(grep -c "^ *FDT " "$X")" = 1 ] && grep -qx "  FDT /$DTB_NAME.dtb" "$X" && grep -qx "  FDTOVERLAYS /overlays/mipi-panel.dtbo" "$X" && grep -Eq "^  APPEND boot=\\\$\{partition_boot\} disk=\\\$\{partition_storage\} " "$X"'
check "extlinux.conf is ROCKNIX's with only that line changed (back to \"$RK3326_FDT_COMMENT\")" \
  '[ "$(awk -v n="  FDT /$DTB_NAME.dtb" -v c="$RK3326_FDT_COMMENT" "\$0 == n { print c; next } { print }" "$X" | md5sum | cut -d" " -f1)" = "$RK3326_EXTLINUX_MD5" ]'
# ROCKNIX's own choice for the tree: its extlinux.conf.<dev> where it makes one (R36S, G350, RGB20S: no boot.scr branch), else the
# tree image b's boot.scr picks (EE clone, RGB10X).
XDEV=$W/fat/extlinux/extlinux.conf.${DTB_NAME##*-}
if [ -f "$XDEV" ]; then
  check "that FDT line is the one in ROCKNIX's extlinux.conf.${DTB_NAME##*-}" 'grep -qx "  FDT /$DTB_NAME.dtb" "$XDEV"'
else
  check "that tree is one boot.scr itself picks ($DTB_NAME.dtb)" 'grep -aq "setenv fdtfile \"$DTB_NAME.dtb\"" "$W/fat/boot.scr"'
fi
check "the kernel command line does not turn SSH on (no ssh word)" '! grep -Eq "^ *APPEND .* ssh( |$)" "$X"'
check "no GRUB, no EFI folder, no boot/ folder, no dtb.img, no overlays/mipi-panel.dtbo (the 2023 screen needs none)" \
  '! grep -Eq "^(EFI|boot)/|^dtb\.img$|^overlays/mipi-panel\.dtbo$" "$W/lists/fat"'
mcopy -n -i "$FAT" "::/$DTB_NAME.dtb" "$W/fat/tree.dtb" 2>/dev/null
# The pad: ROCKNIX's rocknix-singleadc-joypad, as on the R36S (FN as BTN_MODE); the RG351V/M trees have none (pins-rk3326.sh).
check "$DTB_NAME.dtb is ROCKNIX's (md5 $DTB_MD5_WANT), model $DT_MODEL, with ROCKNIX's ADC pad (rocknix-singleadc-joypad)" \
  '[ "$(md5 "$W/fat/tree.dtb")" = "$DTB_MD5_WANT" ] && [ "$(fdtget -t s "$W/fat/tree.dtb" / model)" = "$DT_MODEL" ] && dtc -q -I dtb -O dts "$W/fat/tree.dtb" 2>/dev/null | grep -q "compatible = \"rocknix-singleadc-joypad\""'
check_tree_firmware "$W/fat/tree.dtb" none-ok
if [ $R36S = 0 ]; then
  check "no r36s-panels/ (the R36S's screen files) on this card" '! grep -q "^r36s-panels/" "$W/lists/fat"'
  return 0
fi
mkdir -p "$W/fat/r36s-panels"
while read -r p want; do
  [ -n "$p" ] || continue
  mcopy -n -i "$FAT" "::/r36s-panels/$p.dtbo" "$W/fat/r36s-panels/$p.dtbo" 2>/dev/null
  check "r36s-panels/$p.dtbo is the pinned overlay and applies to the R36S tree" \
    '[ "$(sha256sum "$W/fat/r36s-panels/$p.dtbo" | cut -d" " -f1)" = "$want" ] && fdtoverlay -i "$W/fat/tree.dtb" -o "$W/lists/applied.dtb" "$W/fat/r36s-panels/$p.dtbo" 2>/dev/null'
done <<PANELS
$RK3326_PANELS
PANELS
rm -f "$W/lists/applied.dtb"
mcopy -n -i "$FAT" ::/r36s-panels/README.txt "$W/fat/r36s-panels/README.txt" 2>/dev/null
check "r36s-panels/README.txt is deploy/image/r36s-panels-README.txt: copy one to overlays/mipi-panel.dtbo, delete it to go back" \
  'same "$W/fat/r36s-panels/README.txt" /repo/deploy/image/r36s-panels-README.txt && grep -q "mipi-panel.dtbo" "$W/fat/r36s-panels/README.txt" && grep -q "delete overlays/mipi-panel.dtbo" "$W/fat/r36s-panels/README.txt"'
}
# The SM8550 Retroids' second way in (deploy/sd-efi-sm8550/): GRUB and the BLS entry start the Image unpacked from KERNEL with
# the model's tree, internal UFS off, and KERNEL's own command line.
boot_sm8550_efi() {
  for f in EFI/BOOT/BOOTAA64.EFI boot/grub/grub.cfg boot/grub/grub-efi-arm64-bin.version boot/pocket/Image \
    boot/pocket/KERNEL.source.md5 "boot/pocket/$EFI_DTB_FILE" loader/entries/pocket-ui.conf; do
    mkdir -p "$W/fat/$(dirname "$f")"
    mcopy -n -i "$FAT" "::/$f" "$W/fat/$f" 2>/dev/null
  done
  G=$W/fat/boot/grub/grub.cfg
  B=$W/fat/loader/entries/pocket-ui.conf
  T=$W/fat/boot/pocket/$EFI_DTB_FILE
  sm8550_efi_card_text </repo/deploy/sd-efi-sm8550/grub.cfg >"$W/lists/grub.expected"
  sm8550_efi_card_text </repo/deploy/sd-efi-sm8550/loader/entries/pocket-ui.conf >"$W/lists/bls.expected"
  check "grub.cfg is deploy/sd-efi-sm8550/grub.cfg with this model's name and tree ($EFI_DTB_FILE)" 'same "$G" "$W/lists/grub.expected" && [ "$(grep -c "^ *devicetree /boot/pocket/$EFI_DTB_FILE$" "$G")" = 1 ]'
  # Read on its own, not against the template: 0.6.0's grub.cfg on the Pocket 5 and Flip 2 matched theirs and named the Mini V2.
  check "grub.cfg's comments name this card's model ($EFI_MODEL_NAME) and tree, and no other model (card-texts.sh)" \
    'grub_names_card "$G" "$EFI_MODEL_NAME" "$EFI_DTB_FILE" && card_names_no_other "$G" "$FAMILY" "$MODEL"'
  check "grub.cfg finds the FAT partition by label ROCKNIX and loads /boot/pocket/Image" 'grep -Eq "^ *search .*--label ROCKNIX$" "$G" && grep -Eq "^ *linux /boot/pocket/Image boot=LABEL=ROCKNIX disk=LABEL=STORAGE " "$G"'
  sed -n 's/^ *linux \/boot\/pocket\/Image //p' "$G" >"$W/lists/grub-cmdline"
  check "GRUB passes every word of KERNEL's own command line (ROCKNIX's SM8550 settings)" \
    '( for w in $(cat "$W/lists/cmdline"); do case " $(cat "$W/lists/grub-cmdline") " in *" $w "*) ;; *) echo "     missing: $w"; exit 1 ;; esac; done )'
  check "GRUB's command line does not turn SSH on (no ssh word)" '! grep -Eq "( |^)ssh( |$)" "$W/lists/grub-cmdline"'
  check "grub.cfg prints nothing (no echo) and leaves fbcon alone" 'grub_cfg_quiet_clean "$G"'
  check "boot-quiet.sh (deploy/grub-quiet.sh) finds this grub.cfg already quiet" 'grub_cfg_quiet_for_boot_quiet "$G" /repo/deploy/grub-quiet.sh'
  check "loader/entries/pocket-ui.conf is the template with this model's tree" 'same "$B" "$W/lists/bls.expected"'
  check "the BLS entry starts what grub.cfg starts (kernel, $EFI_DTB_FILE, command line), no initrd" 'bls_matches_grub "$B" "$G"'
  check "boot/pocket/Image is the kernel inside KERNEL, unpacked (md5 $SM8550_IMAGE_MD5), an arm64 EFI-stub Image" \
    '[ "$(md5 "$W/fat/boot/pocket/Image")" = "$SM8550_IMAGE_MD5" ] && [ "$(od -An -tx1 -N2 "$W/fat/boot/pocket/Image" | tr -d "[:space:]")" = 4d5a ] && [ "$(od -An -tx1 -j56 -N4 "$W/fat/boot/pocket/Image" | tr -d "[:space:]")" = 41524d64 ]'
  check "boot/pocket/KERNEL.source.md5 names this KERNEL" '[ "$(cat "$W/fat/boot/pocket/KERNEL.source.md5")" = "$(md5 "$W/fat/KERNEL")" ]'
  python3 -I /repo/scripts/make-test-bootimg.py "$W/fat/KERNEL" "$W/lists/efi.img" "$EFI_MODEL_NAME" >/dev/null 2>&1
  cp "$W/lists/efi.img.orig.dtb" "$W/lists/efi-back.dtb" 2>/dev/null
  for n in $SM8550_UFS_NODES; do fdtput -t s "$W/lists/efi-back.dtb" "$n" status disabled 2>/dev/null; done
  check "$EFI_DTB_FILE is the $EFI_MODEL_NAME's tree from KERNEL (md5 $EFI_DTB_MD5), only the UFS statuses changed" \
    '[ "$(md5 "$T")" = "$EFI_DTB_MD5" ] && same "$T" "$W/lists/efi-back.dtb" && [ "$(fdtget -t s "$T" / model)" = "$EFI_MODEL_NAME" ]'
  check "internal UFS disabled in $EFI_DTB_FILE ($SM8550_UFS_NODES); the SD slot (mmc@8804000) on" \
    '( for n in $SM8550_UFS_NODES; do [ "$(fdtget -t s "$T" "$n" status)" = disabled ] || exit 1; done ) && [ "$(fdtget -t s "$T" /soc@0/mmc@8804000 status)" = okay ]'
  check_tree_firmware "$T"
  check "GRUB is an arm64 EFI application" 'file -b "$W/fat/EFI/BOOT/BOOTAA64.EFI" | grep -q "EFI application.*Aarch64"'
  # Built from the pinned packages (pins.sh GRUB_DEB_*), so a difference is a failure, not a warning (22.11.2026: Debian's newest,
  # 2.12-9+deb13u4, gave another file and the release refused the cards).
  check "GRUB is byte for byte the one on the author's device (md5 $GRUB_EFI_MD5_DEVICE, Debian $GRUB_DEB_VERSION)" '[ "$(md5 "$W/fat/EFI/BOOT/BOOTAA64.EFI")" = "$GRUB_EFI_MD5_DEVICE" ]'
  check "GRUB version recorded: $(cat "$W/fat/boot/grub/grub-efi-arm64-bin.version" 2>/dev/null)" 'grep -qx "grub-efi-arm64-bin $GRUB_DEB_VERSION (source grub2 $GRUB_DEB_VERSION)" "$W/fat/boot/grub/grub-efi-arm64-bin.version"'
  rm -f "$W/lists/efi.img"* "$W/lists/efi-back.dtb"
}
case $FAMILY in H700) boot_h700 ;; SM8550) boot_sm8550 ;; SM4450) boot_sm4450 ;; RK3566 | RK3566A) boot_rk3566 ;; RK3326) boot_rk3326 ;; RK3576) boot_rk3576 ;; esac
check "KERNEL.md5 is KERNEL's" '[ "$(cut -d" " -f1 "$W/fat/KERNEL.md5")" = "$(md5 "$W/fat/KERNEL")" ]'
if [ "$FAMILY" = RK3566A ]; then
  check "initramfs hook mount-storage.sh is deploy/image/mount-storage-rk3566a.sh" 'same "$W/fat/mount-storage.sh" /repo/deploy/image/mount-storage-rk3566a.sh'
else
  check "initramfs hook mount-storage.sh is deploy/image/mount-storage.sh" 'same "$W/fat/mount-storage.sh" /repo/deploy/image/mount-storage.sh'
fi
check "initramfs hook post-flash.sh is deploy/image/post-flash.sh" 'same "$W/fat/post-flash.sh" /repo/deploy/image/post-flash.sh'
check "early picture: a line in cards.txt for this card ($(early_splash_key "$FAMILY" "$ES_MODEL" 2>/dev/null))" '[ -s "$W/lists/early" ]'
check "early picture: its files are the repository's (the pinned program, the card's art)" 'early_same'
if [ $GAMES = 1 ]; then
  check "first start's games-first-start.sh is deploy/image/games-first-start.sh, a shell script" \
    'same "$W/fat/games-first-start.sh" /repo/deploy/image/games-first-start.sh && [ "$(head -c 9 "$W/fat/games-first-start.sh")" = "#!/bin/sh" ]'
else
  check "ROCKNIX's own first start: no games-first-start.sh on the card" '! grep -qx games-first-start.sh "$W/lists/fat"'
fi
check "pocket-ui-info/pocket-ui-os.txt: $POCKET_OS_NAME $VERSION, for Settings > About" \
  '[ "$(cat "$W/fat/pocket-ui-info/pocket-ui-os.txt")" = "$(printf "NAME=%s\nVERSION=%s" "$POCKET_OS_NAME" "$VERSION")" ]'

echo "== notes on the card (pocket-ui-info/README.txt)"
R=$W/fat/pocket-ui-info/README.txt
if [ $GENERIC = 1 ]; then
check "names the handhelds it is for, and that U-Boot picks the tree" 'grep -q "for the $DT_MODEL: SD card image" "$R" && grep -q "RG353M, RG353P, RG353PS, RG353V, RG353VS, RG503, RG ARC-D and RG ARC-S," "$R" && grep -q "Powkiddy RGB30, RGB20 Pro, RGB10 Max 3 and RK2023" "$R" && grep -q "picks its device tree by itself" "$R"'
check "clearly labels the card Experimental or a test image" 'image_test_warning "$R"'
check "says the RG353M/P/V and RG ARC-D start it only with Android wiped from the eMMC, and that the card never writes there" \
  'grep -q "RG353M, RG353P, RG353V and RG ARC-D: these have Android" "$R" && grep -q "only once Android has been wiped" "$R" && grep -q "never writes to the internal memory" "$R"'
check "says where HOME is: the F key on the Anbernics, the right stick on the Powkiddys" 'grep -q "F key on the Anbernics" "$R" && grep -q "right stick on the Powkiddy handhelds" "$R"'
check "says nothing of the RG DS Plus's charging or of two screens" '! grep -q "3539" "$R" && ! grep -q "lower screen" "$R"'
check "says the firmware not traced and the Mali driver's terms are open" 'grep -q "not traced" "$R" && grep -q "Mali" "$R"'
elif [ "$FAMILY" = RK3566 ] && is_default_fdt RK3566 "$MODEL"; then
check "names the model: $DT_MODEL, and that extlinux.conf names its tree device_trees/$DTB_NAME.dtb unchanged" 'grep -q "for the $DT_MODEL: SD card image" "$R" && grep -q "device_trees/$DTB_NAME.dtb" "$R" && grep -q "already names the" "$R" && grep -q "ROCKNIX.s, unchanged (FDT /device_trees/$DTB_NAME.dtb)" "$R"'
check "clearly labels the card Experimental or a test image, not started on the handheld yet" 'image_test_warning "$R" && grep -q "has not been started on the $DT_MODEL yet" "$R"'
check "says HOME is the right stick, and that the card never writes to the eMMC" 'grep -q "The pause menu (HOME) is a press on the right stick." "$R" && grep -q "never writes to the internal memory" "$R"'
check "says nothing of the RG DS Plus's charging or screens, nor of a changed extlinux.conf" '! grep -q "3539" "$R" && ! grep -q "upper screen" "$R" && ! grep -q "one line changed" "$R"'
check "says the firmware not traced and the Mali driver's terms are open" 'grep -q "not traced" "$R" && grep -q "Mali" "$R"'
elif [ "$FAMILY" = RK3566 ]; then
check "names the model: $DT_MODEL, and that extlinux.conf names its tree device_trees/$DTB_NAME.dtb" 'grep -q "for the $DT_MODEL: SD card image" "$R" && grep -q "device_trees/$DTB_NAME.dtb" "$R"'
check "clearly labels the card Experimental or a test image" 'image_test_warning "$R"'
check "warns about charging (ROCKNIX PR #3539): weak 5 V chargers, charge fully under the original system first" 'grep -q "3539" "$R" && grep -q "5 V" "$R" && grep -q "original system" "$R"'
check "says the firmware not traced and the Mali driver's terms are open" 'grep -q "not traced" "$R" && grep -q "Mali" "$R"'
elif [ "$FAMILY" = RK3576 ]; then
check "names the model: $DT_MODEL, and that extlinux.conf names its tree device_trees/$DTB_NAME.dtb unchanged" 'grep -q "for the $DT_MODEL: SD card image" "$R" && grep -q "device_trees/$DTB_NAME.dtb" "$R" && grep -q "ROCKNIX.s, unchanged (FDT /device_trees/$DTB_NAME.dtb)" "$R"'
check "says it is a pre-alpha test build not tried on real hardware, at your own risk, and where to report" 'grep -q "This card is a pre-alpha test build" "$R" && grep -q "been tried on real hardware yet" "$R" && grep -q "Use it at your own risk; it comes with no warranty." "$R" && grep -q "report" "$R"'
check "says Android stays on the internal memory and the card never writes there" 'grep -q "Android" "$R" && grep -q "never writes to the internal memory" "$R"'
check "says HOME opens the pause menu" 'grep -q "HOME" "$R"'
check "says the firmware not traced and the Mali driver's terms are open" 'grep -q "not traced" "$R" && grep -q "Mali" "$R"'
elif [ "$FAMILY" = RK3566A ]; then
check "names the model: $DT_MODEL, and that extlinux.conf names its tree device_trees/$DTB_NAME.dtb" 'grep -q "for the $DT_MODEL: SD card image" "$R" && grep -q "device_trees/$DTB_NAME.dtb" "$R"'
check "clearly labels the card Experimental or a test image" 'image_test_warning "$R"'
check "explains expected eMMC isolation, rk817 patch, and charging under the own system first" 'grep -q "rk817-not-save-power-en" "$R" && grep -q "does not flash" "$R" && grep -q "Charge it fully under its own" "$R" && ! grep -q "3539" "$R"'
check "says Wi-Fi is set up in AURKNIX's built-in menu and pocket-ui uses that connection" 'grep -q "Wi-Fi on this card is set up in AURKNIX'\''s built-in menu" "$R"'
for f in ${FAM_FAT_DROP:-}; do check "the base image's $f is not on the card" '! grep -qx "$f" "$W/lists/fat"'; done
check "states the audited firmware set (281 kept, 2 rtl8723ds open) and Mali LES-PRE-20769 EULA" 'grep -q "281 files" "$R" && grep -q "linux-firmware 20260110" "$R" && grep -q "not yet verified" "$R" && grep -q "LES-PRE-20769" "$R" && grep -q "LicenseRef-ARM-Mali-EULA.txt" "$R"'
elif [ "$FAMILY" = RK3326 ]; then
check "names the model: $DT_MODEL, and that extlinux.conf names its tree $DTB_NAME.dtb" 'grep -q "for the $DT_MODEL: SD card image" "$R" && grep -q "$DTB_NAME.dtb" "$R"'
check "says it is a beta and where to report" 'grep -q "This card is a beta" "$R" && grep -q "report" "$R"'
check "no Wi-Fi: says how to update from a card (the update file onto TF2 or the ROCKNIX drive, Look on the card)" 'grep -q "pocket-ui-update-<version>-rocknix.zip" "$R" && grep -q "Look on the card" "$R"'
if [ $R36S = 1 ]; then
check "black screen: points to r36s-panels/ and overlays/mipi-panel.dtbo, and to stock/ for the original card's .dtb" 'grep -q "r36s-panels" "$R" && grep -q "overlays/mipi-panel.dtbo" "$R" && grep -q "stock/" "$R"'
else
check "names no R36S screen files (r36s-panels/) and says nobody has started this card on the handheld yet" '! grep -q "r36s-panels" "$R" && grep -q "nobody has started this card" "$R"'
fi
if [ $IMAGEB = 1 ]; then
check "says the U-Boot and boot.scr come from ROCKNIX's image b, and that nothing writes the internal memory" \
  'grep -q "\"b\" image" "$R" && grep -q "never writes to the internal memory" "$R"'
fi
if [ "$DTB_NAME" = rk3326-gameconsole-eeclone ]; then
check "EE clone: ROCKNIX reads the screen from the stock card's tree (stock/ or the stock card in TF2) and starts again once" \
  'grep -q "stock/" "$R" && tr "\n" " " <"$R" | grep -q "starts again *once" && grep -q "rocknix.org/devices/unbranded/EE-clones" "$R"'
fi
check "says there is no Wi-Fi: games by a second card or the computer, no updates over the air" 'grep -q "no Wi-Fi" "$R"'
check "says the firmware not traced and the Mali driver's terms are open" 'grep -q "not traced" "$R" && grep -q "Mali" "$R"'
if [ $DEVTEST = 1 ]; then
check "the device-test notes: USB network, 169.254.170.2, SSH on with a key, not to be handed out" 'grep -q "169.254.170.2" "$R" && grep -q "DEVICE TEST" "$R" && grep -q "never hand" "$R"'
else
check "the normal card's notes say nothing of a device-test setup" '! grep -q "169.254.170.2" "$R" && ! grep -q "DEVICE TEST" "$R"'
fi
elif [ "$FAMILY" = H700 ]; then
RAMW=DDR4
[ $DDR3 = 0 ] || RAMW=DDR3
check "names the model: $DT_MODEL, $RAMW, dtb.img from device_trees/$DTB_NAME.dtb" 'grep -q "for the $DT_MODEL: SD card image" "$R" && grep -q "$RAMW" "$R" && grep -q "device_trees/$DTB_NAME.dtb" "$R"'
elif [ "$FAMILY" = SM4450 ]; then
check "names the Classic and November base" 'grep -q "for the $DT_MODEL: SD card image" "$R" && grep -q "ROCKNIX 20261101" "$R"'
check "first line requires an already installed bootloader; no flashing for this beta" 'head -1 "$R" | grep -q "Needs ROCKNIX.*bootloader (ABL) already installed.*this card does not install it"'
check "states OpenABL EFI/BLS prerequisite, the device model setting, the unsupported six-button Classic without Rev Q and no hardware test" 'grep -q "EFI/BLS" "$R" && grep -q "releases/tag/v1.2" "$R" && grep -q "Device model" "$R" && grep -q "six-button Classic without Rev Q" "$R" && grep -q "never booted or played" "$R"'
check "explains internal eMMC isolation and Android return" 'grep -q "disables internal eMMC" "$R" && grep -q "choose Android" "$R"'
elif [ $EFI = 1 ]; then
check "names the model: $DT_MODEL" 'grep -q "for the $DT_MODEL: SD card image" "$R"'
check "says which card fits which Pocket 6 layout (stick on top: -rp6; D-pad on top: -rp6-top-dpad) and the Nova's" \
  'grep -q "left stick above the D-pad takes the -rp6 card" "$R" && grep -q "D-pad on top the" "$R" && grep -q -- "-rp6-top-dpad card" "$R" && grep -q -- "Nova the -nova card" "$R"'
check "says how it starts without flashing: Volume Down, Retroid's \"UEFI\", Start; Secure Boot off" \
  'grep -q "without flashing anything" "$R" && grep -q "Hold Volume Down and press Power" "$R" && grep -q "Pick \"UEFI\"" "$R" && grep -q "Secure Boot" "$R"'
check "says it is untested that way, and the ABL and OpenABL ways still work; never flashes" \
  'grep -q "nobody has started this card that way yet" "$R" && grep -q "Set device model" "$R" && grep -q "OpenABL" "$R" && grep -q "does not flash a boot helper" "$R"'
check "scopes UFS isolation to the bundled boot entries and explains the fallback and internal ROCKNIX" \
  'grep -q "entries disable internal UFS" "$R" && grep -q "starts /KERNEL" "$R" && grep -q "install package" "$R"'
check "names the EFI system partition, GRUB and this model's tree on the card" 'grep -q "an EFI system partition: Linux shows it" "$R" && grep -q "EFI/BOOT/BOOTAA64.EFI" "$R" && grep -q "boot/pocket/$EFI_DTB_FILE" "$R" && grep -q "GNU GPL version 3 or later" "$R"'
check "going back to Android: Volume Down + Power, Android" 'grep -q "To go back to Android" "$R"'
check "says the firmware without a stated licence stays, and comes out on request" 'grep -q "states no licence" "$R" && grep -q "on request" "$R"'
else
check "names the model: $DT_MODEL" 'grep -q "for the $DT_MODEL: SD card image" "$R"'
check "says plainly what the handheld needs first: ROCKNIX's boot helper (ABL), once, from Android, and that this card doesn't do it" \
  'grep -q "needs one thing first" "$R" && grep -q "ABL" "$R" && grep -q "from Android" "$R" && grep -q "does not flash" "$R"'
check "says the Odin boot path leaves UFS enabled and an internal ROCKNIX install wins" 'grep -q "starts through /KERNEL, which leaves internal UFS enabled" "$R" && grep -q "internal storage, this card" "$R" && grep -q "install package" "$R"'
check "says the firmware without a stated licence stays, and comes out on request" 'grep -q "states no licence" "$R" && grep -q "on request" "$R"'
fi
[ "$FAMILY" = SM4450 ] || check "DraStic: closed source, unchanged like ROCKNIX, 2017 statement, not a formal licence, credit Exophase, removed on request" 'grep -q "DraStic by Exophase" "$R" && grep -q "closed-source" "$R" && grep -q "not a formal licence" "$R" && grep -q "on request" "$R"'
check "names version $VERSION" 'grep -q "pocket-ui $VERSION" "$R"'
check "names no other model of the $FAMILY family (card-texts.sh)" 'card_names_no_other "$R" "$FAMILY" "$MODEL"'
# The base's name: ROCKNIX, or AURKNIX on its RK3566A card (pins RK3566A_REPO), with both links there.
BASE_NAME=ROCKNIX
[ "$ROCKNIX_REPO" = ROCKNIX/distribution ] || BASE_NAME=AURKNIX
check "$POCKET_OS_NAME, built on $BASE_NAME, not made or endorsed by its team, with link" 'grep -q "$POCKET_OS_NAME $VERSION" "$R" && grep -q "built on $BASE_NAME" "$R" && grep -q "not made or" "$R" && grep -q "https://github.com/$ROCKNIX_REPO" "$R" && grep -q "https://github.com/ROCKNIX/distribution" "$R"'
check "source offer: ROCKNIX tag $ROCKNIX_TAG and commit" 'grep -q "tag $ROCKNIX_TAG" "$R" && grep -q "$ROCKNIX_COMMIT" "$R"'
check "artwork under CC BY-NC-SA 4.0" 'grep -q "CC BY-NC-SA 4.0" "$R"'
check "free, non-commercial distribution only" 'grep -qi "non-commercial" "$R"'
check "says: no games, no console maker's BIOS files" 'grep -q "no games and no console maker" "$R"'
check "says what was removed from SYSTEM and why (SKick, DOOM shareware)" 'grep -q "skick346.lha" "$R" && grep -q "DOOM shareware" "$R"'
if [ $GAMES = 1 ]; then
  check "says how to copy games: the GAMES drive, never format" 'grep -q "GAMES" "$R" && grep -q "never say yes" "$R"'
else
  check "says nothing of a GAMES drive, and how to copy games: file sharing, a second card, never format" '! grep -q "GAMES" "$R" && grep -q "file sharing" "$R" && grep -q "never say yes" "$R"'
fi
check "no #if lines of the notes' template left" '! grep -Eq "^#(if|else|endif)" "$R"'
[ "$FAMILY" != H700 ] || check "going back: the original card, into the first slot (TF1)" 'grep -q "original card back" "$R"'
if [ "$FAMILY" = RK3566A ]; then
  # RK3566A (Pocket 1 on AURKNIX): the handheld's own system is on its eMMC, not on a card.
  check "going back: take this card out, LoongOS is expected to start from internal memory" 'grep -q "LoongOS is expected to start from internal memory" "$R"'
else
  [ "$FAMILY" != RK3566 ] || check "going back: the original card" 'grep -q "original card back" "$R"'
fi
[ "$FAMILY" != RK3326 ] || check "going back: the original card" 'grep -q "original card back" "$R"'
[ "$FAMILY" != RK3576 ] || check "going back: take the card out, Android starts" 'grep -q "take the card out" "$R"'
if [ $DEVTEST = 0 ]; then
check "says remote access is off, and that pocket-ui makes the password" 'grep -q "Remote access (SSH), file sharing and Syncthing are off" "$R"'
fi
check "points to the source next to the image and to SOURCE-OFFER.txt" 'grep -q "pocket-ui-info/SOURCE-OFFER.txt" "$R"'
warn "names a clean pocket-ui source (no -dirty commit)" '! grep -q -- "-dirty" "$R"'
mcopy -n -i "$FAT" ::/pocket-ui-info/SOURCE-OFFER.txt "$W/fat/pocket-ui-info/SOURCE-OFFER.txt" 2>/dev/null
O=$W/fat/pocket-ui-info/SOURCE-OFFER.txt
[ $EFI = 0 ] || check "SOURCE-OFFER.txt names GRUB and its Debian source" 'grep -q "the Linux kernel, GRUB," "$O" && grep -Eq "^  GRUB: +https://snapshot.debian.org/package/grub2/" "$O"'
check "SOURCE-OFFER.txt: written offer for three years, how to ask, ROCKNIX tag and commit" \
  'grep -q "^Written offer" "$O" && grep -q "at least three years" "$O" && grep -q "https://github.com/.*/issues" "$O" && grep -q "$ROCKNIX_COMMIT" "$O" && grep -q "pocket-ui $VERSION" "$O"'
check "SOURCE-OFFER.txt: the title names $DT_MODEL, the offer this card's image pocket-ui-$VERSION-$MODEL.img.xz, no other model" \
  'offer_names_card "$O" "$VERSION" "$DT_MODEL" "pocket-ui-$VERSION-$MODEL" && card_names_no_other "$O" "$FAMILY" "$MODEL"'
mkdir -p "$W/fat/pocket-ui-info/firmware-licences"
for f in README.txt $FAM_FW_SHARED; do
  mcopy -n -i "$FAT" "::/pocket-ui-info/firmware-licences/$f" "$W/fat/pocket-ui-info/firmware-licences/$f" 2>/dev/null
done
check "firmware-licences/: the family's list and the licence texts it names" \
  '( same "$W/fat/pocket-ui-info/firmware-licences/README.txt" /repo/deploy/image/$FWL/README.txt && for f in $FAM_FW_SHARED; do same "$W/fat/pocket-ui-info/firmware-licences/$f" "/repo/deploy/image/firmware-licences/$f" || exit 1; done )'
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
# RK3566A (AURKNIX) mounts STORAGE by its UUID (pins-rk3566a.sh RK3566A_APPEND): resize2fs kept it.
[ -z "${FAM_APPEND:-}" ] || check "STORAGE's UUID is the one extlinux.conf mounts (disk=UUID=)" \
  '[ "$(dumpe2fs -h "$W/p2.ext4" 2>/dev/null | sed -n "s/^Filesystem UUID: *//p")" = "$(echo "$FAM_APPEND" | sed -n "s/.*disk=UUID=\([^ ]*\).*/\1/p")" ]'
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
755 0:0 d ./.pocket-seed/.config/system.d/sysinit.target.wants
777 0:0 l ./.pocket-seed/.config/system.d/sysinit.target.wants/pocket-splash.service ../pocket-splash.service
777 0:0 l ./.pocket-seed/.config/system.d/rocknix-report-stats.timer /dev/null
777 0:0 l ./.pocket-seed/.config/system.d/rocknix-report-stats.service /dev/null
777 0:0 l ./.pocket-seed/.config/system.d/rpcbind.socket /dev/null
777 0:0 l ./.pocket-seed/.config/system.d/rpcbind.service /dev/null
777 0:0 l ./.pocket-seed/.config/system.d/wsdd2.service /dev/null
755 0:0 d ./pocket-ui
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
# Every card: an ArkOS card in the second slot (deploy/image/games-card.sh) and its automount drop-in.
sort -o "$W/lists/storage.expected" - "$W/lists/storage.expected" <<CARDFILES
755 0:0 d ./.pocket-seed/.config/system.d/rocknix-automount.service.d
644 0:0 f ./.pocket-seed/.config/system.d/rocknix-automount.service.d/20-pocket-games-card.conf
755 0:0 f ./pocket-ui/games-card.sh
CARDFILES
if [ $GAMES = 1 ]; then
  sort -o "$W/lists/storage.expected" - "$W/lists/storage.expected" <<GAMESFILES
644 0:0 f ./.pocket-seed/.config/system.d/rocknix-automount.service.d/10-pocket-games.conf
755 0:0 f ./pocket-ui/games-mount.sh
GAMESFILES
fi
if [ "$FAMILY" = RK3566A ]; then
  sort -o "$W/lists/storage.expected" - "$W/lists/storage.expected" <<ROMSFILES
644 0:0 f ./.pocket-seed/.config/system.d/rocknix-automount.service.d/30-pocket-roms.conf
755 0:0 f ./pocket-ui/roms-internal.sh
ROMSFILES
fi
if [ $R36S = 1 ]; then
  echo "755 0:0 f ./.pocket-seed/.config/autostart/pocket-ui-r36s-panel" >>"$W/lists/storage.expected"
  sort -u -o "$W/lists/storage.expected" "$W/lists/storage.expected"
fi
if [ $DEVTEST = 1 ]; then
  sort -o "$W/lists/storage.expected" - "$W/lists/storage.expected" <<DEVFILES
755 0:0 f ./.pocket-seed/.config/autostart/pocket-ui-devtest
755 0:0 d ./.pocket-seed/.cache
755 0:0 d ./.pocket-seed/.cache/usbgadget
644 0:0 f ./.pocket-seed/.cache/usbgadget/usbgadget.conf
700 0:0 d ./.pocket-seed/.ssh
600 0:0 f ./.pocket-seed/.ssh/authorized_keys
755 0:0 d ./.pocket-seed/.config/pocket-ui
644 0:0 f ./.pocket-seed/.config/pocket-ui/dev-ssh
DEVFILES
fi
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
# armGBA (scripts/armgba-files.sh, staged by make-image-family.sh --armgba): the verified core, its licences, source and recipe;
# the expected list is the core, the folder and exactly the files its SHA256SUMS covers (an extra file there fails the list).
if [ -f "$S/pocket-ui/releases/$V/cores/armgba_libretro.so" ] || LC_ALL=C grep -a -q 'cores/armgba_libretro.so' "$S/pocket-ui/releases/$V/pocket-ui"; then
  check "armGBA core is the pinned build with its licences, source and recipe (scripts/armgba-files.sh --check)" \
    'sh /repo/scripts/armgba-files.sh --check "$S/pocket-ui/releases/$V/cores"'
  sh /repo/scripts/armgba-files.sh --expected "$V" "$S/pocket-ui/releases/$V/cores" >>"$W/lists/storage.expected"
  sort -u -o "$W/lists/storage.expected" "$W/lists/storage.expected"
fi
# hakuX (Xbox): SM8550 is Xbox-capable and must carry it; H700/RK3566/RK3566A/RK3326/RK3576/SM4450 must never carry it.
if [ "$FAMILY" = SM8550 ]; then
  if [ -d "$S/pocket-ui/releases/$V/hakux" ] || LC_ALL=C grep -a -q 'hakux_libretro.so' "$S/pocket-ui/releases/$V/pocket-ui"; then
    check "hakuX Xbox core is intact on SM8550 card (scripts/hakux-files.sh --check)" \
      'sh /repo/scripts/hakux-files.sh --check "$S/pocket-ui/releases/$V/hakux"'
    if [ -d "$S/pocket-ui/releases/$V/hakux" ]; then
      sh /repo/scripts/hakux-files.sh --expected "$V" "$S/pocket-ui/releases/$V/hakux" >>"$W/lists/storage.expected"
      sort -u -o "$W/lists/storage.expected" "$W/lists/storage.expected"
    fi
  fi
else
  check "no hakuX Xbox core on $FAMILY card (Xbox-capable families only)" \
    '[ ! -e "$S/pocket-ui/releases/$V/hakux" ] && [ ! -e "$S/pocket-ui/hakux" ]'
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
check ".please_resize_me there: the first boot splits the card (or ROCKNIX grows STORAGE)" '[ -f "$S/.please_resize_me" ]'
check "no /storage/.config or .cache yet (fs-resize would refuse to grow)" '[ ! -e "$S/.config" ] && [ ! -e "$S/.cache" ]'
check "drop-in waiting in .pocket-seed is deploy/essway-pocket-ui.conf" \
  'same "$S/.pocket-seed/.config/system.d/essway.service.d/10-pocket-ui.conf" /repo/deploy/essway-pocket-ui.conf'
check "boot screen unit waiting in .pocket-seed is deploy/pocket-splash.service" \
  'same "$S/.pocket-seed/.config/system.d/pocket-splash.service" /repo/deploy/pocket-splash.service'
check "an ArkOS card in the second slot: deploy/image/games-card.sh, started by the seed's automount drop-in" \
  'same "$S/pocket-ui/games-card.sh" /repo/deploy/image/games-card.sh && same "$S/.pocket-seed/.config/system.d/rocknix-automount.service.d/20-pocket-games-card.conf" /repo/deploy/image/rocknix-automount-games-card.conf'
[ "$FAMILY" != RK3566A ] || check "the system folders when AURKNIX's automount finds no games partition: deploy/image/roms-internal.sh, started by the seed's automount drop-in" \
  'same "$S/pocket-ui/roms-internal.sh" /repo/deploy/image/roms-internal.sh && same "$S/.pocket-seed/.config/system.d/rocknix-automount.service.d/30-pocket-roms.conf" /repo/deploy/image/rocknix-automount-roms.conf'
[ $GAMES = 0 ] || check "the GAMES drive's mount is deploy/image/games-mount.sh, started by the seed's automount drop-in" \
  'same "$S/pocket-ui/games-mount.sh" /repo/deploy/image/games-mount.sh && same "$S/.pocket-seed/.config/system.d/rocknix-automount.service.d/10-pocket-games.conf" /repo/deploy/image/rocknix-automount-games.conf'
# deploy/image/image-defaults.sh with the model's hostname on its NAME line (image_hostname, pins.sh), a valid name that is not
# ROCKNIX's default.
HOST=$(image_hostname "$MODEL")
sed "s/^NAME=pocket-ui\$/NAME=$HOST/" /repo/deploy/image/image-defaults.sh >"$W/lists/image-defaults.expected"
check "first-start settings waiting in .pocket-seed are deploy/image/image-defaults.sh with the hostname $HOST" \
  'same "$S/.pocket-seed/.config/autostart/pocket-ui-image-defaults" "$W/lists/image-defaults.expected" && grep -qx "NAME=$HOST" "$S/.pocket-seed/.config/autostart/pocket-ui-image-defaults" && printf %s "$HOST" | grep -Eq "^[a-z][a-z0-9-]{0,23}\$" && [ "$HOST" != ROCKNIX ]'
check "licence texts: STORAGE links to the FAT partition's copy, which has the repository's LICENSE and NOTICE.md, the fonts' OFL, the crates' texts" \
  '[ "$(readlink "$S/pocket-ui/licences")" = /flash/pocket-ui-info/licences ] && same "$W/fat/pocket-ui-info/licences/LICENSE" /repo/LICENSE && same "$W/fat/pocket-ui-info/licences/NOTICE.md" /repo/NOTICE.md && same "$W/fat/pocket-ui-info/licences/FONTS-OFL.txt" /repo/assets/fonts/OFL.txt && [ -s "$W/fat/pocket-ui-info/licences/THIRD-PARTY-CRATES.md" ] && grep -q "^adler2 " "$W/fat/pocket-ui-info/licences/THIRD-PARTY-LICENSES.txt"'
[ $R36S = 0 ] || check "the screen hook waiting in .pocket-seed is deploy/image/r36s-stock-panel.sh (ROCKNIX's importpanel.py, screen only)" \
  'same "$S/.pocket-seed/.config/autostart/pocket-ui-r36s-panel" /repo/deploy/image/r36s-stock-panel.sh && grep -q "generic-dsi/importpanel.py" "$S/.pocket-seed/.config/autostart/pocket-ui-r36s-panel" && grep -q -- "-O dtbo" "$S/.pocket-seed/.config/autostart/pocket-ui-r36s-panel"'
if [ $DEVTEST = 1 ]; then
  check "device test: ROCKNIX's USB gadget preset USB_MODE=cdc (081-usbgadget's usbgadget --start reads it)" \
    '[ "$(cat "$S/.pocket-seed/.cache/usbgadget/usbgadget.conf")" = USB_MODE=cdc ]'
  check "device test: authorized_keys holds public keys only, one per line" \
    '[ -s "$S/.pocket-seed/.ssh/authorized_keys" ] && ! grep -q PRIVATE "$S/.pocket-seed/.ssh/authorized_keys" && [ -z "$(grep -Ev "^(ssh-ed25519|ssh-rsa|ecdsa-sha2-nistp(256|384|521)) [A-Za-z0-9+/=]+( .*)?\$" "$S/.pocket-seed/.ssh/authorized_keys")" ]'
  check "device test: SSH script is deploy/image/r36s-devtest.sh (ssh.enabled=1, sshd, gadget on); dev-ssh marker empty" \
    'same "$S/.pocket-seed/.config/autostart/pocket-ui-devtest" /repo/deploy/image/r36s-devtest.sh && [ ! -s "$S/.pocket-seed/.config/pocket-ui/dev-ssh" ]'
fi
check "launcher is deploy/run-pocket-ui.sh" 'same "$S/pocket-ui/run-pocket-ui.sh" /repo/deploy/run-pocket-ui.sh'
check "portmaster-setup.sh is deploy/portmaster-setup.sh" 'same "$S/pocket-ui/releases/$V/portmaster-setup.sh" /repo/deploy/portmaster-setup.sh'
for b in pocket-ui pocket-core pocket-splash; do
  check "$b is an aarch64 Linux program" 'file -b "$S/pocket-ui/releases/$V/$b" | grep -q "ELF 64-bit LSB.*ARM aarch64"'
done
echo "-- first start, nothing from a developer device:"
if [ $DEVTEST = 1 ]; then
check "no pocket-ui settings but the dev-ssh marker (first-start setup runs)" '[ "$(find "$S" -path "*/.config/pocket-ui*" | sort | tr "\n" " ")" = "$S/.pocket-seed/.config/pocket-ui $S/.pocket-seed/.config/pocket-ui/dev-ssh " ]'
check "no SSH host keys, no other key files" '[ -z "$(find "$S" -name "ssh_host_*" -o -name "id_*")" ]'
else
check "no pocket-ui settings (first-start setup runs)" '[ -z "$(find "$S" -path "*/.config/pocket-ui*")" ]'
check "no dev-ssh marker, no SSH keys" '[ -z "$(find "$S" -name dev-ssh -o -name .ssh -o -name "*authorized_keys*" -o -name "ssh_host_*")" ]'
check "no device-test files (USB gadget preset, its SSH script)" '[ -z "$(find "$S" -name usbgadget -o -name "usbgadget.conf" -o -name pocket-ui-devtest)" ]'
fi
check "no Wi-Fi credentials (iwd, NetworkManager, wpa_supplicant)" \
  '[ -z "$(find "$S" -name "*.psk" -o -name "*.8021x" -o -name "*.nmconnection" -o -name "wpa_supplicant*" -o -path "*/iwd*")" ]'
check "the card has no GAMES drive yet (the first start makes it), and no state of a first start" '[ ! -e "$S/.pocket-games-state" ] && [ ! -e "$S/.pocket-games-tries" ]'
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
