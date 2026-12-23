#!/bin/sh
# Test of the H700, SM8550, RK3566 and RK3326 image inputs that need no Docker and no download (scripts/make-image-family.sh, pins.sh).
# Part of the gate (scripts/gate.sh).
set -u
cd "$(dirname "$0")/../.." || exit 1
. scripts/image/pins.sh
ROOT=$PWD
. scripts/image/tools.sh
fail=0
ok() { echo "ok: $1"; }
bad() { echo "FAIL: $1" >&2; fail=1; }
hex() { printf '%s' "$1" | grep -Eq "^[0-9a-f]{$2}\$"; }

hex "$H700_DDR3_GZ_SHA256" 64 && hex "$H700_DDR3_IMG_SHA256" 64 && hex "$H700_LOADER_MD5" 32 && hex "$H700_DDR3_LOADER_MD5" 32 && hex "$H700_DDR3_EXTLINUX_MD5" 32 && ok "DDR3 image, loader and extlinux pins are hashes" || bad "a DDR3 pin is not a hash"
hex "$H700_GZ_SHA256" 64 && hex "$H700_IMG_SHA256" 64 && hex "$H700_KERNEL_MD5" 32 && hex "$H700_SYSTEM_MD5" 32 && ok "image, KERNEL and SYSTEM pins are hashes" || bad "a pin is not a hash"
case $H700_POCKET_SYSTEM_MD5 in unset) ok "H700_POCKET_SYSTEM_MD5 is unset (first build)" ;; *) hex "$H700_POCKET_SYSTEM_MD5" 32 && ok "H700_POCKET_SYSTEM_MD5 is a hash" || bad "H700_POCKET_SYSTEM_MD5" ;; esac
n=0
names=
echo "$H700_MODELS" | while read -r name dtb md5 model; do
  [ -n "$name" ] || continue
  [ -n "$dtb" ] && hex "$md5" 32 && [ -n "$model" ] || { echo "FAIL: bad model line '$name $dtb $md5 $model'" >&2; exit 1; }
done && ok "every H700_MODELS line has name, dtb, md5 and model" || bad "H700_MODELS"
dup=$(echo "$H700_MODELS" | awk 'NF { print $1 }' | sort | uniq -d)
[ -z "$dup" ] && ok "image names are unique" || bad "duplicate image name: $dup"
dupd=$(echo "$H700_MODELS" | awk 'NF && $5 != "ddr3" { print $2 }' | sort | uniq -d)
[ -z "$dupd" ] && ok "each DDR4 model has its own device tree" || bad "two models share a tree: $dupd"
# A DDR3 line is a DDR4 model's twin: same tree, same md5, same model string, the name = that model's + -ddr3.
echo "$H700_MODELS" | awk 'NF && $5 == "ddr3" { n = $1; sub(/-ddr3$/, "", n); print n, $2, $3, $4 }' | while read -r twin dtb md5 model; do
  echo "$H700_MODELS" | awk -v t="$twin" -v d="$dtb" -v m="$md5" -v s="$model" '$1 == t && $2 == d && $3 == m && $4 == s && $5 != "ddr3" { f = 1 } END { exit !f }' || { echo "FAIL: $twin-ddr3 has no DDR4 twin with the same tree" >&2; exit 1; }
done && ok "every DDR3 model has a DDR4 twin with the same tree" || bad "a DDR3 model without its twin"
is_ddr3 H700 rg40xx-h-ddr3 && is_ddr3 H700 rg34xx-sp-v2-ddr3 && is_ddr3 H700 rg-sp-ddr3 && is_ddr3 H700 rg35xx-sp-ddr3 && is_ddr3 H700 rg35xx-sp-v2-ddr3 && is_ddr3 H700 rgcubexx-ddr3 && is_ddr3 H700 rg35xx-h-ddr3 && is_ddr3 H700 rg35xx-h-r6-ddr3 && ! is_ddr3 H700 rg40xx-h && ! is_ddr3 H700 rg34xx-sp-v2 && ! is_ddr3 H700 rg35xx-sp && ! is_ddr3 H700 rg35xx-sp-v2 && ! is_ddr3 H700 rg40xx-v-v2 && ! is_ddr3 H700 rgcubexx && ! is_ddr3 H700 rg35xx-h && ! is_ddr3 H700 rg35xx-h-r6 && ! is_ddr3 H700 "" && ! is_ddr3 SM8550 odin2 && ok "is_ddr3 tells the DDR3 models" || bad "is_ddr3"
[ "$(echo "$H700_MODELS" | awk 'NF { print $1 }' | tr '\n' ' ')" = "rg35xx-plus rg35xx-sp rg28xx rg35xx-h rg35xx-pro rg35xx-2024 rg40xx-h rg40xx-v rg34xx rg34xx-sp rg-sp rgcubexx rg35xx-plus-r6 rg35xx-sp-v2 rg40xx-h-ddr3 rg34xx-sp-v2 rg34xx-sp-v2-ddr3 rg-sp-ddr3 rg35xx-sp-ddr3 rg40xx-v-v2 rg35xx-sp-v2-ddr3 rgcubexx-ddr3 rg35xx-h-ddr3 rg35xx-h-r6 rg35xx-h-r6-ddr3 " ] && ok "the three models with a unit to test first, then the untested ones" || bad "model list changed"
# A panel variant (a ...-v2-panel or ...-rev6-panel tree) is the plain model with a newer screen: pocket-ui tells the handheld
# by the tree's model string, so the variant must carry exactly the plain tree's, and the plain model must be in the list too.
pv=$(echo "$H700_MODELS" | awk 'NF && $2 ~ /-(v2|rev6)-panel$/ { print $2, $4 }')
[ -n "$pv" ] && echo "$pv" | while read -r dtb model; do
  plain=$(echo "$dtb" | sed -E 's/-(v2|rev6)-panel$//')
  echo "$H700_MODELS" | awk -v d="$plain" -v s="$model" '$2 == d && $4 == s && $5 != "ddr3" { f = 1 } END { exit !f }' || { echo "FAIL: $dtb: no plain $plain line with model $model" >&2; exit 1; }
done && ok "every panel variant names its plain model's tree model ($(echo "$pv" | wc -l) variants)" || bad "a panel variant without its plain model"
# The GAMES drive goes by model, and only where there's no Wi-Fi chip: the notes of all others don't name it.
has_games_drive H700 rg28xx && has_games_drive H700 rg35xx-2024 && ! has_games_drive H700 rg35xx-h && ! has_games_drive H700 rg35xx-plus && ! has_games_drive H700 rg35xx-sp && ! has_games_drive H700 "" && ! has_games_drive SM8250 rg28xx \
  && [ -z "$SM8550_GAMES_DRIVE_MODELS" ] && ok "GAMES drive on the RG28XX and RG35XX 2024 only" || bad "GAMES drive models: $H700_GAMES_DRIVE_MODELS / $SM8550_GAMES_DRIVE_MODELS"
notes_blocks 1 <deploy/image/README-h700.txt.in | grep -q "drive called GAMES" && ok "the RG28XX's notes explain the drive" || bad "the RG28XX's notes don't name GAMES"
! notes_blocks 0 <deploy/image/README-h700.txt.in | grep -Eq "GAMES|^#(if|else|endif)" && notes_blocks 0 <deploy/image/README-h700.txt.in | grep -q "file sharing on that page" \
  && ok "the notes of a Wi-Fi model name file sharing, not GAMES" || bad "the notes of a Wi-Fi model name GAMES"
