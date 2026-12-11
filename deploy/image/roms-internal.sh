#!/bin/sh
# pocket-ui SD image, RK3566A (AURKNIX base) only: runs right after automount at every start and after every card change
# (drop-in rocknix-automount-roms.conf, ExecStartPost).
# ROCKNIX's automount, when it finds no games partition, shows /storage/games-internal/roms as /storage/roms and makes the
# system folders there (/usr/config/system-dirs.conf, about 130 of them): every other pocket-ui card gets them that way.
# AURKNIX rewrote automount (20261125): it only uses a partition of its own, and without one it leaves /storage/roms an
# empty folder and makes no system folders at all. This card has no games partition (STORAGE fills the card,
# pins-rk3566a.sh leaves resize_storage_10G off), so this does ROCKNIX's step. Anything automount did mount on
# /storage/roms (a card in the second slot, an ArkOS card through games-card.sh) is left alone.
# Never fails the unit. Tests: deploy/image/test-mount-storage.sh. The PU_ names are for those tests only.
MOUNTS=${PU_MOUNTS:-/proc/mounts}
ROMS=${PU_ROMS:-/storage/roms}
INT=${PU_INTERNAL:-/storage/games-internal}
DIRS=${PU_DIRS:-/usr/config/system-dirs.conf}
grep -q " $ROMS " "$MOUNTS" && exit 0
mkdir -p "$INT/roms" && mount --bind "$INT/roms" "$ROMS"
[ -e "$DIRS" ] && systemd-tmpfiles --create "$DIRS" >/dev/null 2>&1
exit 0
