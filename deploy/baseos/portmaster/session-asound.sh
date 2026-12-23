# Shared BaseOS H700 USB-C audio detection and session ALSA configuration helper.
# Sourced by portmaster-run.sh and pico8-run.sh (POSIX sh: dash and BusyBox ash compatible).
# Priority: Bluetooth > HDMI > USB-C audio > built-in audiocodec.
# Never uses ALSA dmix/dsnoop/dshare (BaseOS kernel has no System V IPC).

baseos_valid_bt_mac() {
  case "${1:-}" in
    [0-9A-Fa-f][0-9A-Fa-f]:[0-9A-Fa-f][0-9A-Fa-f]:[0-9A-Fa-f][0-9A-Fa-f]:[0-9A-Fa-f][0-9A-Fa-f]:[0-9A-Fa-f][0-9A-Fa-f]:[0-9A-Fa-f][0-9A-Fa-f]) return 0 ;;
    *) return 1 ;;
  esac
}

# Prints "<card>:<dev>" for the lowest-numbered USB playback sound card, or returns 1 if none.
baseos_usb_audio_card() {
  _sys=${BASEOS_SYS_SOUND:-/sys/class/sound}
  _proc=${BASEOS_PROC_ASOUND:-/proc/asound}
  [ -d "$_sys" ] || return 1
  _nums=
  for _d in "$_sys"/card[0-9]*; do
    [ -d "$_d" ] || continue
    _n=${_d##*/card}
    case "$_n" in ''|*[!0-9]*) continue ;; esac
    _nums="${_nums}${_n}
"
  done
  [ -n "$_nums" ] || return 1
  for _n in $(printf '%s' "$_nums" | sort -n); do
    _dir="$_sys/card$_n"
    _id=
    [ -r "$_dir/id" ] && IFS= read -r _id <"$_dir/id" 2>/dev/null || :
    _id=${_id%"$(printf '\r')"}
    case "$_id" in
      audiocodec|ahubhdmi|ahubdam|snddaudio*) continue ;;
    esac
    _is_usb=0
    if [ -f "$_proc/card$_n/usbid" ]; then
      _is_usb=1
    elif [ -e "$_dir/device/driver" ]; then
      _drv=$(readlink -f "$_dir/device/driver" 2>/dev/null || :)
      case "$_drv" in */snd-usb-audio) _is_usb=1 ;; esac
    fi
    if [ "$_is_usb" = 0 ] && [ -e "$_dir/device" ]; then
      _devp=$(readlink -f "$_dir/device" 2>/dev/null || :)
      case "$_devp" in */usb[0-9]*/*|*/usb[0-9]*) _is_usb=1 ;; esac
    fi
    [ "$_is_usb" = 1 ] || continue
    _best_dev=
    for _p in "$_dir"/pcmC"${_n}"D*p; do
      [ -e "$_p" ] || continue
      _tail=${_p##*pcmC"${_n}"D}
      _dev=${_tail%p}
      case "$_dev" in ''|*[!0-9]*) continue ;; esac
      if [ -z "$_best_dev" ] || [ "$_dev" -lt "$_best_dev" ]; then
        _best_dev=$_dev
      fi
    done
    if [ -n "$_best_dev" ]; then
      printf '%s:%s\n' "$_n" "$_best_dev"
      return 0
    fi
  done
  return 1
}

# Stable connection identity ("card|dev|id|usbid|devnum") matching Rust and `volume`.
baseos_usb_conn_key() { # card dev
  _c=$1 _d=$2
  _sys=${BASEOS_SYS_SOUND:-/sys/class/sound}
  _proc=${BASEOS_PROC_ASOUND:-/proc/asound}
  _dir="$_sys/card$_c"
  _id= _uid= _dnum=
  [ -r "$_dir/id" ] && IFS= read -r _id <"$_dir/id" 2>/dev/null || :
  [ -r "$_proc/card$_c/usbid" ] && IFS= read -r _uid <"$_proc/card$_c/usbid" 2>/dev/null || :
  if [ -r "$_dir/device/../devnum" ]; then
    IFS= read -r _dnum <"$_dir/device/../devnum" 2>/dev/null || :
  elif [ -r "$_dir/device/devnum" ]; then
    IFS= read -r _dnum <"$_dir/device/devnum" 2>/dev/null || :
  fi
  _id=$(printf '%s' "$_id" | tr -d '|\r\n \t')
  _uid=$(printf '%s' "$_uid" | tr -d '|\r\n \t')
  _dnum=$(printf '%s' "$_dnum" | tr -d '|\r\n \t')
  printf '%s|%s|%s|%s|%s\n' "$_c" "$_d" "$_id" "$_uid" "$_dnum"
}