! grep -q GAMES deploy/image/README-sm8550.txt.in && ok "the SM8550 notes don't name GAMES" || bad "the SM8550 notes name GAMES"
# Placeholders in the notes must all be ones scripts/make-image-h700.sh fills in.
known=$(grep -o 's|@[A-Z_]*@|' scripts/make-image-family.sh | sed 's/^s|//; s/|$//' | sort -u)
pf=0
for t in README SOURCE-OFFER; do
  for ph in $(grep -o '@[A-Z_]*@' "deploy/image/$t-h700.txt.in" | sort -u); do
    echo "$known" | grep -qx "$ph" || { bad "$t-h700.txt.in: $ph is not filled in by make-image-family.sh"; pf=1; }
  done
done
[ $pf = 0 ] && ok "placeholders of the H700 notes are all filled in (checked against make-image-family.sh)"
# The removal lists name only paths that exist in the H700 SYSTEM (not available here) and none from the SM8250 list
# that cannot be there (rocknix_abl, AYN/Mangmi firmware).
echo "$H700_SYSTEM_REMOVE" | grep -Eq 'rocknix_abl|/ayn|/mangmi' && bad "H700_SYSTEM_REMOVE names SM8250-only paths" || ok "H700_SYSTEM_REMOVE has no SM8250-only paths"
# Firmware list: the 15 files of the H700 SYSTEM, each with an md5.
c=$(grep -Ec '^ +[0-9a-f]{32} +[a-z_0-9,]+/?[A-Za-z0-9_,./-]*' deploy/image/firmware-licences-h700/README.txt)
[ "$c" -ge 15 ] && ok "firmware-licences-h700/README.txt lists $c files with md5" || bad "firmware list has only $c md5 lines"
[ -s deploy/image/firmware-licences/LICENCE.rtlwifi_firmware.txt ] && [ -s deploy/image/firmware-licences/wireless-regdb-LICENSE ] && ok "the two shared licence texts exist" || bad "shared licence texts missing"

# SM8550: the same pins, in the same shape; one more family must not need its own script.
hex "$SM8550_GZ_SHA256" 64 && hex "$SM8550_IMG_SHA256" 64 && hex "$SM8550_KERNEL_MD5" 32 && hex "$SM8550_SYSTEM_MD5" 32 && ok "SM8550 image, KERNEL and SYSTEM pins are hashes" || bad "an SM8550 pin is not a hash"
hex "$SM8550_POCKET_SYSTEM_MD5" 32 && ok "SM8550_POCKET_SYSTEM_MD5 is a hash" || bad "SM8550_POCKET_SYSTEM_MD5"
[ "$(echo "$SM8550_MODELS" | awk 'NF { print $1 }' | tr '\n' ' ')" = "odin2-mini odin2 odin2-portal rp6 rp6-top-dpad nova " ] && ok "SM8550 models as listed" || bad "SM8550 model list changed"
# The Retroid cards that also start through UEFI and OpenABL (pins.sh SM8550_EFI_MODELS): exactly the three Retroids, each an
# SM8550 model with the same model string, two md5s, and never an Odin (OpenABL would start an Odin with a Retroid tree).
[ "$(echo "$SM8550_EFI_MODELS" | awk -F '|' 'NF { print $1 }' | tr '\n' ' ')" = "rp6 rp6-top-dpad nova " ] && ok "SM8550 EFI cards: rp6, rp6-top-dpad, nova" || bad "SM8550_EFI_MODELS list changed"
echo "$SM8550_EFI_MODELS" | while IFS='|' read -r m name orig noufs; do
  [ -n "$m" ] || continue
  [ "$(echo "$SM8550_MODELS" | awk -v m="$m" '$1 == m { print $4 }' | tr _ ' ')" = "$name" ] && hex "$orig" 32 && hex "$noufs" 32 && [ "$orig" != "$noufs" ] || { echo "FAIL: bad EFI line $m" >&2; exit 1; }
done && ok "every SM8550_EFI_MODELS line is an SM8550 model with its exact model string and two different md5s" || bad "SM8550_EFI_MODELS"
! is_efi_card SM8550 odin2 && ! is_efi_card SM8550 odin2-mini && ! is_efi_card SM8550 odin2-portal && is_efi_card SM8550 rp6 && is_efi_card SM8550 nova && ! is_efi_card SM8250 rp6 && ! is_efi_card SM8550 "" \
  && ok "is_efi_card: the Retroids only, never an Odin" || bad "is_efi_card"
sm8550_efi_pins nova && [ "$EFI_DTB_FILE" = nova-noufs.dtb ] && [ "$EFI_MODEL_NAME" = "Retroid Pocket Nova" ] && ! sm8550_efi_pins odin2 && ok "sm8550_efi_pins gives the tree's file name and model" || bad "sm8550_efi_pins"
hex "$SM8550_IMAGE_MD5" 32 && [ "$SM8550_UFS_NODES" = "/soc@0/ufshc@1d84000 /soc@0/phy@1d80000" ] && ok "SM8550 Image md5 pinned; UFS host and phy are the nodes switched off" || bad "SM8550_IMAGE_MD5 / SM8550_UFS_NODES"
# GRUB and OpenABL start the same thing, and that is KERNEL's own command line (read from ROCKNIX 20261001's SM8550 KERNEL).
. scripts/image/grub-checks.sh
G8=deploy/sd-efi-sm8550/grub.cfg
B8=deploy/sd-efi-sm8550/loader/entries/pocket-ui.conf
bls_matches_grub "$B8" "$G8" && ok "SM8550: the BLS entry starts GRUB's kernel, tree and command line" || bad "SM8550 BLS entry and grub.cfg differ"
grub_cfg_quiet_clean "$G8" && grub_cfg_quiet_for_boot_quiet "$G8" deploy/grub-quiet.sh && ok "SM8550 grub.cfg is quiet (no echo, no fbcon=, boot-quiet.sh changes nothing)" || bad "SM8550 grub.cfg not quiet"
k8="boot=LABEL=ROCKNIX disk=LABEL=STORAGE quiet rootwait console=tty0 allow_mismatched_32bit_el0 fw_devlink.strict=1 pcie_ports=compat irqaffinity=0-2 cgroup.memory=nokmem,nosocket nosoftlockup usbcore.interrupt_interval_override=045e:028e:2"
g8=$(sed -n 's/^ *linux \/boot\/pocket\/Image //p' "$G8")
miss=; for w in $k8; do case " $g8 " in *" $w "*) ;; *) miss="$miss $w" ;; esac; done
[ -z "$miss" ] && ok "SM8550 GRUB passes every word of KERNEL's command line" || bad "SM8550 grub.cfg drops KERNEL words:$miss"
[ "$(grep -c 'rp6-noufs.dtb' "$G8")" -ge 2 ] && [ "$(grep -c '^devicetree /boot/pocket/rp6-noufs.dtb$' "$B8")" = 1 ] && ok "the SM8550 templates name rp6-noufs.dtb, which the build replaces" || bad "SM8550 templates' tree name"
# The notes: the Odin cards get exactly what they had before the Retroid blocks; the Retroid cards the UEFI start and GRUB.
for t in README SOURCE-OFFER; do
  notes_blocks 0 0 <"deploy/image/$t-sm8550.txt.in" | grep -Eq '^#(if|else|endif)|UEFI|GRUB|Secure Boot' && bad "$t-sm8550: an Odin card's notes name UEFI or GRUB" || ok "$t-sm8550: the Odin cards' notes have no UEFI or GRUB"
  notes_blocks 0 1 <"deploy/image/$t-sm8550.txt.in" | grep -Eq '^#(if|else|endif)' && bad "$t-sm8550: a block line is left" || ok "$t-sm8550: no block lines left on a Retroid card"
