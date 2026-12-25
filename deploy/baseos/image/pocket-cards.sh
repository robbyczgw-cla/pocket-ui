#!/bin/sh
# pocket-ui on BaseOS with two cards: runs before the frontend (the SD card image's hook, installed as
# /usr/share/baseos/pocket-cards.sh), right after BaseOS mounted the frontend card on /mnt/sdcard and before anything starts.
#
# BaseOS mounts a readable TF2 on /mnt/sdcard whenever one is in, also a card that holds only games: then there is no
# frontend on /mnt/sdcard and BaseOS waits with "ADD FRONTEND TO SD CARD", while pocket-ui sits unused on TF1. This hook keeps
# BaseOS's choice whenever TF2 has a frontend of its own (or an installer for one), and otherwise, when TF1 holds pocket-ui
# (or the image's first-boot install is still due), puts TF1 back on /mnt/sdcard and mounts TF2 beside it. It writes where
# TF2 went to a file in /run; pocket-ui's start script then reads games and saves from TF2 and keeps its settings on TF1.
# Anything that does not work out leaves the cards as BaseOS mounted them.
#
# Plain sh (BusyBox 1.36.1 ash). Test hooks: POCKET_CARDS_* variables move every path and command.
SD=${POCKET_CARDS_SD:-/mnt/sdcard}
TF1=${POCKET_CARDS_TF1:-/dev/mmcblk0p7}
TF2=${POCKET_CARDS_TF2:-/dev/mmcblk1p1}
TF2_P2=${POCKET_CARDS_TF2_P2:-/dev/mmcblk1p2}
DIR=${POCKET_CARDS_DIR:-/run/pocket-tf2}
PEEK=${POCKET_CARDS_PEEK:-/run/pocket-tf1-peek}
MARK=${POCKET_CARDS_MARK:-/run/pocket-ui-tf2}
ROCKNIX_DIR=${POCKET_CARDS_ROCKNIX_DIR:-/run/pocket-rocknix-tf2}
ROCKNIX_MARK=${POCKET_CARDS_ROCKNIX_MARK:-/run/pocket-ui-rocknix-tf2}
MOUNTS=${POCKET_CARDS_MOUNTS:-/proc/mounts}
MOUNT=${POCKET_CARDS_MOUNT:-/bin/mount}
UMOUNT=${POCKET_CARDS_UMOUNT:-/bin/umount}
SEED=${POCKET_CARDS_SEED:-/usr/share/baseos/pocket-seed.tgz}
SEEDED=${POCKET_CARDS_SEEDED:-/data/pocket-seed/installed}

say() {
  up=; read -r up _ </proc/uptime 2>/dev/null || :
  line="${up:-?} pocket-ui cards: $*"
  if [ -n "${POCKET_CARDS_LOG:-}" ]; then
    printf '%s\n' "$line" 2>/dev/null >>"$POCKET_CARDS_LOG" || :
  else
    echo "$line"
  fi
}

# Only stop the player reading TF1's start sound. Its parent releases the mount.
release_system() {
  for tick in 1 2 3 4; do
    grep -q ' /mnt/system ' "$MOUNTS" || return 0
    if [ "$tick" = 4 ]; then
      for proc in "${POCKET_CARDS_PROC:-/proc}"/[0-9]*; do
        [ -r "$proc/comm" ] && read -r name <"$proc/comm" && [ "$name" = aplay ] || continue
        tr '\000' '\n' <"$proc/cmdline" | grep -Fxq /mnt/system/startup_sound.wav || continue
        kill -TERM "${proc##*/}" 2>/dev/null || :
      done
    fi
    "${POCKET_CARDS_SLEEP:-/bin/sleep}" 1
  done
  ! grep -q ' /mnt/system ' "$MOUNTS"
}

