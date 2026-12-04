#!/bin/bash
# The first start of a pocket-ui card, simulated without root, a loop device or the card's hardware: do the system folders
# appear under /storage/roms, and does a card with games stay exactly as it was over the next starts? (01.12.2026: the
# Pocket 1 test1 card came up with 0 folders in roms/: AURKNIX's own automount makes them only on a games partition, and our
# card had none. No check looked at it; a loop-card run found it.)
#   scripts/image/first-boot-sim.sh SYSTEM STORAGE_DIR FLASH_DIR WORK [--games-drive]
# SYSTEM: the card's squashfs, or a folder laid out like it (the tests): its own automount, system-dirs.conf,
# rocknix-automount.service, os-release and usr/lib/tmpfiles.d are taken from it.
# STORAGE_DIR: STORAGE as the image has it (debugfs rdump), never changed: copied into WORK. FLASH_DIR: the FAT files the
# start reads (mount-storage.sh, resize_storage_*G, games-first-start.sh). --games-drive: the first start makes a GAMES drive.
# What runs, in the order of a start: the initramfs hook (/flash/mount-storage.sh, the seed), the first boot's resize
# (STORAGE fills a 16 GB card; a GAMES drive when the card makes one), then rocknix-automount.service exactly as its unit and
# the seed's drop-ins say (ExecStart, ExecStartPost), with the family's own /usr/bin/automount and our STORAGE scripts.
# Their paths move into WORK (sed), and mount/umount/mountpoint/blkid/systemd-tmpfiles are stand-ins over a mount table:
# a mount is a symlink swap, so what a script writes through /storage/roms lands where the real mount would put it.
# Not real: the kernel's mounts (bind/overlay semantics beyond "this folder shows that one"), systemd's ordering, fs-resize
# itself (its result is laid out), exFAT/ext4 behaviour. ~10-30 s. Exit 1 when roms/ has fewer folders than system-dirs.conf names
# or a card with games changes. Tests: scripts/image/test-first-boot-sim.sh. check-h700.sh runs it on every family's card.
set -u
SYSTEM=${1:?SYSTEM}; SRC=${2:?STORAGE_DIR}; FLSRC=${3:?FLASH_DIR}; W=${4:?WORK}; GAMESDRIVE=0
[ "${5:-}" != --games-drive ] || GAMESDRIVE=1
fails=0
ok() { echo "ok   first start: $*"; }
bad() { echo "FAIL first start: $*"; fails=$((fails + 1)); }
case $W in */storage* | */run/* | */flash*) echo "FAIL first start: WORK must not contain /storage, /run/ or /flash ($W)"; exit 1 ;; esac
# WORK is never emptied: everything goes into a fresh folder of our own below it (review P0: WORK could be an extraction folder)
mkdir -p "$W" && W=$(mktemp -d "$(cd "$W" && pwd)/first-boot.XXXXXX") || { echo "FAIL first start: cannot make a work folder in ${4}"; exit 1; }
case $W in */storage* | */run/* | */flash*) echo "FAIL first start: work folder $W contains /storage, /run/ or /flash"; exit 1 ;; esac
R=$W/root; S=$R/storage; F=$R/flash
mkdir -p "$R/usr/bin" "$F" "$W/bin" "$W/dev" "$W/fs" "$W/sysblock/mmcblk0/device" "$W/run" "$W/log" "$W/var-media" "$W/under" "$W/sys"
cp -a "$SRC" "$S" 2>/dev/null || { mkdir -p "$S"; cp -a "$SRC/." "$S/"; }
cp -a "$FLSRC/." "$F/"
chmod -R a+x "$F" 2>/dev/null   # /flash is FAT: every file is executable as ROCKNIX mounts it (mcopy leaves 0644)
# one pass over the squashfs (each -cat reads its index again: ~1 s a file)
if [ ! -d "$SYSTEM" ]; then
  unsquashfs -q -f -d "$W/system" "$SYSTEM" usr/bin/automount usr/config/system-dirs.conf usr/lib/systemd/system/rocknix-automount.service \
    etc/os-release usr/lib/os-release usr/lib/tmpfiles.d >/dev/null 2>&1
  SYSTEM=$W/system