done
notes_blocks 0 1 <deploy/image/README-sm8550.txt.in | grep -q 'Pick "UEFI"' && notes_blocks 0 1 <deploy/image/README-sm8550.txt.in | grep -q '@EFI_DTB_FILE@' \
  && ! notes_blocks 0 1 <deploy/image/README-sm8550.txt.in | grep -q 'needs one thing first' && ok "a Retroid card's notes start with UEFI and name its tree, not the ABL first" || bad "Retroid notes"
echo "$SM8550_MODELS" | awk 'NF && NF != 4 { exit 1 }' && ok "every SM8550_MODELS line has four fields" || bad "SM8550_MODELS"
# The card must never be able to flash a bootloader: ROCKNIX's update.sh runs updateabl, which needs this folder.
echo "$SM8550_SYSTEM_REMOVE" | grep -qx 'usr/share/bootloader/rocknix_abl' && ok "SM8550 SYSTEM goes without rocknix_abl" || bad "rocknix_abl stays in the SM8550 SYSTEM"
# The firmware the five models' trees name must not be in the removal list (sound and battery depend on it).
echo "$SM8550_SYSTEM_REMOVE" | grep -Eq 'ayn/(odin2|odin2mini|odin2portal|cdsp)' && bad "SM8550_SYSTEM_REMOVE takes a listed model's firmware" || ok "SM8550_SYSTEM_REMOVE keeps the listed models' firmware"
for t in README SOURCE-OFFER; do
  for ph in $(grep -o '@[A-Z_]*@' "deploy/image/$t-sm8550.txt.in" | sort -u); do
    echo "$known" | grep -qx "$ph" || bad "$t-sm8550.txt.in: $ph is not filled in by make-image-family.sh"
  done
done
family_pins SM8550
[ "$FAM_IMG" = "$SM8550_IMG" ] && [ -n "$FAM_FW_SHARED" ] && ok "family_pins gives the family's pins" || bad "family_pins"
for f in $FAM_FW_SHARED; do [ -s "deploy/image/firmware-licences/$f" ] || bad "shared licence text missing: $f"; done
# One Classic card with the three Classic trees of 20261101: selecting a family must never inherit another model or release.
family_pins SM4450
[ "$FAM_IMG" = "$SM4450_IMG" ] && [ "$ROCKNIX_TAG" = 20261101 ] && ok "Classic uses its SM4450 20261101 base" || bad "Classic base"
[ "$(echo "$FAM_MODELS" | awk 'NF { print $1, $2, $4 }')" = "rp-classic - Retroid_Pocket_Classic" ] && ok "one Classic card, the trees in SM4450_TREES" || bad "Classic models"
[ "$(echo "$SM4450_TREES" | awk 'NF { printf "%s ", $1 }')" = "sm4450-retroid-pocket-classic sm4450-retroid-pocket-classic-revq sm4450-retroid-pocket-classic-6-revq " ] &&
  ! echo "$SM4450_TREES" | grep -q rg55g1 && ok "the Classic card keeps the three Classic trees, not the RG55G1's" || bad "Classic trees"
echo "$FAM_SYSTEM_REMOVE" | grep -qx usr/share/bootloader/openabl && ok "Classic drops the ABL flash payload" || bad "Classic keeps ABL"
! echo "$FAM_SYSTEM_REMOVE" | grep -q RPClassic && ok "Classic keeps its audio/battery firmware" || bad "Classic firmware removed"
for t in README SOURCE-OFFER; do
  for ph in $(grep -o '@[A-Z_]*@' "deploy/image/$t-sm4450.txt.in" | sort -u); do
    echo "$known" | grep -qx "$ph" || bad "$t-sm4450.txt.in: unresolved $ph"
  done
done
# The RK3566 pins and notes are private (scripts/public-exclude.txt): in the public tree there is nothing of them to test.
if [ -f scripts/image/pins-rk3566.sh ]; then
# RK3566 (RG DS Plus test image): its own ROCKNIX release, one model, extlinux.conf names its tree.
hex "$RK3566_GZ_SHA256" 64 && hex "$RK3566_IMG_SHA256" 64 && hex "$RK3566_KERNEL_MD5" 32 && hex "$RK3566_SYSTEM_MD5" 32 \
  && hex "$RK3566_LOADER_MD5" 32 && hex "$RK3566_EXTLINUX_MD5" 32 && hex "$RK3566_COMMIT" 40 && ok "RK3566 pins are hashes" || bad "an RK3566 pin is not a hash"
case $RK3566_POCKET_SYSTEM_MD5 in unset) ok "RK3566_POCKET_SYSTEM_MD5 is unset (first build)" ;; *) hex "$RK3566_POCKET_SYSTEM_MD5" 32 && ok "RK3566_POCKET_SYSTEM_MD5 is a hash" || bad "RK3566_POCKET_SYSTEM_MD5" ;; esac
[ "$(echo "$RK3566_MODELS" | awk 'NF { printf "%s %s %s %s;", $1, $2, $4, $5 }')" = "rg-ds-plus rk3568-anbernic-rg-ds-plus Anbernic_RG_DS_Plus ;rk3566 - RK3566_handhelds generic;x55 rk3566-powkiddy-x55 Powkiddy_X55 ;" ] \
  && ok "RK3566: the RG DS Plus with its own tree (not the plain RG DS's), the Generic card and the X55's" || bad "RK3566_MODELS changed"
# The X55's card is ROCKNIX's Specific image as it is for the X55: its tree is the one extlinux.conf names (build.sh keeps
# that file unchanged for it, and changes the FDT line for every other Specific card).
[ "$RK3566_DEFAULT_FDT" = /device_trees/rk3566-powkiddy-x55.dtb ] && is_default_fdt RK3566 x55 && ! is_default_fdt RK3566 rg-ds-plus \
  && ! is_default_fdt RK3566 rk3566 && ! is_default_fdt H700 rg35xx-plus && ! is_generic RK3566 x55 \
  && ok "is_default_fdt: the x55 card only" || bad "is_default_fdt"
[ "$(image_hostname x55)" = pocket-x55 ] && ok "the X55 card's name on the network: pocket-x55" || bad "X55 hostname"
# The Generic card (pins.sh is_generic): its own image's loader and extlinux.conf, its trees and the profile's names.
hex "$RK3566_GENERIC_GZ_SHA256" 64 && hex "$RK3566_GENERIC_IMG_SHA256" 64 && hex "$RK3566_GENERIC_LOADER_MD5" 32 && hex "$RK3566_GENERIC_EXTLINUX_MD5" 32 \
  && [ "$RK3566_GENERIC_IMG" = "ROCKNIX-RK3566.aarch64-$RK3566_TAG-Generic.img" ] && [ "${RK3566_GENERIC_URL##*/}" = "$RK3566_GENERIC_IMG.gz" ] \
  && ok "the Generic pins are hashes, of the same release" || bad "a Generic pin"
is_generic RK3566 rk3566 && ! is_generic RK3566 rg-ds-plus && ! is_generic H700 rg35xx-plus && ! is_ddr3 RK3566 rk3566 \
  && ok "is_generic: the rk3566 card only" || bad "is_generic"