# The vendor exFAT driver can damage FAT32 even if the VFAT mount failed.
mount_card() { # device, folder, optional access
  "$MOUNT" -t vfat -o "${3:-rw},utf8,noatime,shortname=mixed" "$1" "$2" 2>/dev/null ||
    { cmp -s -n 53 "$1" /dev/zero 11 &&
      "$MOUNT" -t exfat -o "${3:-rw},noatime" "$1" "$2" 2>/dev/null; }
}
# BaseOS's frontend order (frontend-session), its installer triggers included: a card with any of them is a frontend card.
has_frontend() { # folder
  for entry in System/frontend System/launch_frontend.sh System/slot .system/h700/paks/MinUI.pak/launch.sh \
    spruce/scripts/runtime.sh MinUI.zip; do
    [ -e "$1/$entry" ] && return 0
  done
  for z in "$1"/*.pakz; do [ -e "$z" ] && return 0; done
  return 1
}
ours() { # folder: pocket-ui's launcher, or the image's install of it still to come
  { [ -f "$1/pocket-ui/app/start.sh" ] && grep -q pocket-ui "$1/System/launch_frontend.sh" 2>/dev/null; } ||
    { [ -f "$SEED" ] && [ ! -e "$SEEDED" ] && ! has_frontend "$1"; }
}
# A 2-partition ROCKNIX SD card has KERNEL or SYSTEM regular files on p1 (and no BaseOS frontend) plus ext4 storage on p2.
# Use -f (never -e): FAT32 and exFAT are case-insensitive, so a System/ directory on a regular TF2 games card must never match SYSTEM.
is_rocknix_boot() { # p1 folder
  [ -f "$1/KERNEL" ] || [ -f "$1/SYSTEM" ]
}
# The ROCKNIX boot partition back in BaseOS's place: read-only, nothing may be written beside its KERNEL and SYSTEM.
mount_boot_ro() { # device, folder
  mount_card "$1" "$2" ro
}
# ROCKNIX's p1 off the games folder for good when nothing takes its place and it did not turn read-only: mounted again
# read-only, else gone, else covered by an empty read-only folder.
never_writable() {
  [ -n "$writable" ] || return 0
  if "$UMOUNT" "$SD" 2>/dev/null; then
    mount_boot_ro "$TF2" "$SD" || say "ROCKNIX TF2 did not mount again read-only"
  else
    "$MOUNT" -t tmpfs -o ro,size=4k pocket-none "$SD" 2>/dev/null || say "$SD could not be covered"
  fi
}
drop_storage() {
  [ -n "$storage" ] || return 0
  "$UMOUNT" "$ROCKNIX_DIR" 2>/dev/null || :
  rmdir "$ROCKNIX_DIR" 2>/dev/null || :
}

rm -f "$MARK" "$ROCKNIX_MARK"
# BaseOS only tries FAT and exFAT. Ask the two Linux drivers explicitly.
if grep -q "^$TF1 $SD " "$MOUNTS"; then
  [ -b "$TF2" ] || [ -f "$TF2" ] || exit 0
  grep -q "^$TF2 " "$MOUNTS" && exit 0
  mkdir -p "$DIR" || exit 0
  if "$MOUNT" -t ext4 -o rw,noatime "$TF2" "$DIR" 2>/dev/null ||
     "$MOUNT" -t f2fs -o rw,noatime "$TF2" "$DIR" 2>/dev/null; then
    echo "$DIR" >"$MARK"
    say "TF2 mounted beside TF1 at $DIR"
  else
    rmdir "$DIR" 2>/dev/null || :
  fi
  exit 0
fi
grep -q "^$TF2 $SD " "$MOUNTS" 2>/dev/null || exit 0
has_frontend "$SD" && exit 0
# ROCKNIX's p1 turns read-only before anything else is tried: whatever fails from here on, nothing is written beside its
# KERNEL and SYSTEM.
rocknix= writable=
if is_rocknix_boot "$SD"; then
  rocknix=1
  "$MOUNT" -o remount,ro "$SD" 2>/dev/null || writable=1
fi
[ -b "$TF1" ] || [ -n "${POCKET_CARDS_TEST:-}" ] || { never_writable; exit 0; }

if ! release_system; then
  say "TF1 still busy on /mnt/system: cards left as BaseOS chose"
  never_writable
  exit 0
fi
mkdir -p "$PEEK" || { never_writable; exit 0; }
if ! mount_card "$TF1" "$PEEK"; then
  say "TF2 has no frontend, and TF1 ($TF1) does not mount: cards left as BaseOS chose"
  never_writable
  exit 0
fi
if ! ours "$PEEK"; then
  "$UMOUNT" "$PEEK" 2>/dev/null
  rmdir "$PEEK" 2>/dev/null || :
  never_writable
  exit 0
fi
# ROCKNIX boot card in TF2: p1 holds its KERNEL and SYSTEM and is never a games card, so every way through this block ends
# here (exit 0, no MARK) with TF1 on $SD, or with p1 there read-only. Its ext4 storage on p2 is mounted strictly read-only at ROCKNIX_DIR for migration
# (noload: the journal is never replayed, so not one block of that card is written). Without a p2 that mounts (missing,
# damaged, an ext4 this kernel can't read) pocket-ui runs from TF1 alone.
if [ -n "$rocknix" ]; then
  storage= stuck=
  if [ -b "$TF2_P2" ] || [ -n "${POCKET_CARDS_ROCKNIX_TEST:-}" ]; then
    mkdir -p "$ROCKNIX_DIR"
    if "$MOUNT" -t ext4 -o ro,noload,noatime "$TF2_P2" "$ROCKNIX_DIR" 2>/dev/null; then
      storage=1
    else
      rmdir "$ROCKNIX_DIR" 2>/dev/null || :
    fi
  fi
  if ! "$UMOUNT" "$SD" 2>/dev/null; then
    if "$MOUNT" -o remount,ro "$SD" 2>/dev/null; then
      say "ROCKNIX TF2 ($SD) is busy: cards left as BaseOS chose, set read-only"
      drop_storage
      "$UMOUNT" "$PEEK" 2>/dev/null || :
      rmdir "$PEEK" 2>/dev/null || :
      exit 0
    fi
    # Cover the busy partition. A detached mount could still be writable.
    stuck=1
    say "ROCKNIX TF2 is busy and writable: TF1 goes over it"
  fi
  if ! "$MOUNT" --move "$PEEK" "$SD" 2>/dev/null; then
    "$UMOUNT" "$PEEK" 2>/dev/null || :
    if ! mount_card "$TF1" "$SD"; then
      say "TF1 did not mount on $SD: ROCKNIX TF2 back in its place, read-only"
      drop_storage
      rmdir "$PEEK" 2>/dev/null || :
      if [ -n "$stuck" ]; then
        # Still writable below: an empty read-only folder covers it.
        "$MOUNT" -o remount,ro "$SD" 2>/dev/null || "$MOUNT" -t tmpfs -o ro,size=4k pocket-none "$SD" 2>/dev/null ||
          say "$SD could not be covered"
        exit 0
      fi
      mount_boot_ro "$TF2" "$SD" || say "TF2 did not mount again either"
      exit 0
    fi
  fi
  rmdir "$PEEK" 2>/dev/null || :
  if [ -n "$storage" ]; then
    echo "$ROCKNIX_DIR" >"$ROCKNIX_MARK"
    say "TF2 is a ROCKNIX SD card: pocket-ui runs from TF1 ($SD), ROCKNIX storage mounted read-only at $ROCKNIX_DIR"
  else
    say "TF2 is a ROCKNIX SD card whose storage ($TF2_P2) does not mount: pocket-ui runs from TF1 ($SD), TF2 left alone"
  fi
  exit 0
fi
# Fast way: move the mounts instead of unmounting and mounting both cards again (each umount waits for the kernel,
# ~60 ms on the H700): TF2 from /mnt/sdcard to its own folder, then TF1 from the look onto /mnt/sdcard.
mkdir -p "$DIR"
if "$MOUNT" --move "$SD" "$DIR" 2>/dev/null; then
  if "$MOUNT" --move "$PEEK" "$SD" 2>/dev/null; then
    rmdir "$PEEK" 2>/dev/null || :
    echo "$DIR" >"$MARK"
    say "TF2 has games only: pocket-ui runs from TF1 ($SD), games and saves from TF2 ($DIR)"
    exit 0
  fi
  # TF1 did not move: TF2 back to where BaseOS put it, then the old way. If TF2 does not move back either, it stays
  # beside and TF1 gets a fresh mount on /mnt/sdcard (never an empty /mnt/sdcard).
  if ! "$MOUNT" --move "$DIR" "$SD" 2>/dev/null; then
    "$UMOUNT" "$PEEK" 2>/dev/null
    rmdir "$PEEK" 2>/dev/null || :
    if mount_card "$TF1" "$SD"; then
      echo "$DIR" >"$MARK"
      say "TF2 has games only: pocket-ui runs from TF1 ($SD), games and saves from TF2 ($DIR)"
    else
      say "TF2 stuck on $DIR and TF1 did not mount on $SD: TF2 mounted there again"
      mount_card "$TF2" "$SD" || say "TF2 did not mount again either"
    fi
    exit 0
  fi
fi
"$UMOUNT" "$PEEK" || { say "could not release TF1 after the look: cards left as BaseOS chose"; exit 0; }
rmdir "$PEEK" 2>/dev/null || :

if ! "$UMOUNT" "$SD"; then
  say "TF2 is busy on $SD: cards left as BaseOS chose"
  exit 0
fi
if ! mount_card "$TF1" "$SD"; then
  say "TF1 did not mount on $SD: TF2 back in its place"
  mount_card "$TF2" "$SD" || say "TF2 did not mount again either"
  exit 0
fi
mkdir -p "$DIR"
if mount_card "$TF2" "$DIR"; then
  echo "$DIR" >"$MARK"
  say "TF2 has games only: pocket-ui runs from TF1 ($SD), games and saves from TF2 ($DIR)"
else
  say "pocket-ui runs from TF1 ($SD); TF2 did not mount beside it, so games and saves come from TF1"
fi
exit 0
