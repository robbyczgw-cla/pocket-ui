#!/bin/bash
# Tests of scripts/image/first-boot-sim.sh with stand-in systems (a folder laid out like SYSTEM, no squashfs, no root):
# a ROCKNIX-like automount with the internal fallback passes; one without it (AURKNIX 20261125: 0 folders, the Pocket 1
# test1 card) fails, and passes again with a drop-in that does ROCKNIX's step; an automount that touches the games or stacks
# its mounts fails; a GAMES drive shows its own roms. Every card runs the repository's mount-storage.sh (the seed) and
# games-card.sh with its drop-in, as the images do.
#   bash scripts/image/test-first-boot-sim.sh
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
SIM=$ROOT/scripts/image/first-boot-sim.sh
T=$(mktemp -d "${TMPDIR:-/tmp}/fbsim-test.XXXXXX"); trap 'rm -rf "$T"' EXIT
fails=0
check() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; sed 's/^/    | /' "$T/out" | head -8; fails=$((fails + 1)); fi; }

system() { # dir automount-body
  local d=$1
  mkdir -p "$d/usr/bin" "$d/usr/config" "$d/usr/lib/systemd/system" "$d/usr/lib/tmpfiles.d" "$d/etc"
  printf 'OS_NAME="ROCKNIX"\nHW_DEVICE="H700"\n' >"$d/etc/os-release"
  printf '[Service]\nType=oneshot\nExecStart=/usr/bin/automount\n' >"$d/usr/lib/systemd/system/rocknix-automount.service"
  printf 'd /storage/roms 0777 root root - -\nd /var/run/x 0755 root root - -\n' >"$d/usr/lib/tmpfiles.d/z_01_rocknix.conf"
  for s in gba snes psx nes bios; do printf 'd /storage/roms/%s 0755 root root - -\n' $s; done >"$d/usr/config/system-dirs.conf"
  echo 'd /storage/roms/gba/media 0755 root root - -' >>"$d/usr/config/system-dirs.conf"   # deeper ones don't count
  { echo '#!/bin/bash'; echo '. /etc/profile'; echo "$2"; } >"$d/usr/bin/automount"; chmod 755 "$d/usr/bin/automount"
}
FALLBACK='/usr/bin/busybox mountpoint -q /storage/roms && /usr/bin/busybox umount -f /storage/roms
mkdir -p /storage/games-internal/roms
/usr/bin/busybox mount --bind /storage/games-internal/roms /storage/roms
systemd-tmpfiles --create /usr/config/system-dirs.conf >/dev/null 2>&1'
storage() { # dir: STORAGE as an image leaves it, with the seed and the games-card drop-in
  local s=$1 d=$1/.pocket-seed/.config/system.d/rocknix-automount.service.d
  mkdir -p "$s/pocket-ui" "$d" "$s/.pocket-seed/.config/system.d/essway.service.d"
  : >"$s/.please_resize_me"; echo '[Service]' >"$s/.pocket-seed/.config/system.d/essway.service.d/10-pocket-ui.conf"
  cp "$ROOT/deploy/image/games-card.sh" "$s/pocket-ui/"; chmod 755 "$s/pocket-ui/games-card.sh"
  cp "$ROOT/deploy/image/rocknix-automount-games-card.conf" "$d/20-pocket-games-card.conf"
}
flash() { mkdir -p "$1"; cp "$ROOT/deploy/image/mount-storage.sh" "$1/"; }
run() { # name [args]
  local n=$1; shift
  bash "$SIM" "$T/$n/sys" "$T/$n/storage" "$T/$n/flash" "$T/$n/work" "$@" >"$T/out" 2>&1; echo $? >"$T/rc"; cp "$T/out" "$T/$n.out"; }
has() { grep -q -- "$1" "$T/out"; }
rc() { [ "$(cat "$T/rc")" = "$1" ]; }

system "$T/rocknix/sys" "$FALLBACK"; storage "$T/rocknix/storage"; flash "$T/rocknix/flash"
run rocknix
check "ROCKNIX-like automount (internal fallback): every folder of system-dirs.conf, games kept, one mount" \
  'rc 0 && has "shows all 5 system folders of system-dirs.conf in /storage/roms (roms = games-internal/roms)" && has "bytes unchanged after each, one mount"'
check "the image itself is not touched (STORAGE is copied)" '[ -e "$T/rocknix/storage/.please_resize_me" ] && [ -d "$T/rocknix/storage/.pocket-seed" ] && [ ! -e "$T/rocknix/storage/roms" ]'
check "the seed was moved into place by the repository's mount-storage.sh" 'w=$(ls -d "$T"/rocknix/work/first-boot.*); [ -f "$w/root/storage/.config/system.d/rocknix-automount.service.d/20-pocket-games-card.conf" ] && [ ! -d "$w/root/storage/.pocket-seed" ]'
mkdir -p "$T/keep"; echo mine >"$T/keep/file"
bash "$SIM" "$T/rocknix/sys" "$T/rocknix/storage" "$T/rocknix/flash" "$T/keep" >"$T/out" 2>&1
check "WORK is never emptied: an existing folder keeps its files (review P0)" '[ "$(cat "$T/keep/file")" = mine ] && [ -n "$(ls -d "$T"/keep/first-boot.* 2>/dev/null)" ]'

system "$T/aurknix/sys" 'log "$0" "No game partition is available; leaving /storage/roms unmounted."'; storage "$T/aurknix/storage"; flash "$T/aurknix/flash"
run aurknix
check "automount without the fallback (Pocket 1 test1): 0 folders is a FAIL that says why" 'rc 1 && has "^FAIL first start: a fresh card shows 0 of the 5 system folders" && has "missing: .*gba" && has "leaving .*roms unmounted"'

