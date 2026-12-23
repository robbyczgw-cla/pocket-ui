#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# Launch a PortMaster port on BaseOS 1.6.0 (Anbernic H700).
set -eu
export BRICK_PORTMASTER_OWNER_PID=$PPID
app=${BRICK_APP:?}; pm=${BRICK_PORTMASTER_HOME:?}; runtime=${BRICK_PORTMASTER_RUNTIME:?}
run=${BASEOS_RUN:-${BRICK_RUN:-/tmp/pocket-ui-baseos}}
launcher=${1:?port launcher}; shift
[ -f "$launcher" ] || { echo 'PortMaster: game launcher is missing' >&2; exit 1; }
. "$app/portmaster/device-env.sh"

export HOME=${HOME:-/storage/home}
export XDG_CONFIG_HOME=$HOME/.config XDG_STATE_HOME=$HOME/.local/state
export XDG_DATA_HOME=$HOME/.local/share XDG_CACHE_HOME=/data/cache
export MESA_SHADER_CACHE_MAX_SIZE=32M
mkdir -p "$HOME" "$XDG_CONFIG_HOME" "$XDG_STATE_HOME" "$XDG_DATA_HOME/PortMaster" "$pm"
printf '%s\n' '. "$BRICK_PORTMASTER_HOME/control.txt"' >"$XDG_DATA_HOME/PortMaster/control.txt"

pm_lib_aliases=
session_asound=
session_alsa_config=
fb=$app/bin/pocket-fb
registered=0
cleanup() {
  [ -z "$pm_lib_aliases" ] || rm -rf "$pm_lib_aliases" 2>/dev/null || :
  [ -z "$session_asound" ] || rm -f "$session_asound" 2>/dev/null || :
  [ -z "$session_alsa_config" ] || rm -f "$session_alsa_config" 2>/dev/null || :
  [ "$registered" = 0 ] || "$fb" --ipc-send "$SWAYSOCK" "pocket_port end $$" >/dev/null 2>&1 || :
}
trap cleanup EXIT
trap 'exit 143' TERM HUP INT

# FAT32/exFAT cannot hold symlinks; stage unversioned .so aliases in chroot-shared /run tmpfs
# so engines calling dlopen("libSDL2.so"), dlopen("libopenal.so"), or dlopen("libasound.so") work.
pm_alias_root=${BASEOS_PM_ALIAS_ROOT:-/run}
if [ -d "$pm_alias_root" ] && [ ! -L "$pm_alias_root" ] && [ -w "$pm_alias_root" ]; then
  pm_lib_aliases=$(mktemp -d "$pm_alias_root/pocket-ui-pm-libs-$$-XXXXXX" 2>/dev/null) || pm_lib_aliases=
fi
if [ -n "$pm_lib_aliases" ]; then
  for f in "$app/portmaster/lib"/*.so.*; do
    [ -f "$f" ] || continue
    name=${f##*/}
    base=${name%%.so.*}
    [ -e "$pm_lib_aliases/$base.so" ] || [ -L "$pm_lib_aliases/$base.so" ] || ln -s "$f" "$pm_lib_aliases/$base.so"
    case "$base" in
      libSDL2*-*)
        short=${base%-*}
        [ -e "$pm_lib_aliases/$short.so" ] || [ -L "$pm_lib_aliases/$short.so" ] || ln -s "$f" "$pm_lib_aliases/$short.so"
        ;;
    esac
  done
  if [ ! -e "$pm_lib_aliases/libasound.so" ] && [ ! -L "$pm_lib_aliases/libasound.so" ]; then
    for asound in "${BASEOS_PM_SYS_ROOT:-}/usr/lib/aarch64-linux-gnu/libasound.so.2" "${BASEOS_PM_SYS_ROOT:-}/usr/lib/libasound.so.2"; do
      [ -e "$asound" ] || continue
      ln -s "$asound" "$pm_lib_aliases/libasound.so"
      break
    done
  fi
fi

export PYTHONHOME=$runtime
export PATH=/bin:$runtime/bin:$app/bin:$PATH
export LD_LIBRARY_PATH="$app/portmaster/lib${pm_lib_aliases:+:$pm_lib_aliases}:$runtime/lib:/usr/lib:/usr/lib/aarch64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"

# Stock 4.9 H700 ANBERNIC-keys evdev layout (MENU b8 stays free for pocket-ui).
export SDL_GAMECONTROLLERCONFIG_FILE=$pm/pocket-gamecontrollerdb.txt
guid=${BASEOS_SDL_GUID:-${BRICK_SDL_GUID:-19000000010000000100000000010000}}
mapping="$guid,ANBERNIC-keys,a:b0,b:b1,y:b2,x:b3,leftshoulder:b4,rightshoulder:b5,back:b6,start:b7,lefttrigger:b10,righttrigger:b11,dpup:h0.1,dpdown:h0.4,dpleft:h0.8,dpright:h0.2,"
case "$ANALOG_STICKS" in
  1) mapping="${mapping}leftx:a0,lefty:a1,leftstick:b9," ;;
  2) mapping="${mapping}leftx:a0,lefty:a1,rightx:a2,righty:a3,leftstick:b9,rightstick:b12," ;;
esac
printf '%s\n' "$mapping" >"$SDL_GAMECONTROLLERCONFIG_FILE"
export SDL_GAMECONTROLLERCONFIG=$mapping sdl_controllerconfig=$mapping
export SDL_VIDEODRIVER=mali SDL_AUDIODRIVER=alsa SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS=1
export DOTNET_SYSTEM_GLOBALIZATION_INVARIANT=1
export PM_SCRIPTNAME=${launcher##*/}

# BaseOS PortMaster chroot flags: replace stock /etc/asound.conf (no dmix, no digital-volume lock)
# and recursively bind the active /storage view (preserving TF1 and TF2 ROMs/saves).
export BRICK_PORTMASTER_REPLACE_ASOUND=1
export BRICK_PORTMASTER_BIND_STORAGE=1
. "$app/portmaster/session-asound.sh"
baseos_prepare_session_asound "$run/portmaster-asound-$$.conf" "$run" "$run/portmaster-alsa-$$.conf"

if [ -n "${SWAYSOCK:-}" ]; then
  "$fb" --ipc-send "$SWAYSOCK" "pocket_port begin $$" >/dev/null || { echo 'PortMaster: cannot hand over the display' >&2; exit 1; }
  registered=1
fi
set +e
"$app/bin/portmaster-exec" "$launcher" "$@"
rc=$?
exit "$rc"