# Maps percentage (0..100) + mute flag (0|1) to ALSA softvol integer steps (0..255) matching
# the speaker & Rust logarithmic curve (-60.0..0.0 dB, 0 = exact digital zero).
# Pure POSIX sh integer arithmetic (dash and BusyBox ash compatible).
baseos_softvol_step() { # pct muted(0|1)
  _pct=${1:-60}
  _muted=${2:-0}
  if [ "$_muted" = 1 ]; then
    printf '0\n'
    return 0
  fi
  case "$_pct" in ''|*[!0-9]*) _pct=60 ;; esac
  [ "$_pct" -gt 100 ] && _pct=100
  if [ "$_pct" -le 0 ]; then
    printf '0\n'
    return 0
  fi
  if [ "$_pct" -ge 50 ]; then
    _lo=$(((_pct * 31 + 50) / 100))
    [ "$_lo" -lt 1 ] && _lo=1
    _cdb=$((-150 * (31 - _lo)))
  else
    _cdb=$((-2250 - 74 * (50 - _pct)))
  fi
  _val=$((1 + ((6000 + _cdb) * 254 + 3000) / 6000))
  [ "$_val" -lt 1 ] && _val=1
  [ "$_val" -gt 255 ] && _val=255
  printf '%s\n' "$_val"
}

# Ensures the live softvol mixer control exists on audiocodec and is initialized to the exact
# current volume/mute step BEFORE the native game opens ALSA default (so newly created softvol
# controls never start at 100% while muted or at 5%). Returns non-zero if amixer fails.
baseos_init_softvol_control() { # master_path init_pcm ctl_name simple_name val
  _master=$1 _init_pcm=$2 _ctl=$3 _simple=$4 _val=$5
  _amixer=${BASEOS_AMIXER:-amixer}
  _aplay=${BASEOS_APLAY:-aplay}
  _cards=${BASEOS_ASOUND_CARDS:-/proc/asound/cards}
  _card=$(awk '/audiocodec/{print $1; exit}' "$_cards" 2>/dev/null || :)
  _card=${_card:-0}
  if ! "$_amixer" -c "$_card" cget "name=$_ctl" >/dev/null 2>&1; then
    if command -v "$_aplay" >/dev/null 2>&1; then
      ALSA_CONFIG_PATH="$_master" "$_aplay" -D "$_init_pcm" -q -f S16_LE -c 2 -r 48000 /dev/null >/dev/null 2>&1 || :
    fi
  fi
  if "$_amixer" -q -c "$_card" cset "name=$_ctl" "${_val},${_val}" 2>/dev/null \
     || "$_amixer" -q -c "$_card" sset "$_simple" "$_val" 2>/dev/null; then
    return 0
  fi
  echo "session-asound: failed to set $_ctl=$_val on card $_card" >&2
  return 1
}

# Fail-closed silent playback fallback written whenever live softvol initialization fails, so a
# muted or unattenuated session can never emit unmuted audio even if a caller ignores exit status.
baseos_write_silent_asound() { # out_path
  cat >"$1" <<EOF
pcm.pocket_port_playback {
    type null
}
pcm.!default {
    type asym
    playback.pcm "pocket_port_playback"
    capture.pcm "plughw:audiocodec,0"
}
EOF
}