# Every RK3566_BOARDS row with a tree of its own (one compatible), by its tree's model (RK3566_TREE_MODELS where that is not its
# name), except the X55, whose card is its own (the Generic U-Boot does not detect it).
trees=$(echo "$RK3566_GENERIC_TREES" | awk 'NF { print $3 }' | tr _ ' ' | sort | tr '\n' '|')
tm=$(grep '^pub const RK3566_TREE_MODELS' src/devices.rs | grep -o '("[^"]*", "[^"]*")' | sed 's/^("\([^"]*\)", "\([^"]*\)")$/\1|\2/')
want=$(sed -n '/^pub const RK3566_BOARDS/,/^];/s/^    board("\([^"]*\)", "\([^"]*\)", &\["[a-z]*,[a-z0-9-]*"\].*/\1|\2/p' src/devices.rs | grep -v '^x55|' \
  | while IFS='|' read -r k n; do t=$(echo "$tm" | awk -F '|' -v k="$k" '$1 == k { print $2 }'); echo "${t:-$n}"; done | sort | tr '\n' '|')
[ -n "$want" ] && [ "$trees" = "$want" ] && ok "RK3566_GENERIC_TREES names every RK3566_BOARDS model with a tree of its own" || bad "RK3566_GENERIC_TREES ($trees) vs RK3566_BOARDS ($want)"
[ "$(grep -c '^#if \(GENERIC\|DEFAULTFDT\|OWNFDT\)$' deploy/image/README-rk3566.txt.in)" = "$(grep -c '^#endif$' deploy/image/README-rk3566.txt.in)" ] && ok "README-rk3566: every #if has its #endif" || bad "README-rk3566 #if/#endif"
notes_blocks 0 0 0 0 0 0 1 <deploy/image/README-rk3566.txt.in >"${TMPDIR:-/tmp}/pu-x55.$$"
! grep -Eq '^#(if|else|endif)|3539|upper screen|one line changed|Generic' "${TMPDIR:-/tmp}/pu-x55.$$" && grep -q 'already names the' "${TMPDIR:-/tmp}/pu-x55.$$" \
  && ok "the X55's notes: its unchanged extlinux.conf, none of the RG DS Plus's or the Generic card's lines" || bad "README-rk3566 DEFAULTFDT blocks"
notes_blocks 0 0 0 0 0 <deploy/image/README-rk3566.txt.in | grep -q 3539 && ! notes_blocks 0 0 0 0 0 <deploy/image/README-rk3566.txt.in | grep -q 'already names the' \
  && ! notes_blocks 0 0 1 0 0 <deploy/image/README-rk3566.txt.in | grep -Eq '3539|already names the' && ok "OWNFDT blocks: the RG DS Plus card only" || bad "README-rk3566 OWNFDT blocks"
rm -f "${TMPDIR:-/tmp}/pu-x55.$$"
family_pins RK3566
[ "$ROCKNIX_TAG" = 20261101 ] && [ "$ROCKNIX_COMMIT" = "$RK3566_COMMIT" ] && [ "$ROCKNIX_LICENSE_FILES" = 75 ] && [ "$FAM_IMG" = "$RK3566_IMG" ] \
  && ok "family_pins RK3566 gives ROCKNIX 20261101's tag, commit and licence count" || bad "family_pins RK3566: $ROCKNIX_TAG $ROCKNIX_COMMIT"
family_pins H700
[ "$ROCKNIX_TAG" = 20261001 ] && [ "$ROCKNIX_COMMIT" = "$ROCKNIX_BASE_COMMIT" ] && [ "$ROCKNIX_LICENSE_FILES" = 76 ] \
  && ok "the other families stay on 20261001 after an RK3566 lookup" || bad "family_pins H700 after RK3566: $ROCKNIX_TAG"
[ -z "$RK3566_GAMES_DRIVE_MODELS" ] && ! grep -q GAMES deploy/image/README-rk3566.txt.in && ok "RK3566: no GAMES drive, the notes don't name it" || bad "RK3566 GAMES drive"
for t in README SOURCE-OFFER; do
  for ph in $(grep -o '@[A-Z_]*@' "deploy/image/$t-rk3566.txt.in" | sort -u); do
    echo "$known" | grep -qx "$ph" || bad "$t-rk3566.txt.in: $ph is not filled in by make-image-family.sh"
  done
done
c=$(grep -Ec '^  [0-9a-f]{32} ' deploy/image/firmware-licences-rk3566/README.txt)
[ "$c" = 293 ] && ok "firmware-licences-rk3566/README.txt lists the 293 firmware files with md5" || bad "RK3566 firmware list has $c md5 lines"
for f in $RK3566_FW_SHARED; do [ -s "deploy/image/firmware-licences/$f" ] || bad "shared licence text missing: $f"; done
fi
if [ -f scripts/image/pins-rk3566a.sh ]; then
# RK3566A (MiniLoong Pocket 1 on AURKNIX): independent family so ROCKNIX families stay unchanged.
hex "$RK3566A_GZ_SHA256" 64 && hex "$RK3566A_IMG_SHA256" 64 && hex "$RK3566A_KERNEL_MD5" 32 && hex "$RK3566A_SYSTEM_MD5" 32 \
  && hex "$RK3566A_LOADER_MD5" 32 && hex "$RK3566A_EXTLINUX_MD5" 32 && hex "$RK3566A_COMMIT" 40 && ok "RK3566A pins are hashes" || bad "an RK3566A pin is not a hash"
case $RK3566A_POCKET_SYSTEM_MD5 in unset) ok "RK3566A_POCKET_SYSTEM_MD5 is unset (first build)" ;; *) hex "$RK3566A_POCKET_SYSTEM_MD5" 32 && ok "RK3566A_POCKET_SYSTEM_MD5 is a hash" || bad "RK3566A_POCKET_SYSTEM_MD5" ;; esac
[ "$(echo "$RK3566A_MODELS" | awk 'NF { printf "%s %s %s %s;", $1, $2, $4, $5 }')" = "miniloong rk3566-miniloong MINILOONG_Pocket1 ;" ] \
  && ok "RK3566A: MiniLoong Pocket 1 with its own tree" || bad "RK3566A_MODELS changed"
[ "$RK3566A_TABLE" = dos ] && [ "$RK3566A_BOOT_LABEL" = AURKNIX ] && [ "$RK3566A_REPO" = AveyondFly/distribution_rocknix ] \
  && ok "RK3566A: AURKNIX repo, MBR table, AURKNIX FAT label" || bad "RK3566A base settings"
[ "$(image_hostname miniloong)" = pocket-miniloong ] && ok "RK3566A: hostname pocket-miniloong" || bad "RK3566A hostname"
grep -qx 'RK3566A miniloong miniloong' deploy/image/early-splash/cards.txt && [ -s deploy/image/early-splash/art/miniloong.rle ] \
  && ok "RK3566A: early picture line in cards.txt and art/miniloong.rle" || bad "RK3566A early picture line"
family_pins RK3566A
[ "$ROCKNIX_TAG" = 20261125 ] && [ "$ROCKNIX_COMMIT" = "$RK3566A_COMMIT" ] && [ "$ROCKNIX_REPO" = AveyondFly/distribution_rocknix ] && [ "$ROCKNIX_LICENSE_FILES" = 54 ] && [ "$FAM_IMG" = "$RK3566A_IMG" ] \
  && ok "family_pins RK3566A gives AURKNIX 20261125's tag, commit, repo and licence count" || bad "family_pins RK3566A: $ROCKNIX_TAG $ROCKNIX_REPO"
