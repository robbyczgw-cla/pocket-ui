#!/bin/sh
# pocket-ui SD image: runs right after ROCKNIX's automount (rocknix-automount-games.conf) at every start. Only for the
# GAMES drive on the card the system runs from; a games card in the second slot stays exactly as automount left it.
# Mounts GAMES again with what automount doesn't give it:
# - noatime and fixed modes. It can't be done with a remount: exFAT ignores options there. File sharing, pocket-ui and the
#   emulators all write as root, so the drive stays root's.
# - a check first when the drive wasn't closed properly (a power cut, the card pulled from a computer): exFAT has no
#   journal to replay, so this does what ext4 does for STORAGE by itself. Skipped on a clean drive: no cost at a normal start.
#   While it checks, the boot screen says so with a bar and the time left (src/start_stage.rs): the stage file holds the step,
#   when it began (whole seconds of /proc/uptime) and about how long it takes: the last check's time on this card, else
#   one from the drive's size (about 1 s per 8 GB, at least 10 s), never more than the check's own limit.
# Never fails the start: when the new mount doesn't work, the old way comes back, then the games in STORAGE.
# Tests: deploy/image/test-mount-storage.sh. The PU_ names are for those tests only.
MOUNTS=${PU_MOUNTS:-/proc/mounts}
STAGE=${PU_START_STAGE:-/run/pocket-ui-start}
LAST=${PU_CHECK_SECS:-${PU_STORAGE:-/storage}/.pocket-games-check-secs}
UPTIME=${PU_UPTIME:-/proc/uptime}
BLOCK=${PU_BLOCK:-/sys/class/block}
CHECK_LIMIT=120
# Whole seconds since power on (0 when it can't be read).
up() {
  u=
  read -r u _ <"$UPTIME" 2>/dev/null
  u=${u%%.*}
  case $u in '' | *[!0-9]*) u=0 ;; esac
  echo "$u"
}
EXT=${PU_EXTERNAL:-/storage/games-external}
ROMS=${PU_ROMS:-/storage/roms}
INT=${PU_INTERNAL:-/storage/games-internal}
# A line an earlier run of this script left (killed in the middle) is not this start's.
rm -f "$STAGE"
line=$(grep " $EXT " "$MOUNTS") || exit 0
set -- $line
dev=$1
[ "$3" = exfat ] || exit 0
[ "$(blkid -o value -s LABEL "$dev" 2>/dev/null)" = GAMES ] || exit 0
storage=$(grep " ${PU_STORAGE:-/storage} " "$MOUNTS" | cut -d" " -f1)
[ "${dev%p[0-9]*}" = "${storage%p[0-9]*}" ] || exit 0
umount "$ROMS" 2>/dev/null
if umount "$EXT"; then
  # exFAT's VolumeFlags, 106 bytes into the boot sector: bit 1 is "not closed properly".
  flags=$(dd if="$dev" bs=1 skip=106 count=1 2>/dev/null | od -An -tu1 | tr -d " ")
  case $flags in '' | *[!0-9]*) flags=0 ;; esac
  if [ $((flags & 2)) != 0 ]; then
    est=$(cat "$LAST" 2>/dev/null)
    case $est in
      '' | *[!0-9]*)
        sectors=$(cat "$BLOCK/${dev##*/}/size" 2>/dev/null)
        case $sectors in '' | *[!0-9]*) sectors=0 ;; esac
        est=$((sectors / 16777216 + 10))
        ;;
    esac
    [ "$est" -ge 5 ] || est=5
    [ "$est" -le "$CHECK_LIMIT" ] || est=$CHECK_LIMIT
    t0=$(up)
    # The line goes on every way out, also when this script is stopped in the middle.
    trap 'rm -f "$STAGE"' EXIT
    trap 'exit 1' HUP INT TERM
    echo "card-check $t0 $est" 2>/dev/null >"$STAGE"
    timeout "$CHECK_LIMIT" fsck.exfat -p "$dev" >/dev/null 2>&1
    rc=$?
    end=$(up)
    took=$((end - t0))
    # Only a check that ran (fixed nothing or something; or used up its limit) with both clock readings is the next
    # estimate: a missing tool, a failed check or no uptime keep the last one.
    [ "$rc" = 124 ] && took=$CHECK_LIMIT
    if { [ "$rc" -le 1 ] || [ "$rc" = 124 ]; } && [ "$t0" -gt 0 ] && [ "$end" -gt 0 ] && [ "$took" -gt 0 ]; then
      echo "$took" 2>/dev/null >"$LAST"
    fi
    rm -f "$STAGE"
    trap - EXIT HUP INT TERM
  fi
  mount -t exfat -o noatime,fmask=0022,dmask=0022 "$dev" "$EXT" || mount -t exfat "$dev" "$EXT"
fi
if grep -q " $EXT " "$MOUNTS" && [ -d "$EXT/roms" ]; then
  mount --bind "$EXT/roms" "$ROMS"
else
  mount --bind "$INT/roms" "$ROMS"
fi
exit 0