# Acquires the exact same cross-process lock as `hwroot/usr/bin/volume` (`flock` or owner-verified
# `mkdir` fallback) in an isolated subshell, freshly reads `baseos-muted` FIRST and `baseos-volume`
# SECOND inside the lock (guaranteeing muted is always 0% and never clobbered by a concurrent init),
# and initializes the live ALSA softvol control.
baseos_sync_session_softvol() { # mode(hdmi|usb) master_path run_dir [usb_conn_key]
  _mode=$1
  _master=$2
  _run=$3
  _ukey=${4:-}
  _state=${BASEOS_STATE:-/tmp}
  _flock=${BASEOS_FLOCK:-flock}
  mkdir -p "$_state" "$_run" || return 1
  (
    set +e
    _SESSION_LOCK_HELD=0
    _SESSION_LOCK_DIR=
    _SESSION_LOCK_TOKEN=
    # Resolve the subshell's own real PID (in POSIX sh, $$ stays the parent shell's PID,
    # and a `||` inside `$(...)` forks a transient subshell whose $PPID immediately exits).
    _mypid=
    if [ -r /proc/self/stat ]; then
      IFS=' ' read -r _mypid _rest </proc/self/stat 2>/dev/null || :
    fi
    case "$_mypid" in
      ''|*[!0-9]*)
        _mypid=$(exec sh -c 'printf "%s" "$PPID"' 2>/dev/null)
        ;;
    esac
    case "$_mypid" in ''|*[!0-9]*) _mypid=$$ ;; esac
    _rel_lock() {
      [ "$_SESSION_LOCK_HELD" = 1 ] || return 0
      _SESSION_LOCK_HELD=0
      _ld=$_SESSION_LOCK_DIR
      _lt=$_SESSION_LOCK_TOKEN
      _SESSION_LOCK_DIR=
      _SESSION_LOCK_TOKEN=
      [ -n "$_ld" ] && [ -n "$_lt" ] || return 0
      _cur=
      [ -r "$_ld/owner" ] && IFS= read -r _cur <"$_ld/owner" 2>/dev/null || :
      if [ "$_cur" = "$_lt" ]; then
        _gone="${_ld}.rel.${_lt}"
        if mv "$_ld" "$_gone" 2>/dev/null; then
          rm -rf "$_gone" 2>/dev/null || :
        fi
      fi
    }
    if command -v "$_flock" >/dev/null 2>&1; then
      exec 9>>"$_state/baseos-volume.lock" || exit 1
      "$_flock" -x 9 || exit 1
    else
      _ldir="$_state/baseos-volume.lock.d"
      _nonce=
      if [ -r /proc/sys/kernel/random/uuid ]; then
        IFS= read -r _nonce </proc/sys/kernel/random/uuid 2>/dev/null || :
      fi
      _ts=$(date +%s 2>/dev/null || echo 0)
      _mytok="${_mypid}-${_ts}-${_nonce:-0}"
      _tries=0
      _nopid=0
      _rec_stuck=0
      while ! mkdir "$_ldir" 2>/dev/null; do
        _opid= _oown=
        [ -r "$_ldir/pid" ] && IFS= read -r _opid <"$_ldir/pid" 2>/dev/null || :
        [ -r "$_ldir/owner" ] && IFS= read -r _oown <"$_ldir/owner" 2>/dev/null || :
        _want_reclaim=0
        case "$_opid" in
          ''|*[!0-9]*)
            if [ -d "$_ldir" ]; then
              _nopid=$((_nopid + 1))
              [ "$_nopid" -ge 40 ] && _want_reclaim=1
            fi
            ;;
          *)
            _nopid=0
            if ! kill -0 "$_opid" 2>/dev/null; then
              _want_reclaim=1
            fi
            ;;
        esac
        if [ "$_want_reclaim" = 1 ]; then
          if mkdir "${_ldir}.reclaim" 2>/dev/null; then
            _rec_stuck=0
            _cpid= _cown=
            [ -r "$_ldir/pid" ] && IFS= read -r _cpid <"$_ldir/pid" 2>/dev/null || :
            [ -r "$_ldir/owner" ] && IFS= read -r _cown <"$_ldir/owner" 2>/dev/null || :
            _do_mv=0
            if [ -n "$_opid" ]; then
              if [ "$_cpid" = "$_opid" ] && [ "$_cown" = "$_oown" ] && ! kill -0 "$_cpid" 2>/dev/null; then
                _do_mv=1
              fi
            elif [ -z "$_cpid" ] && [ "$_cown" = "$_oown" ]; then
              _do_mv=1
            fi
            if [ "$_do_mv" = 1 ]; then
              _stale="${_ldir}.stale.${_mytok}.${_tries}"
              if mv "$_ldir" "$_stale" 2>/dev/null; then
                rm -rf "$_stale" 2>/dev/null || :
              fi
              _nopid=0
            fi
            rmdir "${_ldir}.reclaim" 2>/dev/null || :
            [ "$_do_mv" = 1 ] && continue
          else
            _rec_stuck=$((_rec_stuck + 1))
            if [ "$_rec_stuck" -ge 40 ]; then
              rmdir "${_ldir}.reclaim" 2>/dev/null || :
              _rec_stuck=0
            fi
          fi
        fi
        _tries=$((_tries + 1))
        if [ "$_tries" -ge 300 ]; then
          echo "session-asound: timed out waiting for volume lock $_ldir" >&2
          exit 1
        fi
        sleep 0.05
      done
      _SESSION_LOCK_DIR=$_ldir
      _SESSION_LOCK_TOKEN=$_mytok
      _SESSION_LOCK_HELD=1
      printf '%s\n' "$_SESSION_LOCK_TOKEN" >"$_SESSION_LOCK_DIR/.owner.${_mypid}" 2>/dev/null && mv -f "$_SESSION_LOCK_DIR/.owner.${_mypid}" "$_SESSION_LOCK_DIR/owner" 2>/dev/null || :
      printf '%s\n' "$_mypid" >"$_SESSION_LOCK_DIR/.pid.${_mypid}" 2>/dev/null && mv -f "$_SESSION_LOCK_DIR/.pid.${_mypid}" "$_SESSION_LOCK_DIR/pid" 2>/dev/null || :
      trap _rel_lock EXIT
      trap 'trap - TERM INT HUP; _rel_lock; exit 143' TERM INT HUP
    fi

    # Freshly read muted FIRST, then level SECOND inside the lock.
    _muted=0
    if [ -e "$_state/baseos-muted" ]; then
      _muted=1
      _pct=0
    else
      _pct=
      [ -r "$_state/baseos-volume" ] && IFS= read -r _pct <"$_state/baseos-volume" 2>/dev/null || :
      _pct=${_pct%"$(printf '\r')"}
      case "$_pct" in ''|*[!0-9]*) _pct=${BASEOS_FIRST_VOLUME:-60} ;; esac
      [ "$_pct" -gt 100 ] && _pct=100
      [ "$_pct" -le 0 ] && _muted=1
    fi

    if [ "$_muted" = 1 ]; then
      _val=0
    elif [ "$_mode" = usb ]; then
      _usb_hw_ready=0
      if [ ! -e "$_run/usb-softvol" ] && [ -r "$_run/usb-mixer" ]; then
        _mline=
        IFS= read -r _mline <"$_run/usb-mixer" 2>/dev/null || :
        _mline=${_mline%"$(printf '\r')"}
        if [ "$_mline" = "hw $_ukey" ]; then
          _usb_hw_ready=1
        fi
      fi
      if [ "$_usb_hw_ready" = 1 ]; then
        _val=255
      else
        _val=$(baseos_softvol_step "$_pct" 0)
      fi
    else
      _val=$(baseos_softvol_step "$_pct" 0)
    fi

    baseos_init_softvol_control "$_master" "pocket_softvol_init" "Pocket SoftVol Playback Volume" "Pocket SoftVol" "$_val"
    _rc=$?
    if [ "$_rc" -eq 0 ]; then
      printf '1\n' >"$_run/softvol-session.tmp.${_mypid}" 2>/dev/null \
        && mv -f "$_run/softvol-session.tmp.${_mypid}" "$_run/softvol-session" 2>/dev/null \
        || rm -f "$_run/softvol-session.tmp.${_mypid}" 2>/dev/null || :
    fi
    _rel_lock
    exit "$_rc"
  )
}