family_pins RK3566
[ "$ROCKNIX_TAG" = 20261101 ] && [ "$ROCKNIX_REPO" = ROCKNIX/distribution ] && [ "$FAM_IMG" = "$RK3566_IMG" ] && [ -z "${FAM_APPEND:-}" ] \
  && ok "ROCKNIX RK3566 stays completely unchanged after an RK3566A lookup" || bad "family_pins RK3566 after RK3566A: $ROCKNIX_TAG $ROCKNIX_REPO"
family_pins H700
[ "$ROCKNIX_TAG" = 20261001 ] && [ "$ROCKNIX_REPO" = ROCKNIX/distribution ] \
  && ok "H700 stays on ROCKNIX 20261001 after an RK3566A lookup" || bad "family_pins H700 after RK3566A: $ROCKNIX_TAG $ROCKNIX_REPO"
[ -z "$RK3566A_GAMES_DRIVE_MODELS" ] && ! grep -q GAMES deploy/image/README-rk3566a.txt.in && ok "RK3566A: no GAMES drive, the notes don't name it" || bad "RK3566A GAMES drive"
for t in README SOURCE-OFFER; do
  for ph in $(grep -o '@[A-Z_]*@' "deploy/image/$t-rk3566a.txt.in" | sort -u); do
    echo "$known" | grep -qx "$ph" || bad "$t-rk3566a.txt.in: $ph is not filled in by make-image-family.sh"
  done
done
c=$(grep -Ec '^  [0-9a-f]{32} ' deploy/image/firmware-licences-rk3566a/README.txt)
[ "$c" = 281 ] && ! grep -q 'NOT COMPARED' deploy/image/firmware-licences-rk3566a/README.txt \
  && ok "firmware-licences-rk3566a/README.txt lists all 281 shipped firmware files with 0 NOT COMPARED" || bad "RK3566A firmware list has $c md5 lines or NOT COMPARED entries"
for f in $RK3566A_FW_SHARED; do [ -s "deploy/image/firmware-licences/$f" ] || bad "RK3566A shared licence text missing: $f"; done
image_test_warning <deploy/image/README-rk3566a.txt.in && ok "RK3566A notes have a clear Experimental warning" || bad "RK3566A warning missing"
fi
# The RK3326 pins, notes and R36S files are private too (scripts/public-exclude.txt).
if [ -f scripts/image/pins-rk3326.sh ]; then
hex "$RK3326_GZ_SHA256" 64 && hex "$RK3326_IMG_SHA256" 64 && hex "$RK3326_KERNEL_MD5" 32 && hex "$RK3326_SYSTEM_MD5" 32 && hex "$RK3326_LOADER_MD5" 32 \
  && hex "$RK3326_BOOTSCR_MD5" 32 && hex "$RK3326_EXTLINUX_MD5" 32 && hex "$RK3326_COMMIT" 40 && hex "$RK3326_IMPORTPANEL_SHA256" 64 && hex "$RK3326_ROCKNIX_DTBO_SHA256" 64 \
  && hex "$RK3326_PYFDT_SHA256" 64 && ok "RK3326 pins are hashes" || bad "an RK3326 pin is not a hash"
case $RK3326_POCKET_SYSTEM_MD5 in unset) ok "RK3326_POCKET_SYSTEM_MD5 is unset (first build)" ;; *) hex "$RK3326_POCKET_SYSTEM_MD5" 32 && ok "RK3326_POCKET_SYSTEM_MD5 is a hash" || bad "RK3326_POCKET_SYSTEM_MD5" ;; esac
[ "$RK3326_IMG" = "ROCKNIX-RK3326.aarch64-$RK3326_TAG-a.img" ] && [ "${RK3326_URL##*/}" = "$RK3326_IMG.gz" ] && ok "RK3326: the base is ROCKNIX's \"a\" image (the genuine R36S's)" || bad "RK3326 image name"
[ "$(echo "$RK3326_MODELS" | awk 'NF { printf "%s %s %s %s;", $1, $2, $4, $5 }')" = "r36s rk3326-gameconsole-r36s Game_Console_R36S ;r36s-devtest rk3326-gameconsole-r36s Game_Console_R36S devtest;g350 rk3326-batlexp-g350 BatleXP_G350 b;eeclone rk3326-gameconsole-eeclone Generic_EE_clone b;rgb20s rk3326-powkiddy-rgb20s Powkiddy_RGB20S b;rgb10x rk3326-powkiddy-rgb10x Powkiddy_RGB10X b;" ] \
  && ok "RK3326: the R36S card and its device-test twin on the R36S tree; the G350, EE clone, RGB20S and RGB10X on image b" || bad "RK3326_MODELS changed"
echo "$RK3326_MODELS" | while read -r name dtb md5 model _; do
  [ -n "$name" ] || continue
  hex "$md5" 32 && [ -n "$model" ] && case $dtb in rk3326-*) ;; *) false ;; esac || { echo "FAIL: bad RK3326 model line '$name $dtb $md5 $model'" >&2; exit 1; }
done && ok "every RK3326_MODELS line has name, an rk3326 tree, md5 and model" || bad "RK3326_MODELS line"
[ -z "$(echo "$RK3326_MODELS" | awk 'NF { print $1 }' | sort | uniq -d)" ] && ok "RK3326 image names are unique" || bad "duplicate RK3326 image name"
[ -z "$(echo "$RK3326_MODELS" | awk 'NF && $5 != "devtest" { print $2 }' | sort | uniq -d)" ] && ok "each RK3326 card but the device-test twin has its own tree" || bad "two RK3326 cards share a tree"
is_devtest RK3326 r36s-devtest && ! is_devtest RK3326 r36s && ! is_devtest H700 rg35xx-plus && ! is_generic RK3326 r36s && ! is_ddr3 RK3326 r36s-devtest \
  && ! is_devtest RK3326 g350 && ok "is_devtest: the r36s-devtest card only" || bad "is_devtest"
# Image b (pins-rk3326.sh RK3326_B_*): its pins are hashes of ROCKNIX's b image of the same tag, and exactly the four b cards use it.
hex "$RK3326_B_GZ_SHA256" 64 && hex "$RK3326_B_IMG_SHA256" 64 && hex "$RK3326_B_LOADER_MD5" 32 && hex "$RK3326_B_BOOTSCR_MD5" 32 \
  && [ "$RK3326_B_IMG" = "ROCKNIX-RK3326.aarch64-$RK3326_TAG-b.img" ] && [ "$RK3326_B_URL" = "${RK3326_URL%/*}/$RK3326_B_IMG.gz" ] \
  && [ "$RK3326_B_LOADER_MD5" != "$RK3326_LOADER_MD5" ] && [ "$RK3326_B_BOOTSCR_MD5" != "$RK3326_BOOTSCR_MD5" ] \
  && ok "RK3326 image b: the same tag's b image, its own loader and boot.scr pins" || bad "RK3326_B pins"