cp -a "$T/aurknix" "$T/fixed"; rm -rf "$T/fixed/work"
d=$T/fixed/storage/.pocket-seed/.config/system.d/rocknix-automount.service.d
printf '[Service]\nExecStartPost=-/storage/pocket-ui/roms-internal.sh\n' >"$d/30-pocket-roms.conf"
cat >"$T/fixed/storage/pocket-ui/roms-internal.sh" <<'EOF'
#!/bin/sh
grep -q " /storage/roms " /proc/mounts && exit 0
mkdir -p /storage/games-internal/roms && mount --bind /storage/games-internal/roms /storage/roms
[ -e /usr/config/system-dirs.conf ] && systemd-tmpfiles --create /usr/config/system-dirs.conf >/dev/null 2>&1
exit 0
EOF
chmod 755 "$T/fixed/storage/pocket-ui/roms-internal.sh"
run fixed
check "the same automount with a drop-in that does ROCKNIX's step (Pocket 1 test2): passes" 'rc 0 && has "shows all 5 system folders" && has "one mount"'
chmod 644 "$T/fixed/storage/pocket-ui/roms-internal.sh"; run fixed
check "a 0644 drop-in script fails as on the device, its mode is kept (review P2)" 'rc 1 && has "shows 0 of the 5"'
chmod 755 "$T/fixed/storage/pocket-ui/roms-internal.sh"
cp -a "$T/fixed" "$T/failed"; rm -rf "$T/failed/work"; echo 'exit 1' >>"$T/failed/sys/usr/bin/automount"
sed -i 's/^ExecStart=\/usr\/bin\/automount$/ExecStart=\/usr\/bin\/automount/' "$T/failed/sys/usr/lib/systemd/system/rocknix-automount.service"
rm "$T/failed/storage/.pocket-seed/.config/system.d/rocknix-automount.service.d/20-pocket-games-card.conf"
run failed
check "ExecStart failing (no -): the unit fails, its ExecStartPost fallback does not run (review P1)" 'rc 1 && has "rocknix-automount.service failed (exit 1)" && has "shows 0 of the 5"'

system "$T/wipe/sys" "$FALLBACK
rm -f /storage/roms/gba/*.gba"; storage "$T/wipe/storage"; flash "$T/wipe/flash"
run wipe
check "an automount that removes a game: FAIL card with games changed" 'rc 1 && has "^FAIL first start: a card with games changed at start 2"'
system "$T/odd/sys" "$FALLBACK
rmdir /storage/roms/snes; mkdir -p /storage/roms/snes-old"; storage "$T/odd/storage"; flash "$T/odd/flash"
run odd
check "a missing folder is not hidden by another one (snes gone, snes-old there: review P1)" 'rc 1 && has "shows 4 of the 5" && has "missing: snes"'
system "$T/once/sys" "$FALLBACK
[ -e /storage/.sim-boot2 ] || { touch /storage/.sim-boot2; exit 0; }
[ -e /storage/.sim-boot3 ] || { touch /storage/.sim-boot3; /usr/bin/busybox umount /storage/roms; }"; storage "$T/once/storage"; flash "$T/once/flash"
run once
check "a change at one start only is caught there, not hidden by the next (review P1)" 'rc 1 && has "changed at start"'

system "$T/stack/sys" "$FALLBACK
/usr/bin/busybox mount --bind /storage/games-internal/roms /storage/roms"; storage "$T/stack/storage"; flash "$T/stack/flash"
run stack
check "an automount that binds twice in one start: FAIL mounts stacked" 'rc 1 && has "^FAIL first start: start 1: 2 mounts stacked on /storage/roms"'

system "$T/games/sys" 'if [ ! -e /storage/.please_resize_me ] && blkid | grep -q "LABEL=\"GAMES\""; then
  mkdir -p /storage/games-external; /usr/bin/busybox mountpoint -q /storage/roms && /usr/bin/busybox umount /storage/roms
  /usr/bin/busybox mountpoint -q /storage/games-external || /usr/bin/busybox mount /dev/mmcblk0p3 /storage/games-external
  [ -e "/dev/mmcblk0p3" ] || exit 1
  mkdir -p /storage/games-external/roms; /usr/bin/busybox mount --bind /storage/games-external/roms /storage/roms
  systemd-tmpfiles --create /usr/config/system-dirs.conf; exit 0
fi'; storage "$T/games/storage"; flash "$T/games/flash"
run games --games-drive
check "a GAMES model whose hook does not bind games-first-start.sh: FAIL (the card would grow STORAGE: review P1)" 'rc 1 && has "did not put games-first-start.sh over fs-resize"'
printf '#!/bin/sh\n' >"$T/games/flash/games-first-start.sh"; run games --games-drive
check "games-first-start.sh on the FAT, bound by the hook: roms/ on the GAMES drive, all folders, games kept" 'rc 0 && has "roms = games-external/roms" && has "shows all 5" && has "is the GAMES drive" && has "bytes unchanged"'
system "$T/gint/sys" "$FALLBACK"; storage "$T/gint/storage"; flash "$T/gint/flash"; printf '#!/bin/sh\n' >"$T/gint/flash/games-first-start.sh"
run gint --games-drive
check "a GAMES card whose automount shows STORAGE's roms instead: FAIL (review P1)" 'rc 1 && has "has a GAMES drive, but /storage/roms is"'

mkdir -p "$T/bad/sys"; storage "$T/bad/storage"; flash "$T/bad/flash"
run bad
check "a SYSTEM without automount/system-dirs.conf/the unit is a FAIL, not a pass" 'rc 1 && has "SYSTEM lacks"'

[ $fails = 0 ] && echo "test-first-boot-sim: all passed" || { echo "test-first-boot-sim: $fails failed"; exit 1; }