fi
syscat() { if [ -L "$SYSTEM/$1" ] && [ "$1" = etc/os-release ]; then cat "$SYSTEM/usr/lib/os-release"; else cat "$SYSTEM/$1"; fi; }
sysls() { (cd "$SYSTEM" && ls -d "$1"/*.conf 2>/dev/null); }
for p in usr/bin/automount usr/config/system-dirs.conf usr/lib/systemd/system/rocknix-automount.service etc/os-release; do
  mkdir -p "$W/sys/$(dirname $p)"; syscat "$p" >"$W/sys/$p" 2>/dev/null || rm -f "$W/sys/$p"
done
CONF=$W/sys/usr/config/system-dirs.conf
[ -s "$W/sys/usr/bin/automount" ] && [ -s "$CONF" ] && [ -s "$W/sys/usr/lib/systemd/system/rocknix-automount.service" ] ||
  { bad "SYSTEM lacks usr/bin/automount, usr/config/system-dirs.conf or rocknix-automount.service"; exit 1; }
touch "$W/sys/etc/os-release"
# the system's own tmpfiles (systemd-tmpfiles-setup before the service): only what they make below /storage matters here
mkdir -p "$W/sys/tmpfiles"
for p in $(sysls usr/lib/tmpfiles.d); do
  syscat "$p" 2>/dev/null | awk '$2 ~ /^\/storage(\/|$)/' >"$W/sys/tmpfiles/${p##*/}"
done
want=$(awk '$1 ~ /^[dD]$/ && $2 ~ /^\/storage\/roms\/[^\/]+\/?$/' "$CONF" | wc -l)

# ---- the card: 16 GB, p1 FAT (/flash), p2 STORAGE (/storage), p3 GAMES (exFAT) when the first start makes one
GB16=15558144
# GAMES: AURKNIX's own fs-resize makes it (resize_storage_*G on the FAT); on our cards only when the initramfs hook really put
# games-first-start.sh over fs-resize (decided after the first hook run, below: review P1); --games-drive says the model must have one.
GAMES=0; ls "$F" | grep -q '^resize_storage_[0-9]*G$' && GAMES=1
layout() {
{ echo "major minor  #blocks  name"; echo "179 0 $GB16 mmcblk0"; echo "179 1 2097152 mmcblk0p1"; echo "179 2 $((GAMES ? 10485760 : GB16 - 2113536)) mmcblk0p2"
  [ $GAMES = 0 ] || echo "179 3 $((GB16 - 12599296)) mmcblk0p3"; } >"$W/partitions"
echo $((GB16 * 2)) >"$W/sysblock/mmcblk0/size"; echo SD >"$W/sysblock/mmcblk0/device/type"; echo 1 >"$W/sysblock/mmcblk0/removable"
fatlabel=ROCKNIX; [ ! -s "$W/sys/etc/os-release" ] || fatlabel=$(sed -n 's/^OS_NAME="\{0,1\}\([A-Za-z]*\).*/\1/p' "$W/sys/etc/os-release" | head -n 1)
{ echo "/dev/mmcblk0p1 ${fatlabel:-ROCKNIX} vfat"; echo "/dev/mmcblk0p2 STORAGE ext4"; [ $GAMES = 0 ] || echo "/dev/mmcblk0p3 GAMES exfat"; } >"$W/blkid.tab"
for d in p1 p2 p3; do : >"$W/dev/mmcblk0$d"; done; : >"$W/dev/mmcblk0"
mkdir -p "$W/fs/mmcblk0p3"
}
BASE="/dev/mmcblk0p1 $F vfat ro,noatime 0 0
/dev/mmcblk0p2 $S ext4 rw,noatime 0 0"
echo "$BASE" >"$W/mounts"; : >"$W/under.tab"
mkdir -p "$W/sysroot/usr/lib/rocknix"; : >"$W/sysroot/usr/lib/rocknix/fs-resize"

# ---- stand-ins (PATH) and the shim every translated script sources first
cat >"$W/shim.sh" <<EOF
# first-boot-sim: /dev/<card> exists in the sandbox; the rest is the stand-ins on PATH
SIMW='$W'
function [ { local a=() x; for x in "\$@"; do case \$x in /dev/mmcblk*|/dev/sd[a-z]*|/dev/nvme*) x=\$SIMW/dev/\${x#/dev/} ;; esac; a+=("\$x"); done; builtin [ "\${a[@]}"; }
function test { [ "\$@" ]; }
function readlink { if [ "\${1:-}" = -f ] && [ "\${2:-}" = -- ]; then case \$3 in /dev/*) echo "\$3"; return 0 ;; esac; fi; command readlink "\$@"; }
export PATH='$W/bin':\$PATH
EOF
cat >"$W/bin/mount" <<EOF
#!/bin/bash
W='$W'; bind=0; src=; dst=; t=
while [ \$# -gt 0 ]; do case \$1 in --bind|-B|-o\ bind) bind=1 ;; -t) t=\$2; shift ;; -o) [ "\$2" != bind ] || bind=1; shift ;; -*) ;; *) if [ -z "\$src" ]; then src=\$1; else dst=\$1; fi ;; esac; shift; done
[ -n "\$dst" ] || exit 1
case \$src in overlay) echo "mount: overlay not simulated" >&2; exit 32 ;; esac
if [ \$bind = 1 ]; then tgt=\$src; [ -d "\$tgt" ] || exit 32; dev=\$(awk -v m="\$src" '\$2 == m { d = \$1 } END { print d }' "\$W/mounts"); dev=\${dev:-\$src}; t=none
else case \$src in /dev/*) tgt=\$W/fs/\${src#/dev/}; [ -d "\$tgt" ] || exit 32; t=\${t:-\$(awk -v d="\$src" '\$1 == d { print \$3 }' "\$W/blkid.tab")}; dev=\$src ;; *) exit 32 ;; esac; fi
[ -d "\$dst" ] || { echo "mount: \$dst: mount point does not exist" >&2; exit 32; }
dst=\${dst%/}; u=\$W/under/\$(date +%s%N); mv "\$dst" "\$u" && ln -s "\$tgt" "\$dst" || exit 32
echo "\$dev \$dst \${t:-auto} rw 0 0" >>"\$W/mounts"; echo "\$dst \$u" >>"\$W/under.tab"
EOF
cat >"$W/bin/umount" <<EOF
#!/bin/bash
W='$W'; a=
for x in "\$@"; do case \$x in -*) ;; *) a=\${x%/} ;; esac; done
[ -n "\$a" ] || exit 1
n=\$(awk -v a="\$a" '(\$1 == a || \$2 == a) && NR > 2 { n = NR } END { print n + 0 }' "\$W/mounts")
[ "\$n" != 0 ] || exit 32
m=\$(sed -n "\${n}p" "\$W/mounts" | cut -d' ' -f2)
u=\$(awk -v m="\$m" '\$1 == m { u = \$2 } END { print u }' "\$W/under.tab")
[ -n "\$u" ] && [ -L "\$m" ] || exit 32
rm -f "\$m" && mv "\$u" "\$m"
sed -i "\${n}d" "\$W/mounts"; k=\$(awk -v m="\$m" '\$1 == m { k = NR } END { print k }' "\$W/under.tab"); sed -i "\${k}d" "\$W/under.tab"
EOF
cat >"$W/bin/mountpoint" <<EOF
#!/bin/bash
for x in "\$@"; do case \$x in -*) ;; *) p=\${x%/} ;; esac; done
grep -q " \$p " '$W/mounts'
EOF
cat >"$W/bin/blkid" <<EOF
#!/bin/bash
T='$W/blkid.tab'; o=; s=; d=
while [ \$# -gt 0 ]; do case \$1 in -o) o=\$2; shift ;; -s) s=\$2; shift ;; -c) shift ;; -*) ;; *) d=\$1 ;; esac; shift; done
while read -r dev label type; do
  [ -z "\$d" ] || [ "\$d" = "\$dev" ] || continue
  case \$o in
    export) printf 'DEVNAME=%s\nLABEL=%s\nTYPE=%s\n' "\$dev" "\$label" "\$type" ;;
    value) case \$s in LABEL) echo "\$label" ;; TYPE) echo "\$type" ;; *) printf '%s\n%s\n' "\$label" "\$type" ;; esac ;;
    *) printf '%s: LABEL="%s" TYPE="%s"\n' "\$dev" "\$label" "\$type" ;;
  esac
done <"\$T"
EOF
cat >"$W/bin/systemd-tmpfiles" <<EOF
#!/bin/bash
for f in "\$@"; do case \$f in -*) continue ;; esac
  awk '\$1 ~ /^[dD]\$/ { print \$2 }' "\$f" | while read -r p; do mkdir -p "$R\$p" 2>/dev/null; done
done; exit 0
EOF
cat >"$W/bin/busybox" <<EOF
#!/bin/bash
c=\$1; shift; case \$c in mount|umount|mountpoint) exec '$W/bin/'\$c "\$@" ;; *) exec "\$c" "\$@" ;; esac
EOF
for t in modprobe lsmod fsck fsck.exfat fsck.vfat fsck.ext4 udevadm fsck_prompt; do printf '#!/bin/sh\nexit 0\n' >"$W/bin/$t"; done
chmod 755 "$W/bin/"*
cat >"$W/profile" <<EOF
CFG='$S/.config/system/configs/system.cfg'
get_setting() { sed -n "s/^\$1=//p" "\$CFG" 2>/dev/null | tail -n 1; }
set_setting() { mkdir -p "\${CFG%/*}" 2>/dev/null; echo "\$1=\$2" >>"\$CFG"; }
log() { shift; echo "automount: \$*" >>'$W/log/automount.log'; }
EOF

# Paths of the card into WORK; the shim goes in right after the #! line.
tr_paths() { sed -e "s#/storage#$S#g" -e "s#/proc/mounts#$W/mounts#g" -e "s#/proc/partitions#$W/partitions#g" \
  -e "s#/sys/class/block#$W/sysblock#g" -e "s#/run/#$W/run/#g" -e "s#/var/media#$W/var-media#g" -e "s#/var/log/#$W/log/#g" \
  -e "s#/usr/config/system-dirs.conf#$CONF#g" -e "s#/usr/bin/automount#$R/usr/bin/automount#g" -e "s#/usr/bin/busybox#busybox#g" \
  -e "s#/usr/sbin/fsck#fsck#g" -e "s#/usr/bin/fsck_prompt#fsck_prompt#g" -e "s#/etc/profile#$W/profile#g" \
  -e "s#/etc/os-release#$W/sys/etc/os-release#g" -e "s#\"/flash\"#\"$F\"#g" -e "s#/flash/#$F/#g" -e "s#/bin/sh -c#/bin/bash -c#g"; }
translate() { # file: in place, with the shim
  local t; t=$(mktemp "$W/tr.XXXXXX"); { head -n 1 "$1" | grep '^#!' | sed 's#^\#!.*#\#!/bin/bash#'; echo ". '$W/shim.sh'"; sed '1{/^#!/d}' "$1" | tr_paths; } >"$t"
  chmod --reference="$1" "$t"; mv "$t" "$1"; }   # the card's own mode: a 0644 script fails as on the device (review P2)
cp "$W/sys/usr/bin/automount" "$R/usr/bin/automount"; chmod --reference="$SYSTEM/usr/bin/automount" "$R/usr/bin/automount"; translate "$R/usr/bin/automount"

# ---- one start: the initramfs hook, then the service with its drop-ins
initramfs() {
  [ -f "$F/mount-storage.sh" ] || return 0
  ( disk=LABEL=STORAGE; mount_part() { :; }; progress() { :; }
    mount() { echo "mount $*" >>"$W/log/hook-mounts"; [ -e "${*: -1}" ]; }   # the hook's only mount: games-first-start.sh over fs-resize
    PU_STORAGE=$S PU_FLASH=$F PU_SYSROOT=$W/sysroot; . "$F/mount-storage.sh" ) >>"$W/log/initramfs.log" 2>&1
}
service() {
  local unit=$W/sys/usr/lib/systemd/system/rocknix-automount.service d=$S/.config/system.d/rocknix-automount.service.d f l
  : >"$W/exec.start"; : >"$W/exec.post"
  for f in "$unit" $(ls "$d"/*.conf 2>/dev/null | LC_ALL=C sort); do
    while IFS= read -r l; do
      case $l in
        ExecStart=) : >"$W/exec.start" ;;
        ExecStart=*) echo "${l#ExecStart=}" >>"$W/exec.start" ;;
        ExecStartPost=*) echo "${l#ExecStartPost=}" >>"$W/exec.post" ;;
      esac
    done <"$f"
  done
  # our STORAGE scripts as the drop-ins start them, with the card's paths moved
  for f in "$S"/pocket-ui/*.sh; do [ -f "$f" ] && ! grep -q "^\. '$W/shim.sh'" "$f" && translate "$f"; done
  # as systemd: a failing command without the "-" prefix fails the unit and nothing after it runs (review P1)
  local cmd ign rc
  for f in "$W/exec.start" "$W/exec.post"; do
    while IFS= read -r l; do
      ign=0; case $l in -*) ign=1; l=${l#-} ;; esac
      cmd=$(printf '%s\n' "$l" | tr_paths | sed 's/\$\$/$/g')
      ( cd "$W" && HOME=$S PATH="$W/bin:$PATH" bash -c ". '$W/shim.sh'; . '$W/profile'; $cmd" ) >>"$W/log/service.log" 2>&1; rc=$?
      if [ $rc != 0 ] && [ $ign = 0 ]; then echo "rocknix-automount.service failed (exit $rc): ${l}" >>"$W/log/unit-failed"; return 1; fi
    done <"$f"
  done
}
reboot_mounts() { while [ "$(wc -l <"$W/mounts")" -gt 2 ]; do m=$(tail -n 1 "$W/mounts" | cut -d' ' -f2); "$W/bin/umount" "$m" || break; done; rm -rf "$W/run"; mkdir -p "$W/run"; }
start() {
  reboot_mounts
  initramfs
  for f in "$W"/sys/tmpfiles/*.conf; do [ ! -s "$f" ] || "$W/bin/systemd-tmpfiles" --create "$f"; done
  service
}
snap() { (cd "$1" 2>/dev/null && { find . -printf '%y %p %s\n' | LC_ALL=C sort; find . -type f -print0 | LC_ALL=C sort -z | xargs -0 -r sha256sum; } | sha256sum); }
roms_mounts() { grep -c " $S/roms " "$W/mounts"; }

unit_ok() { [ ! -s "$W/log/unit-failed" ] || { bad "start $1: $(tail -n 1 "$W/log/unit-failed"); log: $(tail -n 2 "$W/log/service.log" | tr '\n' ' ')"; rm -f "$W/log/unit-failed"; }; }
one_mount() { local n; n=$(roms_mounts); [ "$n" -le 1 ] || bad "start $1: $n mounts stacked on /storage/roms"; }

# ---- first boot: the seed (and the GAMES drive's first start), the resize's result (no .please_resize_me), the service
initramfs
grep -q "games-first-start.sh" "$W/log/hook-mounts" 2>/dev/null && GAMES=1
[ "$GAMESDRIVE" = 0 ] || [ "$GAMES" = 1 ] || bad "this model makes a GAMES drive, but the initramfs hook did not put games-first-start.sh over fs-resize (the card would grow STORAGE instead)"
layout
rm -f "$S/.please_resize_me"
start; unit_ok 1; one_mount 1
names=$(awk '$1 ~ /^[dD]$/ && $2 ~ /^\/storage\/roms\/[^\/]+\/?$/ { n = $2; sub(/^\/storage\/roms\//, "", n); sub(/\/$/, "", n); print n }' "$CONF" | sort -u)
want=$(printf '%s\n' "$names" | grep -c .)
missing=$(for n in $names; do [ -d "$S/roms/$n" ] || printf '%s ' "$n"; done)
have=$((want - $(printf '%s' "$missing" | wc -w)))
where=$(awk -v m="$S/roms" '$2 == m { d = $1 } END { print d }' "$W/mounts"); where=${where#$S/}
if [ "$want" -gt 0 ] && [ -z "$missing" ]; then ok "a fresh card shows all $want system folders of system-dirs.conf in /storage/roms (roms = ${where:-the STORAGE folder})"
else bad "a fresh card shows $have of the $want system folders of system-dirs.conf in /storage/roms (roms = ${where:-the STORAGE folder, nothing mounted}); missing: $(printf '%s' "$missing" | cut -c1-120); log: $(tail -n 2 "$W/log/automount.log" 2>/dev/null | tr '\n' ' ')"; fi
# a card with a GAMES drive must show the drive's roms/, not STORAGE's (games copied from a PC go there: review P1)
if [ "$GAMES" = 1 ]; then
  case $(readlink -f "$S/roms") in "$W/fs/mmcblk0p3"/*) ok "/storage/roms is the GAMES drive's roms/" ;; *) bad "the card has a GAMES drive, but /storage/roms is $(readlink -f "$S/roms" | sed "s#^$W/##")" ;; esac
fi

# ---- a card with games: two more starts, nothing changes after either, one mount each time
mkdir -p "$S/roms/pocket-sim-own"
for g in gba/Sim.gba snes/Sim.sfc psx/Sim.chd pocket-sim-own/Own.zip bios/sim.bin; do mkdir -p "$S/roms/${g%/*}"; head -c 4096 /dev/urandom >"$S/roms/$g"; done
before=$(snap "$S/roms"); nb=$(cd "$S/roms" && find . | wc -l); same=1
for i in 2 3; do
  start; unit_ok $i; one_mount $i
  [ "$(snap "$S/roms")" = "$before" ] || { same=0; bad "a card with games changed at start $i: $nb -> $(cd "$S/roms" 2>/dev/null && find . | wc -l) entries"; }
done
[ $same = 0 ] || ok "a card with games: two more starts, all $nb entries and their bytes unchanged after each, one mount on /storage/roms"
[ $fails = 0 ]