bmodels=$(for m in $(echo "$RK3326_MODELS" | awk 'NF { print $1 }'); do ! is_image_b RK3326 "$m" || printf '%s ' "$m"; done)
[ "$bmodels" = "g350 eeclone rgb20s rgb10x " ] && ! is_image_b H700 rg35xx-plus && ! is_image_b RK3566 rk3566 && ok "is_image_b: the G350, EE clone, RGB20S and RGB10X cards" || bad "is_image_b: $bmodels"
r36s_cards=$(for m in $(echo "$RK3326_MODELS" | awk 'NF { print $1 }'); do ! rk3326_r36s_card "$m" || printf '%s ' "$m"; done)
[ "$r36s_cards" = "r36s r36s-devtest " ] && ok "only the R36S cards carry r36s-panels/ and the screen hook" || bad "rk3326_r36s_card: $r36s_cards"
# What make-image-family.sh --family RK3326 --models "<a b card>" looks up before it downloads anything: the card's line, a
# name and a tree for the notes, the early picture, image b's pins, the hostname, the notes' blocks.
REPO=$ROOT
. scripts/image/early-splash.sh
for m in $bmodels; do
  line=$(echo "$RK3326_MODELS" | awk -v m="$m" '$1 == m')
  key=$(early_splash_key RK3326 "$m") && [ -f "deploy/image/early-splash/art/$key.rle" ] && [ "$key" = "$m" ] \
    && [ "$(echo "$line" | awk '{ print NF }')" = 5 ] && [ "$(image_hostname "$m")" = "pocket-$m" ] \
    && grep -q "^ *board(\"$m\", \"$(echo "$line" | awk '{ print $4 }' | tr _ ' ')\"" src/devices.rs \
    && ok "RK3326 $m: the kit finds its line, tree, early picture and profile row" || bad "RK3326 $m: something the kit needs is missing"
done
[ "$(image_hostname r36s)" = pocket-r36s ] && ok "the R36S card's name on the network: pocket-r36s" || bad "R36S hostname"
[ "$RK3326_FDT_COMMENT" = "  # FDT /your-custom-devicetree.dtb" ] && ok "RK3326: the commented FDT line build.sh turns into the R36S's" || bad "RK3326_FDT_COMMENT"
[ "$(echo "$RK3326_PANELS" | awk 'NF { print $1 }' | tr '\n' ' ')" = "r36s-panel1 r36s-panel2 r36s-panel3 r36s-panel4 r36s_clone rg351mp-v2 rg351v-v2 " ] \
  && [ -z "$(echo "$RK3326_PANELS" | awk 'NF && $2 !~ /^[0-9a-f]{64}$/')" ] && ok "seven pinned R36S screen overlays (not the RK3566 ones, cb408 and x35s)" || bad "RK3326_PANELS"
for w in r36s-panel4 r36s_clone rg351mp-v2 rg351v-v2 r36s-panel1 r36s-panel2 r36s-panel3; do
  grep -q "$w" deploy/image/r36s-panels-README.txt || bad "r36s-panels-README.txt does not name $w"
done
grep -q "delete overlays/mipi-panel.dtbo" deploy/image/r36s-panels-README.txt && ok "the panels README says how to go back" || bad "panels README"
family_pins RK3326
[ "$ROCKNIX_TAG" = 20261101 ] && [ "$ROCKNIX_COMMIT" = "$RK3326_COMMIT" ] && [ "$ROCKNIX_LICENSE_FILES" = 75 ] && [ "$FAM_IMG" = "$RK3326_IMG" ] \
  && ok "family_pins RK3326 gives ROCKNIX 20261101's tag, commit and licence count" || bad "family_pins RK3326: $ROCKNIX_TAG"
family_pins H700
[ "$ROCKNIX_TAG" = 20261001 ] && ok "the other families stay on 20261001 after an RK3326 lookup" || bad "family_pins H700 after RK3326: $ROCKNIX_TAG"
[ -z "$RK3326_GAMES_DRIVE_MODELS" ] && ! grep -q GAMES deploy/image/README-rk3326.txt.in && ok "RK3326: no GAMES drive, the notes don't name it" || bad "RK3326 GAMES drive"
[ "$(grep -c '^#if ' deploy/image/README-rk3326.txt.in)" = "$(grep -c '^#endif$' deploy/image/README-rk3326.txt.in)" ] \
  && [ -z "$(awk '/^#if /{ if (o) print NR; o = 1 } /^#endif$/{ o = 0 }' deploy/image/README-rk3326.txt.in)" ] && ok "README-rk3326: every #if has its #endif, none nested" || bad "README-rk3326 #if/#endif"
! notes_blocks 0 0 0 0 <deploy/image/README-rk3326.txt.in | grep -q "169.254.170.2" && notes_blocks 0 0 0 1 <deploy/image/README-rk3326.txt.in | grep -q "ssh root@169.254.170.2" \
  && ok "only the device-test card's notes name the USB network and SSH" || bad "DEVTEST block of README-rk3326"
ra=$(notes_blocks 0 0 0 0 0 0 <deploy/image/README-rk3326.txt.in); rb=$(notes_blocks 0 0 0 0 1 0 <deploy/image/README-rk3326.txt.in); re=$(notes_blocks 0 0 0 0 1 1 <deploy/image/README-rk3326.txt.in)
echo "$ra" | grep -q "r36s-panels/" && echo "$ra" | grep -q '"a" image' && ! echo "$ra" | grep -q 'U-Boot from its "b" image' \
  && ok "the R36S notes: r36s-panels/, image a's U-Boot" || bad "README-rk3326 for the R36S"
! echo "$rb" | grep -q "r36s-panels" && ! echo "$rb" | grep -q "R36S" && echo "$rb" | grep -q 'U-Boot from its "b" image' && echo "$rb" | grep -q "nobody has started this card" \
  && ! echo "$rb" | grep -q "EE-clones" && ok "a b card's notes: image b's U-Boot, untested, no R36S screen files" || bad "README-rk3326 for a b card"
echo "$re" | grep -q "rocknix.org/devices/unbranded/EE-clones" && echo "$re" | grep -q "stock/" && ! echo "$re" | grep -q "r36s-panels" \
  && ok "the EE clone's notes: ROCKNIX reads its screen from the stock tree" || bad "README-rk3326 for the EE clone"
for t in README SOURCE-OFFER; do
  for ph in $(grep -o '@[A-Z_]*@' "deploy/image/$t-rk3326.txt.in" | sort -u); do
    echo "$known" | grep -qx "$ph" || bad "$t-rk3326.txt.in: $ph is not filled in by make-image-family.sh"
  done
done
c=$(grep -Ec '^  [0-9a-f]{32} ' deploy/image/firmware-licences-rk3326/README.txt)
[ "$c" = 295 ] && ok "firmware-licences-rk3326/README.txt lists the 295 firmware files with md5" || bad "RK3326 firmware list has $c md5 lines"
for f in $RK3326_FW_SHARED; do [ -s "deploy/image/firmware-licences/$f" ] || bad "shared licence text missing: $f"; done
grep -q 'usbgadget\.conf' deploy/image/r36s-devtest.sh && grep -q 'set_setting ssh.enabled 1' deploy/image/r36s-devtest.sh && ok "the device-test script turns SSH on" || bad "r36s-devtest.sh"
printf 'ssh-ed25519 AAAA test\n' >"${TMPDIR:-/tmp}/pu-keys.$$"
sh scripts/make-image-family.sh --family RK3326 --models r36s --authorized-keys "${TMPDIR:-/tmp}/pu-keys.$$" --out "${TMPDIR:-/tmp}/pu-out.$$" >/dev/null 2>&1 && bad "keys accepted for the normal R36S card" || ok "the normal R36S card refuses --authorized-keys"
sh scripts/make-image-family.sh --family RK3326 --models r36s-devtest --out "${TMPDIR:-/tmp}/pu-out.$$" >/dev/null 2>&1 && bad "the device-test card was built without keys" || ok "the device-test card needs --authorized-keys"
printf -- '-----BEGIN OPENSSH %s KEY-----\n' PRIVATE >"${TMPDIR:-/tmp}/pu-keys.$$"
sh scripts/make-image-family.sh --family RK3326 --models r36s-devtest --authorized-keys "${TMPDIR:-/tmp}/pu-keys.$$" --out "${TMPDIR:-/tmp}/pu-out.$$" >/dev/null 2>&1 && bad "a private key was accepted" || ok "a private key is refused for the device-test card"
rm -rf "${TMPDIR:-/tmp}/pu-keys.$$" "${TMPDIR:-/tmp}/pu-out.$$"
sh deploy/image/test-r36s-stock-panel.sh >/dev/null && ok "deploy/image/test-r36s-stock-panel.sh" || bad "deploy/image/test-r36s-stock-panel.sh"
fi
# RK3576 (the RG Vita Pro beta card): ROCKNIX 20261101 like the RK3566, one model, ROCKNIX's boot files unchanged.
if [ -f scripts/image/pins-rk3576.sh ]; then
hex "$RK3576_GZ_SHA256" 64 && hex "$RK3576_IMG_SHA256" 64 && hex "$RK3576_KERNEL_MD5" 32 && hex "$RK3576_SYSTEM_MD5" 32 \
  && hex "$RK3576_LOADER_MD5" 32 && hex "$RK3576_EXTLINUX_MD5" 32 && hex "$RK3576_COMMIT" 40 && ok "RK3576 pins are hashes" || bad "an RK3576 pin is not a hash"
