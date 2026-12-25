#!/bin/sh
# BusyBox init waits for this hook. Bound the whole job, including seed and sync.
root=${POCKET_BOOT_ROOT:-}
[ ! -e "$root/run/usb-storage-device" ] || exit 0
log=$root/run/pocket-boot.log
shell=$root/bin/sh
say() { printf '%s\n' "$*" 2>/dev/null >>"$log" || :; }
if [ "${1:-}" != worker ]; then
  timeout -s KILL 180 "$shell" "$0" worker || say "Boot hook failed or timed out"
  exit 0
fi

share=$root/usr/share/baseos
sd=$root/mnt/sdcard
data=$root/data
state=$data/pocket-ui-system
trial=$state/trial
mounts=$root/proc/mounts
POCKET_CARDS_LOG=$log timeout -s KILL 10 "$shell" "$share/pocket-cards.sh" ||
  say "Card selection failed or timed out"

# Never evaluate card or trial text as shell code.
field() { sed -n "s/^$2=//p" "$1"; }
digest() {
  [ "${#1}" = 64 ] || return 1
  case "$1" in *[!0-9a-f]*) return 1 ;; esac
}
picture_guard() {
  [ -f "$trial" ] && [ ! -L "$trial" ] && [ ! -L "$state" ] || return 0
  grep -q '^/dev/mmcblk0p7 /mnt/sdcard ' "$mounts" || return 0
  [ ! -f "$sd/System/frontend" ] && [ -f "$sd/pocket-ui/app/start.sh" ] &&
    grep -Eq '^[[:space:]]*exec .*pocket-ui/(app/)?start\.sh' "$sd/System/launch_frontend.sh" || return 0
  for installer in "$sd"/MinUI.zip "$sd"/*.pakz; do [ ! -f "$installer" ] || return 0; done

  release=$root/etc/baseos-release
  version=$(field "$release" BASEOS_VERSION)
  build=$(field "$release" BASEOS_BUILD)
  target=$(field "$release" BASEOS_TARGET)
  [ -n "$version" ] && [ "$version" = "$(field "$trial" version)" ] &&
    [ -n "$build" ] && [ "$build" = "$(field "$trial" build)" ] || return 0
  sha=$(field "$trial" image-sha256)
  gen=$(field "$trial" previous-generation)
  payload=$(field "$trial" payload)
  starts=$(field "$trial" starts)
  digest "$sha" && { [ -z "$gen" ] || digest "$gen"; } &&
    [ "$payload" = "0-pocket-ui-system-$version-$target.bosupd" ] || return 1
  case "$starts" in ''|*[!0-9]*|??????*) return 1 ;; esac
  next=$((starts + 1))
  tmp=$(mktemp "$state/trial.XXXXXX") || return 1
  sed "s/^starts=.*/starts=$next/" "$trial" >"$tmp" &&
    mv -f "$tmp" "$trial" && "$root/bin/sync" || return 1
  [ "$next" -ge 4 ] || return 0

  # A power loss between flip and history can leave no record at all.
  # Any nonempty history must end with this exact commit.
  history=$data/update/history
  [ ! -L "$history" ] || return 1
  if [ -e "$history" ]; then
    [ -f "$history" ] && last=$(tail -n 1 "$history") || return 1
    if [ -s "$history" ] && [ "$last" != "$sha $version $build" ]; then
      say "Slot unchanged because update history has moved on"
      return 0
    fi
  fi
  rm -f "$sd/$payload" || return 1
  printf '%s\n' "$sha" >"$state/rolled-back" || return 1
  if [ -n "$gen" ]; then rm -f "$data/boot-native-v1/done-$gen" || return 1; fi
  "$root/bin/sync" && "$root/usr/sbin/gptslot" /dev/mmcblk0 flip || return 1
  "$root/bin/sync"
  "$root/sbin/reboot"
  exit 0
}
picture_guard || say "Picture guard failed"

seed=$share/pocket-seed.tgz
if [ -f "$seed" ] && [ ! -e "$data/pocket-seed/installed" ] &&
    grep -q '^/dev/mmcblk0p7 /mnt/sdcard vfat rw' "$mounts"; then
  result=done
  install_log=$data/pocket-seed.log
  ( : >>"$install_log" ) 2>/dev/null || install_log=/dev/null
  "$shell" "$share/pocket-seed.sh" "$sd" "$seed" "$data/pocket-seed" >>"$install_log" 2>&1 || result=FAILED
  if [ "$result" = FAILED ] || [ -e "$data/pocket-seed/installed" ]; then
    say "pocket-ui install $result"
    echo "pocket-ui install $result, details in pocket-ui-install.log" >>"$data/baseos-boot.log"
    [ "$install_log" = /dev/null ] || cp "$install_log" "$sd/pocket-ui-install.log"
    "$root/bin/sync"
  fi
fi
exit 0