# Writes a complete ALSA master config that loads system conf.d and ONLY the session config,
# explicitly excluding ~/.asoundrc and $XDG_CONFIG_HOME/alsa/asoundrc without modifying them.
baseos_write_alsa_master() { # master_path session_conf_path
  _master=$1
  _conf=$2
  cat >"$_master" <<EOF
</usr/share/alsa/alsa.conf>
@hooks.!0 {
    func load
    files [
        "/var/lib/alsa/conf.d"
        "/usr/etc/alsa/conf.d"
        "/etc/alsa/conf.d"
        "$_conf"
    ]
    errors false
}
EOF
}

# Writes a session asound.conf to $1 (and companion ALSA_CONFIG_PATH master to $3 or ${1%.conf}.alsa.conf)
# when Bluetooth, HDMI, or USB-C audio owns playback.
# Uses a live ALSA `softvol` control ("Pocket SoftVol Playback Volume" on audiocodec for HDMI/USB,
# "BT Volume" / BlueALSA A2DP for Bluetooth) driven dynamically by `volume` so Mute/Unmute and
# volume changes take effect immediately on the open PCM stream without restarting the game.
# Sets session_asound, session_alsa_config and exports BRICK_PORTMASTER_ASOUND + ALSA_CONFIG_PATH when
# written; leaves them unset for speaker codec fallback (where portmaster-exec isolates /etc/asound.conf).
baseos_prepare_session_asound() { # out_path run_dir [master_path]
  _out=$1
  _run=$2
  _master=${3:-${_out%.conf}.alsa.conf}
  session_asound=
  session_alsa_config=

  _bt_dev=
  [ -r "$_run/bt-audio" ] && IFS= read -r _bt_dev <"$_run/bt-audio" 2>/dev/null || :
  _bt_dev=${_bt_dev%"$(printf '\r')"}
  if baseos_valid_bt_mac "$_bt_dev"; then
    session_asound=$_out
    cat >"$session_asound" <<EOF
pcm.pocket_bt {
    type plug
    slave.pcm {
        type softvol
        slave.pcm {
            type bluealsa
            device "$_bt_dev"
            profile "a2dp"
        }
        control {
            name "BT Volume"
            card audiocodec
        }
    }
}
pcm.!default {
    type asym
    playback.pcm "pocket_bt"
    capture.pcm "plughw:audiocodec,0"
}
EOF
    session_alsa_config=$_master
    baseos_write_alsa_master "$session_alsa_config" "$session_asound"
    export BRICK_PORTMASTER_ASOUND="$session_asound"
    export ALSA_CONFIG_PATH="$session_alsa_config"
    return 0
  fi

  if [ -r "$_run/audio-route" ] && grep -qx 'ahubhdmi' "$_run/audio-route" 2>/dev/null; then
    session_asound=$_out
    cat >"$session_asound" <<EOF
pcm.pocket_hdmi {
    type hw
    card ahubhdmi
    device 0
    nonblock true
}
pcm.pocket_hdmi_plug {
    type plug
    slave.pcm "pocket_hdmi"
}
pcm.pocket_port_softvol {
    type softvol
    slave.pcm "pocket_hdmi_plug"
    control {
        name "Pocket SoftVol Playback Volume"
        card audiocodec
    }
    min_dB -60.0
    max_dB 0.0
    resolution 256
}
pcm.pocket_softvol_init {
    type softvol
    slave.pcm "null"
    control {
        name "Pocket SoftVol Playback Volume"
        card audiocodec
    }
    min_dB -60.0
    max_dB 0.0
    resolution 256
}
pcm.pocket_port_playback {
    type plug
    slave.pcm "pocket_port_softvol"
}
pcm.!default {
    type asym
    playback.pcm "pocket_port_playback"
    capture.pcm "plughw:audiocodec,0"
}
EOF
    session_alsa_config=$_master
    baseos_write_alsa_master "$session_alsa_config" "$session_asound"
    if ! baseos_sync_session_softvol hdmi "$session_alsa_config" "$_run"; then
      baseos_write_silent_asound "$session_asound"
      export BRICK_PORTMASTER_ASOUND="$session_asound"
      export ALSA_CONFIG_PATH="$session_alsa_config"
      return 1
    fi
    export BRICK_PORTMASTER_ASOUND="$session_asound"
    export ALSA_CONFIG_PATH="$session_alsa_config"
    return 0
  fi

  _usb=$(baseos_usb_audio_card 2>/dev/null || :)
  if [ -n "$_usb" ]; then
    _ucard=${_usb%%:*}
    _udev=${_usb#*:}
    _ukey=$(baseos_usb_conn_key "$_ucard" "$_udev")
    session_asound=$_out
    cat >"$session_asound" <<EOF
pcm.pocket_usb {
    type hw
    card $_ucard
    device $_udev
    nonblock true
}
pcm.pocket_usb_plug {
    type plug
    slave.pcm "pocket_usb"
}
pcm.pocket_port_softvol {
    type softvol
    slave.pcm "pocket_usb_plug"
    control {
        name "Pocket SoftVol Playback Volume"
        card audiocodec
    }
    min_dB -60.0
    max_dB 0.0
    resolution 256
}
pcm.pocket_softvol_init {
    type softvol
    slave.pcm "null"
    control {
        name "Pocket SoftVol Playback Volume"
        card audiocodec
    }
    min_dB -60.0
    max_dB 0.0
    resolution 256
}
pcm.pocket_port_playback {
    type plug
    slave.pcm "pocket_port_softvol"
}
pcm.!default {
    type asym
    playback.pcm "pocket_port_playback"
    capture.pcm "plughw:audiocodec,0"
}
EOF
    session_alsa_config=$_master
    baseos_write_alsa_master "$session_alsa_config" "$session_asound"
    if ! baseos_sync_session_softvol usb "$session_alsa_config" "$_run" "$_ukey"; then
      baseos_write_silent_asound "$session_asound"
      export BRICK_PORTMASTER_ASOUND="$session_asound"
      export ALSA_CONFIG_PATH="$session_alsa_config"
      return 1
    fi
    export BRICK_PORTMASTER_ASOUND="$session_asound"
    export ALSA_CONFIG_PATH="$session_alsa_config"
    return 0
  fi
  return 0
}