case $RK3576_POCKET_SYSTEM_MD5 in unset) ok "RK3576_POCKET_SYSTEM_MD5 is unset (first build)" ;; *) hex "$RK3576_POCKET_SYSTEM_MD5" 32 && ok "RK3576_POCKET_SYSTEM_MD5 is a hash" || bad "RK3576_POCKET_SYSTEM_MD5" ;; esac
[ "$RK3576_IMG" = "ROCKNIX-RK3576.aarch64-$RK3576_TAG.img" ] && [ "${RK3576_URL##*/}" = "$RK3576_IMG.gz" ] && [ "$RK3576_TAG" = "$RK3566_TAG" ] && [ "$RK3576_COMMIT" = "$RK3566_COMMIT" ] \
  && ok "RK3576: the image of the RK3566's ROCKNIX release (tag and commit)" || bad "RK3576 image name, URL or release"
[ "$(echo "$RK3576_MODELS" | awk 'NF { printf "%s %s %s %s;", $1, $2, $4, $5 }')" = "rg-vita-pro rk3576-anbernic-rg-vita-pro Anbernic_RG_Vita_Pro ;" ] \
  && ok "RK3576: the RG Vita Pro on its own tree, the only model" || bad "RK3576_MODELS changed"
[ "$RK3576_DEFAULT_FDT" = /device_trees/rk3576-anbernic-rg-vita-pro.dtb ] && is_default_fdt RK3576 rg-vita-pro && ! is_generic RK3576 rg-vita-pro \
  && ! is_image_b RK3576 rg-vita-pro && ! is_devtest RK3576 rg-vita-pro && ! is_efi_card RK3576 rg-vita-pro \
  && ok "RK3576: the card keeps ROCKNIX's extlinux.conf (is_default_fdt), no other card kind" || bad "RK3576 card kind"
[ "$(image_hostname rg-vita-pro)" = pocket-rg-vita-pro ] && ok "RK3576: hostname pocket-rg-vita-pro" || bad "RK3576 hostname"
grep -qx 'RK3576 rg-vita-pro rg-vita-pro' deploy/image/early-splash/cards.txt && ok "RK3576: the early picture names the RG Vita Pro" || bad "RK3576 early picture line"
family_pins RK3576
[ "$ROCKNIX_TAG" = 20261101 ] && [ "$ROCKNIX_COMMIT" = "$RK3576_COMMIT" ] && [ "$ROCKNIX_LICENSE_FILES" = 75 ] && [ "$FAM_IMG" = "$RK3576_IMG" ] \
  && ok "family_pins RK3576 gives ROCKNIX 20261101's tag, commit and licence count" || bad "family_pins RK3576: $ROCKNIX_TAG $ROCKNIX_COMMIT"
family_pins H700
[ "$ROCKNIX_TAG" = 20261001 ] && ok "the other families stay on 20261001 after an RK3576 lookup" || bad "family_pins H700 after RK3576: $ROCKNIX_TAG"
[ -z "$RK3576_GAMES_DRIVE_MODELS" ] && ! grep -q GAMES deploy/image/README-rk3576.txt.in && ok "RK3576: no GAMES drive, the notes don't name it" || bad "RK3576 GAMES drive"
! grep -q '^#' deploy/image/README-rk3576.txt.in && ok "README-rk3576: one model, no #if blocks" || bad "README-rk3576 has #if lines"
for t in README SOURCE-OFFER; do
  for ph in $(grep -o '@[A-Z_]*@' "deploy/image/$t-rk3576.txt.in" | sort -u); do
    echo "$known" | grep -qx "$ph" || bad "$t-rk3576.txt.in: $ph is not filled in by make-image-family.sh"
  done
done
c=$(grep -Ec '^  [0-9a-f]{32} ' deploy/image/firmware-licences-rk3576/README.txt)
[ "$c" = 292 ] && ok "firmware-licences-rk3576/README.txt lists the 292 firmware files with md5" || bad "RK3576 firmware list has $c md5 lines"
for f in $RK3576_FW_SHARED; do [ -s "deploy/image/firmware-licences/$f" ] || bad "shared licence text missing: $f"; done
fi
sh scripts/make-image-family.sh --family AMD64 >/dev/null 2>&1 && bad "an unknown family was accepted" || ok "an unknown family is refused"
# Every card gives its handheld its own name on the network (system.hostname): lowercase ASCII, at most 24 characters, never
# ROCKNIX's default, different on each model, and image-defaults.sh has the one NAME line the build and the checks replace.
hosts=$(for m in "" $(echo "$H700_MODELS $SM8550_MODELS $SM4450_MODELS $RK3566_MODELS ${RK3566A_MODELS:-} ${RK3326_MODELS:-} ${RK3576_MODELS:-}" | awk 'NF { print $1 }'); do image_hostname "$m"; done)
bad_host=$(echo "$hosts" | grep -Ev '^[a-z][a-z0-9-]{0,23}$|^$')
[ -z "$bad_host" ] && ! echo "$hosts" | grep -qix 'rocknix\|sm8250\|sm8550\|h700\|rk3566\|rk3326\|rk3576' && ok "every image has a valid hostname of its own kind" || bad "hostname not valid: $bad_host"
[ -z "$(echo "$hosts" | sort | uniq -d)" ] && [ "$(image_hostname "")" = pocket-mini-v2 ] && [ "$(image_hostname rg35xx-plus)" = pocket-rg35xx-plus ] && [ "$(image_hostname rg-ds-plus)" = pocket-rg-ds-plus ] \
  && ok "hostnames are unique: pocket-mini-v2, pocket-rg35xx-plus, ..." || bad "hostnames clash or changed: $(echo $hosts)"
[ "$(grep -c '^NAME=pocket-ui$' deploy/image/image-defaults.sh)" = 1 ] && grep -q 'set_setting system.hostname "\$NAME"' deploy/image/image-defaults.sh \
  && ok "image-defaults.sh has one NAME line and sets system.hostname from it" || bad "image-defaults.sh: NAME line"
sed "s/^NAME=pocket-ui\$/NAME=$(image_hostname rg28xx)/" deploy/image/image-defaults.sh | grep -qx 'NAME=pocket-rg28xx' && ok "the build's sed puts the model's name on the NAME line" || bad "sed does not set NAME"
python3 -I scripts/image/test-tree-firmware.py && ok "Classic speaker labels do not hide valid firmware" || bad "firmware path parser"
sh scripts/image/test-check-phrases.sh >"${TMPDIR:-/tmp}/pu-check-phrases.$$" 2>&1 && ok "every sentence the card checks look for is in a notes template (scripts/image/test-check-phrases.sh)" \
  || { cat "${TMPDIR:-/tmp}/pu-check-phrases.$$" >&2; bad "scripts/image/test-check-phrases.sh"; }
sh scripts/image/test-shipped-fonts-in-checks.sh >"${TMPDIR:-/tmp}/pu-fonts-checks.$$" 2>&1 && ok "the card checks expect the fonts build.sh ships (scripts/image/test-shipped-fonts-in-checks.sh)" \
  || { cat "${TMPDIR:-/tmp}/pu-fonts-checks.$$" >&2; bad "scripts/image/test-shipped-fonts-in-checks.sh"; }
sh scripts/image/test-armgba-in-checks.sh >"${TMPDIR:-/tmp}/pu-armgba-checks.$$" 2>&1 && ok "every family's card check expects armGBA as armgba-files.sh --expected lists it (scripts/image/test-armgba-in-checks.sh)" \
  || { cat "${TMPDIR:-/tmp}/pu-armgba-checks.$$" >&2; bad "scripts/image/test-armgba-in-checks.sh"; }
rm -f "${TMPDIR:-/tmp}/pu-armgba-checks.$$"
sh scripts/image/test-card-texts.sh >"${TMPDIR:-/tmp}/pu-card-texts.$$" 2>&1 && ok "every card's SOURCE-OFFER, README and grub.cfg name its model and image, no other (scripts/image/test-card-texts.sh)" \
  || { cat "${TMPDIR:-/tmp}/pu-card-texts.$$" >&2; bad "scripts/image/test-card-texts.sh"; }
rm -f "${TMPDIR:-/tmp}/pu-card-texts.$$"

# RK3566 release images carry Experimental; legacy beta notes remain accepted.
# The warning must label the card, not just mention experimental options.
for warning in 'Experimental' 'Experimental: expect rough edges.' 'This is a test image (beta), not a stable release.' 'It is a test image (beta).' 'A test image for new hardware.'; do
  printf '%s\n' "$warning" | image_test_warning && ok "clear card warning: $warning" || bad "card warning refused: $warning"
done
for text in 'A normal release image.' 'Experimental feature settings are optional.' 'This is not a test image.' 'Firmware terms for this test image remain open.' 'Experimentalist: a project name.' ''; do
  if printf '%s\n' "$text" | image_test_warning; then bad "missing card warning accepted: $text"; else ok "no card warning: $text"; fi
done
for kind in "0 0" "1 0" "0 1"; do
  set -- $kind
  notes_blocks 0 0 "$1" 0 0 0 "$2" <deploy/image/README-rk3566.txt.in | image_test_warning && ok "RK3566 notes have a clear warning (generic=$1 defaultfdt=$2)" || bad "RK3566 warning missing (generic=$1 defaultfdt=$2)"
done
# armGBA on a card (02.12.2026: every card built with --armgba failed the image check's "exactly the expected files", because
# the list did not know cores/armgba*): the expected lines come from the staged SHA256SUMS (as armgba-files.sh writes it:
# "./NAME" for the folder's files, "../armgba_libretro.so" for the core), nothing else and nothing outside the folder.
T=$(mktemp -d)
mkdir -p "$T/cores/armgba"; : >"$T/cores/armgba_libretro.so"; : >"$T/cores/armgba/LICENSE"; : >"$T/cores/armgba/SOURCE-OFFER.txt"
(cd "$T/cores/armgba" && { find . -type f ! -name SHA256SUMS | LC_ALL=C sort | xargs sha256sum; sha256sum ../armgba_libretro.so; } >SHA256SUMS)
want="755 0:0 d ./pocket-ui/releases/9.9/cores
755 0:0 f ./pocket-ui/releases/9.9/cores/armgba_libretro.so
755 0:0 d ./pocket-ui/releases/9.9/cores/armgba
644 0:0 f ./pocket-ui/releases/9.9/cores/armgba/SHA256SUMS
644 0:0 f ./pocket-ui/releases/9.9/cores/armgba/LICENSE
644 0:0 f ./pocket-ui/releases/9.9/cores/armgba/SOURCE-OFFER.txt"
[ "$(sh scripts/armgba-files.sh --expected 9.9 "$T/cores" 2>/dev/null)" = "$want" ] && grep -q 'armgba-files.sh --expected "$V"' scripts/image/check-h700.sh \
  && ok "armGBA: the image check expects the core, its folder and exactly the files its SHA256SUMS names" || bad "armGBA expected list"
# hakuX (Xbox): non-Xbox families refuse --hakux at CLI parsing; hakux-files.sh --check and --expected work on a valid bundle.
for fam in H700 RK3566 RK3566A RK3326 RK3576 SM4450; do
  sh scripts/make-image-family.sh --family "$fam" --hakux "$T" >/dev/null 2>&1 \
    && bad "--hakux accepted for non-Xbox family $fam" || ok "$fam image builder refuses --hakux"
done
mkdir -p "$T/hk-in/licenses" "$T/hk-stage/licenses"
printf '\177ELFfake' >"$T/hk-in/hakux_libretro.so"
printf 'gpl\n' >"$T/hk-in/licenses/COPYING"
! sh scripts/hakux-files.sh "$T/hk-in" "$T/hk-out" >/dev/null 2>&1 \
  && ok "hakux-files.sh refuses an unpinned hakux_libretro.so" || bad "hakux-files.sh accepted unpinned .so"
printf '\177ELFfake' >"$T/hk-stage/hakux_libretro.so"
cp deploy/hakux/hakux_libretro.info deploy/hakux/SOURCE.txt "$T/hk-stage/"
printf 'gpl\n' >"$T/hk-stage/licenses/COPYING"
(cd "$T/hk-stage" && find . -type f ! -name SHA256SUMS | LC_ALL=C sort | xargs sha256sum >SHA256SUMS)
! sh scripts/hakux-files.sh --check "$T/hk-stage" >/dev/null 2>&1 \
  && sh scripts/hakux-files.sh --expected 9.9 "$T/hk-stage" | grep -qx '755 0:0 f ./pocket-ui/releases/9.9/hakux/hakux_libretro.so' \
  && ok "hakux-files.sh --check enforces pinned digest and --expected emits expected lines" || bad "hakux-files.sh --check/--expected"
! grep -Eq 'awk .*\{[0-9]' scripts/hakux-files.sh \
  && ok "hakux-files.sh uses no regex interval in awk (portable to older mawk)" || bad "hakux-files.sh awk uses regex interval"
if command -v mawk >/dev/null 2>&1; then
  mkdir -p "$T/mawk-bin" && ln -sf "$(command -v mawk)" "$T/mawk-bin/awk"
  PATH="$T/mawk-bin:$PATH" sh scripts/hakux-files.sh --expected 9.9 "$T/hk-stage" | grep -qx '755 0:0 f ./pocket-ui/releases/9.9/hakux/hakux_libretro.so' \
    && ok "hakux-files.sh reads pinned digest under mawk" || bad "hakux-files.sh failed under mawk"
fi
rm -rf "$T"
exit $fail
