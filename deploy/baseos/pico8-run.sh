#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# Launch official native pico8_64 (cart or Splore) on BaseOS 1.6.0 (Anbernic H700).
# Uses the bundled 64-bit Mali-fbdev libSDL2 + portmaster-exec chroot without requiring
# a PortMaster runtime download, stages pico8_64 in an exclusive private /run session dir
# for FAT32/exFAT noexec safety, and routes ALSA audio through Bluetooth > HDMI > USB-C > codec.
set -eu
export BRICK_PORTMASTER_OWNER_PID=$PPID

app=${BRICK_APP:?}
run=${BASEOS_RUN:-${BRICK_RUN:-/tmp/pocket-ui-baseos}}
# Dedicated exit code signaling an invalid/mismatched native PICO-8 installation before launch
# so pocket-ui can retry normal carts once as a full hosted pocket-core (FAKE-08) session.
INVALID_BIN_EXIT=78
expected_sha=${PICO8_EXPECTED_SHA256:-}
if [ "${1:-}" = "--sha256" ]; then
  expected_sha=${2:-}
  if [ -z "$expected_sha" ]; then
    echo "PICO-8: missing sha256 value" >&2
    exit "$INVALID_BIN_EXIT"
  fi
  shift 2
fi
bin=${1:?pico8_64 binary}
mode=${2:?launch mode (splore|run)}
cart=${3:-}

has_dotdot() {
  case "/$1/" in
    */../*) return 0 ;;
    *) return 1 ;;
  esac
}

# Rejects any symlink along the target path or any of its ancestor directories (no word splitting or globbing).
has_symlink_ancestor() {
  _rest=$1
  case "$_rest" in
    /*) _cur= ; _rest=${_rest#/} ;;
    *)  _cur=. ;;
  esac
  while [ -n "$_rest" ]; do
    case "$_rest" in
      */*) _part=${_rest%%/*}; _rest=${_rest#*/} ;;
      *)   _part=$_rest; _rest= ;;
    esac
    [ -z "$_part" ] || [ "$_part" = "." ] && continue
    if [ -z "$_cur" ]; then
      _cur="/$_part"
    elif [ "$_cur" = "." ]; then
      _cur="$_part"
    else
      _cur="$_cur/$_part"
    fi
    if [ -L "$_cur" ]; then
      return 0
    fi
  done
  return 1
}

expected_sha=$(printf '%s' "$expected_sha" | tr 'A-F' 'a-f')
if [ "${#expected_sha}" -ne 64 ]; then
  echo "PICO-8: refusing launch without valid 64-hex expected SHA-256" >&2
  exit "$INVALID_BIN_EXIT"
fi
case "$expected_sha" in
  *[!0-9a-f]*)
    echo "PICO-8: invalid expected SHA-256 digest" >&2
    exit "$INVALID_BIN_EXIT"
    ;;
esac

if has_dotdot "$bin" || has_symlink_ancestor "$bin"; then
  echo "PICO-8: refusing path traversal or symlink ancestor in binary path: $bin" >&2
  exit "$INVALID_BIN_EXIT"
fi
if [ -L "$bin" ] || [ ! -f "$bin" ] || [ ! -s "$bin" ]; then
  echo "PICO-8: binary is missing, empty, or a symlink: $bin" >&2
  exit "$INVALID_BIN_EXIT"
fi
bin_dir=${bin%/*}
[ "$bin_dir" = "$bin" ] && bin_dir=.
dat="$bin_dir/pico8.dat"
if has_symlink_ancestor "$dat" || [ -L "$dat" ] || [ ! -f "$dat" ] || [ ! -s "$dat" ]; then
  echo "PICO-8: pico8.dat is missing, empty, or a symlink beside $bin" >&2
  exit "$INVALID_BIN_EXIT"
fi
case "$mode" in
  splore) ;;
  run)
    if [ -z "$cart" ] || has_dotdot "$cart" || has_symlink_ancestor "$cart" || [ -L "$cart" ] || [ ! -f "$cart" ]; then
      echo "PICO-8: cartridge is missing, a symlink, or invalid: $cart" >&2
      exit 1
    fi
    case "$cart" in
      *.[Zz][Ii][Pp]|*.[7][Zz])
        echo "PICO-8: archive carts must launch through FAKE-08: $cart" >&2
        exit "$INVALID_BIN_EXIT"
        ;;
    esac
    ;;
  *)
    echo "PICO-8: invalid mode: $mode" >&2
    exit 2
    ;;
esac

. "$app/portmaster/device-env.sh"

export HOME=${HOME:-/storage/home}
export XDG_CONFIG_HOME=$HOME/.config XDG_STATE_HOME=$HOME/.local/state
export XDG_DATA_HOME=$HOME/.local/share XDG_CACHE_HOME=/data/cache
export MESA_SHADER_CACHE_MAX_SIZE=32M
PICO8_HOME="$HOME/.lexaloffle/pico-8"
mkdir -p "$HOME" "$XDG_CONFIG_HOME" "$XDG_STATE_HOME" "$XDG_DATA_HOME" "$PICO8_HOME" "$run"

bin_dir_abs=$(cd "$bin_dir" && pwd -P)
dat_abs="$bin_dir_abs/pico8.dat"
case "$bin_dir_abs" in
  */aarch64) CARTS_ROOT=${bin_dir_abs%/aarch64} ;;
  *)         CARTS_ROOT=$bin_dir_abs ;;
esac

# Exclusive private session directory under verified /run (bind-mounted into portmaster-exec's
# chroot; never fall back to host /tmp which is hidden by the chroot's private /tmp, and never
# reuse predictable PID-based paths).
if [ -n "${BASEOS_PICO8_TMP:-}" ]; then
  if has_dotdot "$BASEOS_PICO8_TMP" || has_symlink_ancestor "$BASEOS_PICO8_TMP"; then
    echo "PICO-8: refusing path traversal or symlink in staging base: $BASEOS_PICO8_TMP" >&2
    exit 1
  fi
  exec_base=$BASEOS_PICO8_TMP
else
  if [ -L /run ] || [ ! -d /run ] || [ ! -w /run ]; then
    echo "PICO-8: /run is unavailable for executable staging" >&2
    exit 1
  fi
  exec_base=/run/pocket-ui-pico8
  if [ -L "$exec_base" ]; then
    echo "PICO-8: refusing symlink staging directory: $exec_base" >&2
    exit 1
  fi
fi

mkdir -p "$exec_base"
if [ -L "$exec_base" ] || [ ! -d "$exec_base" ]; then
  echo "PICO-8: staging base is not a real directory: $exec_base" >&2
  exit 1
fi
chmod 0700 "$exec_base"

# Reap orphaned session directories left behind by a prior SIGKILL or power cut.
for _old in "$exec_base"/session-*-*; do
  [ -e "$_old" ] || continue
  [ ! -L "$_old" ] && [ -d "$_old" ] || continue
  _base=${_old##*/}
  _rest=${_base#session-}
  _opid=${_rest%%-*}
  case "$_opid" in ''|*[!0-9]*) continue ;; esac
  [ "$_opid" = "$$" ] && continue
  if ! kill -0 "$_opid" 2>/dev/null; then
    rm -rf "$_old" 2>/dev/null || :
  fi
done
for _legacy in "$exec_base"/bin-* "$exec_base"/launch-*.sh "$exec_base"/gamecontrollerdb-*.txt; do
  [ -e "$_legacy" ] || continue
  [ ! -L "$_legacy" ] || continue
  _lbase=${_legacy##*/}
  _lpid=${_lbase#*-}
  _lpid=${_lpid%%.*}
  case "$_lpid" in ''|*[!0-9]*) continue ;; esac
  [ "$_lpid" = "$$" ] && continue
  if ! kill -0 "$_lpid" 2>/dev/null; then
    rm -rf "$_legacy" 2>/dev/null || :
  fi
done

session_dir=$(mktemp -d "$exec_base/session-$$-XXXXXX")
if [ -L "$session_dir" ] || [ ! -d "$session_dir" ]; then
  echo "PICO-8: failed to create exclusive session directory" >&2
  exit 1
fi
chmod 0700 "$session_dir"

exec_bin="$session_dir/pico8_64"
wrapper="$session_dir/launch.sh"
gcdb="$session_dir/gamecontrollerdb.txt"
session_asound=
session_alsa_config=
fb=$app/bin/pocket-fb
registered=0

cleanup() {
  rm -rf "$session_dir" 2>/dev/null || :
  [ "$registered" = 0 ] || "$fb" --ipc-send "$SWAYSOCK" "pocket_port end $$" >/dev/null 2>&1 || :
}
trap cleanup EXIT
trap 'exit 143' TERM HUP INT

# Copy pico8_64 into the private tmpfs session dir, verify its exact SHA-256 against the
# validated binary hash before marking executable or launching (prevents TOCTOU swap by name).
if ! cp "$bin" "$exec_bin" 2>/dev/null; then
  echo "PICO-8: failed to stage binary in $session_dir" >&2
  exit "$INVALID_BIN_EXIT"
fi
if [ -L "$exec_bin" ] || [ ! -f "$exec_bin" ] || [ ! -s "$exec_bin" ]; then
  echo "PICO-8: failed to stage binary in $session_dir" >&2
  exit "$INVALID_BIN_EXIT"
fi
actual_sha=$(sha256sum "$exec_bin" 2>/dev/null | { IFS=' ' read -r _h _rest; printf '%s' "$_h"; } | tr 'A-F' 'a-f')
if [ "$actual_sha" != "$expected_sha" ]; then
  echo "PICO-8: staged binary checksum mismatch (expected $expected_sha, got ${actual_sha:-none})" >&2
  exit "$INVALID_BIN_EXIT"
fi
chmod 0700 "$exec_bin"
if [ ! -x "$exec_bin" ]; then
  echo "PICO-8: staged binary is not executable (noexec mount?): $exec_bin" >&2
  exit "$INVALID_BIN_EXIT"
fi
ln -s "$dat_abs" "$session_dir/pico8.dat"

# Stock 4.9 H700 ANBERNIC-keys evdev layout (MENU b8 stays free for pocket-ui).
guid=${BASEOS_SDL_GUID:-${BRICK_SDL_GUID:-19000000010000000100000000010000}}
mapping="$guid,ANBERNIC-keys,a:b0,b:b1,y:b2,x:b3,leftshoulder:b4,rightshoulder:b5,back:b6,start:b7,lefttrigger:b10,righttrigger:b11,dpup:h0.1,dpdown:h0.4,dpleft:h0.8,dpright:h0.2,"
case "${ANALOG_STICKS:-0}" in
  1) mapping="${mapping}leftx:a0,lefty:a1,leftstick:b9," ;;
  2) mapping="${mapping}leftx:a0,lefty:a1,rightx:a2,righty:a3,leftstick:b9,rightstick:b12," ;;
esac
printf '%s\n' "$mapping" >"$gcdb"
export SDL_GAMECONTROLLERCONFIG_FILE="$gcdb"
export SDL_GAMECONTROLLERCONFIG="$mapping"
export sdl_controllerconfig="$mapping"

# Update $PICO8_HOME/sdl_controllers.txt for our GUID while preserving any other controller lines.
ctrl_file="$PICO8_HOME/sdl_controllers.txt"
ctrl_tmp="$ctrl_file.tmp.$$"
{
  if [ -f "$ctrl_file" ] && [ ! -L "$ctrl_file" ]; then
    while IFS= read -r _line || [ -n "$_line" ]; do
      case "$_line" in
        "${guid},"*) continue ;;
        *) printf '%s\n' "$_line" ;;
      esac
    done <"$ctrl_file"
  fi
  printf '%s\n' "$mapping"
} >"$ctrl_tmp" && mv -f "$ctrl_tmp" "$ctrl_file" || rm -f "$ctrl_tmp"

export LD_LIBRARY_PATH="$app/portmaster/lib:/usr/lib:/usr/lib/aarch64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export SDL_VIDEODRIVER=mali SDL_AUDIODRIVER=alsa SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS=1
export BRICK_PORTMASTER_HOME="${BRICK_PORTMASTER_HOME:-$run/portmaster-empty}"
export BRICK_PORTMASTER_REPLACE_ASOUND=1
export BRICK_PORTMASTER_BIND_STORAGE=1

. "$app/portmaster/session-asound.sh"
baseos_prepare_session_asound "$session_dir/asound.conf" "$run" "$session_dir/alsa.conf"

# BaseOS's BusyBox wget lacks HTTPS/SSL support, breaking PICO-8 Splore BBS downloads.
# When curl is available, expose a private HTTPS-capable wget shim ahead of PATH in the launch wrapper.
curl_bin=$(command -v curl 2>/dev/null || true)
session_bin=
if [ -n "$curl_bin" ] && [ -x "$curl_bin" ]; then
  session_bin="$session_dir/bin"
  mkdir -p "$session_bin"
  chmod 0700 "$session_bin"
  cat >"$session_bin/wget" <<'WGET_SHIM_EOF'
#!/bin/sh
# POSIX sh wget-to-curl shim for PICO-8 Splore BBS downloads (full TLS verification, no eval).
set -eu
set -f

curl_bin=${PICO8_WGET_CURL:-}
if [ -z "$curl_bin" ] || [ ! -x "$curl_bin" ]; then
  curl_bin=$(command -v curl 2>/dev/null || true)
fi
if [ -z "$curl_bin" ] || [ ! -x "$curl_bin" ]; then
  echo "wget: curl is not available" >&2
  exit 127
fi

if [ -z "${SSL_CERT_FILE:-}" ] && [ -r /etc/ssl/certs/ca-certificates.crt ]; then
  SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt
  export SSL_CERT_FILE
fi
if [ -z "${CURL_CA_BUNDLE:-}" ] && [ -n "${SSL_CERT_FILE:-}" ]; then
  CURL_CA_BUNDLE=$SSL_CERT_FILE
  export CURL_CA_BUNDLE
fi

_cr=$(printf '\r')
_nl='
'

reject_ctl() {
  case "$1" in
    *"$_cr"*|*"$_nl"*)
      echo "wget: invalid control character in $2" >&2
      exit 2
      ;;
  esac
}

has_out_doc=0
out_doc=
dir_prefix=
timeout=
tries=
user_agent=
no_clobber=0
resume=0
end_opts=0

_n=$#
while [ "$_n" -gt 0 ]; do
  _arg=$1
  shift
  _n=$((_n - 1))

  if [ "$end_opts" = 1 ]; then
    set -- ${1+"$@"} "U:$_arg"
    continue
  fi

  case "$_arg" in
    --)
      end_opts=1
      ;;
    --quiet|--no-verbose|--content-disposition|--no-check-certificate)
      # Never map --no-check-certificate to curl -k/--insecure; keep normal TLS certificate verification.
      ;;
    --no-clobber)
      no_clobber=1
      ;;
    --continue)
      resume=1
      ;;
    --output-document=*)
      out_doc=${_arg#--output-document=}
      [ -n "$out_doc" ] || { echo "wget: --output-document requires a non-empty argument" >&2; exit 2; }
      has_out_doc=1
      ;;
    --output-document)
      [ "$_n" -gt 0 ] || { echo "wget: --output-document requires an argument" >&2; exit 2; }
      out_doc=$1; shift; _n=$((_n - 1))
      [ -n "$out_doc" ] || { echo "wget: --output-document requires a non-empty argument" >&2; exit 2; }
      has_out_doc=1
      ;;
    --directory-prefix=*)
      dir_prefix=${_arg#--directory-prefix=}
      ;;
    --directory-prefix)
      [ "$_n" -gt 0 ] || { echo "wget: --directory-prefix requires an argument" >&2; exit 2; }
      dir_prefix=$1; shift; _n=$((_n - 1))
      ;;
    --timeout=*)
      timeout=${_arg#--timeout=}
      [ -n "$timeout" ] || { echo "wget: --timeout requires a value" >&2; exit 2; }
      ;;
    --timeout)
      [ "$_n" -gt 0 ] || { echo "wget: --timeout requires an argument" >&2; exit 2; }
      timeout=$1; shift; _n=$((_n - 1))
      [ -n "$timeout" ] || { echo "wget: --timeout requires a value" >&2; exit 2; }
      ;;
    --tries=*)
      tries=${_arg#--tries=}
      [ -n "$tries" ] || { echo "wget: --tries requires a value" >&2; exit 2; }
      ;;
    --tries)
      [ "$_n" -gt 0 ] || { echo "wget: --tries requires an argument" >&2; exit 2; }
      tries=$1; shift; _n=$((_n - 1))
      [ -n "$tries" ] || { echo "wget: --tries requires a value" >&2; exit 2; }
      ;;
    --user-agent=*)
      user_agent=${_arg#--user-agent=}
      ;;
    --user-agent)
      [ "$_n" -gt 0 ] || { echo "wget: --user-agent requires an argument" >&2; exit 2; }
      user_agent=$1; shift; _n=$((_n - 1))
      ;;
    --header=*)
      _hdr=${_arg#--header=}
      if [ -n "$_hdr" ]; then
        reject_ctl "$_hdr" "header"
        set -- ${1+"$@"} "H:$_hdr"
      fi
      ;;
    --header)
      [ "$_n" -gt 0 ] || { echo "wget: --header requires an argument" >&2; exit 2; }
      _hdr=$1; shift; _n=$((_n - 1))
      if [ -n "$_hdr" ]; then
        reject_ctl "$_hdr" "header"
        set -- ${1+"$@"} "H:$_hdr"
      fi
      ;;
    --*)
      # Skip unknown long options safely without failing or forwarding them to curl.
      ;;
    -?*)
      _cl=${_arg#-}
      while [ -n "$_cl" ]; do
        case "$_cl" in
          nc*)
            no_clobber=1
            _cl=${_cl#nc}
            ;;
          nv*)
            _cl=${_cl#nv}
            ;;
          nd*)
            _cl=${_cl#nd}
            ;;
          q*)
            _cl=${_cl#q}
            ;;
          S*)
            _cl=${_cl#S}
            ;;
          c*)
            resume=1
            _cl=${_cl#c}
            ;;
          O*)
            _val=${_cl#O}
            _cl=
            if [ -z "$_val" ]; then
              [ "$_n" -gt 0 ] || { echo "wget: -O requires an argument" >&2; exit 2; }
              _val=$1; shift; _n=$((_n - 1))
            fi
            [ -n "$_val" ] || { echo "wget: -O requires a non-empty argument" >&2; exit 2; }
            out_doc=$_val
            has_out_doc=1
            ;;
          P*)
            _val=${_cl#P}
            _cl=
            if [ -z "$_val" ]; then
              [ "$_n" -gt 0 ] || { echo "wget: -P requires an argument" >&2; exit 2; }
              _val=$1; shift; _n=$((_n - 1))
            fi
            dir_prefix=$_val
            ;;
          T*)
            _val=${_cl#T}
            _cl=
            if [ -z "$_val" ]; then
              [ "$_n" -gt 0 ] || { echo "wget: -T requires an argument" >&2; exit 2; }
              _val=$1; shift; _n=$((_n - 1))
            fi
            [ -n "$_val" ] || { echo "wget: -T requires a value" >&2; exit 2; }
            timeout=$_val
            ;;
          t*)
            _val=${_cl#t}
            _cl=
            if [ -z "$_val" ]; then
              [ "$_n" -gt 0 ] || { echo "wget: -t requires an argument" >&2; exit 2; }
              _val=$1; shift; _n=$((_n - 1))
            fi
            [ -n "$_val" ] || { echo "wget: -t requires a value" >&2; exit 2; }
            tries=$_val
            ;;
          U*)
            _val=${_cl#U}
            _cl=
            if [ -z "$_val" ]; then
              [ "$_n" -gt 0 ] || { echo "wget: -U requires an argument" >&2; exit 2; }
              _val=$1; shift; _n=$((_n - 1))
            fi
            user_agent=$_val
            ;;
          *)
            echo "wget: unsupported short option: -$_cl" >&2
            exit 2
            ;;
        esac
      done
      ;;
    *)
      set -- ${1+"$@"} "U:$_arg"
      ;;
  esac
done

timeout_val=
if [ -n "$timeout" ]; then
  case "$timeout" in
    .|*[!0-9.]*|*.*.*)
      echo "wget: invalid timeout: $timeout" >&2
      exit 2
      ;;
  esac
  case "$timeout" in
    *[1-9]*) timeout_val=$timeout ;;
    *) timeout_val= ;;
  esac
fi

retry_val=
if [ -n "$tries" ]; then
  case "$tries" in
    *[!0-9]*)
      echo "wget: invalid tries: $tries" >&2
      exit 2
      ;;
  esac
  _tn=$tries
  while :; do
    case "$_tn" in
      0?*) _tn=${_tn#0} ;;
      *) break ;;
    esac
  done
  if [ "$_tn" = 0 ]; then
    # GNU wget -t 0 / --tries=0 means unlimited retries; map to bounded retries (never --retry 0).
    retry_val=10
  elif [ "$_tn" = 1 ]; then
    retry_val=
  else
    _r=$((_tn - 1))
    [ "$_r" -gt 20 ] && _r=20
    retry_val=$_r
  fi
fi

_url_count=0
for _item in ${1+"$@"}; do
  case "$_item" in
    U:*)
      _u=${_item#U:}
      reject_ctl "$_u" "URL"
      case "$_u" in
        http://*|https://*)
          _url_count=$((_url_count + 1))
          ;;
        *)
          echo "wget: unsupported URL scheme: $_u" >&2
          exit 2
          ;;
      esac
      ;;
  esac
done
if [ "$_url_count" -eq 0 ]; then
  echo "wget: missing URL" >&2
  exit 2
fi

derive_filename() {
  _du=${1%%#*}
  _du=${_du%%\?*}
  _ns=${_du#*://}
  case "$_ns" in
    */*) _dp=${_ns#*/} ;;
    *)   _dp= ;;
  esac
  _dn=${_dp##*/}
  case "$_dn" in
    ''|.|..) _dn=index.html ;;
  esac
  printf '%s' "$_dn"
}

invoke_curl() {
  _imode=$1
  _idest=$2
  _iurl=$3
  shift 3
  _cnt=$#
  set -- ${1+"$@"} -fsSL --proto '=http,https' --proto-redir '=http,https'
  if [ -n "$timeout_val" ]; then
    set -- "$@" --connect-timeout "$timeout_val" --max-time "$timeout_val"
  fi
  if [ -n "$retry_val" ]; then
    set -- "$@" --retry "$retry_val"
  fi
  if [ -n "$user_agent" ]; then
    set -- "$@" -A "$user_agent"
  fi
  while [ "$_cnt" -gt 0 ]; do
    _it=$1
    shift
    _cnt=$((_cnt - 1))
    case "$_it" in
      H:*) set -- "$@" -H "${_it#H:}" ;;
    esac
  done
  if [ "$resume" = 1 ] && [ "$_imode" = file ]; then
    set -- "$@" -C -
  fi
  case "$_imode" in
    stdout)
      "$curl_bin" "$@" -- "$_iurl"
      ;;
    file)
      "$curl_bin" "$@" -o "$_idest" -- "$_iurl"
      ;;
    append)
      "$curl_bin" "$@" -- "$_iurl" >>"$_idest"
      ;;
  esac
}

_url_idx=0
for _item in ${1+"$@"}; do
  case "$_item" in
    U:*)
      _u=${_item#U:}
      _url_idx=$((_url_idx + 1))
      if [ "$has_out_doc" = 1 ]; then
        if [ "$out_doc" = "-" ]; then
          invoke_curl stdout "" "$_u" ${1+"$@"}
        elif [ "$_url_idx" -eq 1 ]; then
          if [ "$no_clobber" = 1 ] && { [ -e "$out_doc" ] || [ -L "$out_doc" ]; }; then
            break
          fi
          invoke_curl file "$out_doc" "$_u" ${1+"$@"}
        else
          invoke_curl append "$out_doc" "$_u" ${1+"$@"}
        fi
      else
        _fname=$(derive_filename "$_u")
        if [ -n "$dir_prefix" ]; then
          mkdir -p "$dir_prefix"
          _dp=$dir_prefix
          while :; do
            case "$_dp" in
              /|'') break ;;
              */) _dp=${_dp%/} ;;
              *) break ;;
            esac
          done
          if [ "$_dp" = "/" ]; then
            _base="/$_fname"
          else
            _base="$_dp/$_fname"
          fi
        else
          case "$_fname" in
            -*) _base="./$_fname" ;;
            *) _base=$_fname ;;
          esac
        fi
        if [ "$no_clobber" = 1 ]; then
          if [ -e "$_base" ] || [ -L "$_base" ]; then
            continue
          fi
          invoke_curl file "$_base" "$_u" ${1+"$@"}
        elif [ "$resume" = 1 ]; then
          invoke_curl file "$_base" "$_u" ${1+"$@"}
        else
          _dest=$_base
          if [ -e "$_dest" ] || [ -L "$_dest" ]; then
            _sfx=1
            while [ -e "${_base}.${_sfx}" ] || [ -L "${_base}.${_sfx}" ]; do
              _sfx=$((_sfx + 1))
            done
            _dest="${_base}.${_sfx}"
          fi
          invoke_curl file "$_dest" "$_u" ${1+"$@"}
        fi
      fi
      ;;
  esac
done
WGET_SHIM_EOF
  chmod 0700 "$session_bin/wget"
  export PICO8_SESSION_BIN="$session_bin"
  export PICO8_WGET_CURL="$curl_bin"
else
  unset PICO8_SESSION_BIN PICO8_WGET_CURL 2>/dev/null || :
fi

export PICO8_EXEC_BIN="$exec_bin"
export PICO8_HOME PICO8_CARTS_ROOT="$CARTS_ROOT" PICO8_MODE="$mode" PICO8_CART="$cart"
cat >"$wrapper" <<'EOF'
#!/bin/sh
if [ -n "${PICO8_SESSION_BIN:-}" ]; then
  PATH="$PICO8_SESSION_BIN${PATH:+:$PATH}"
  export PATH
fi
if [ "$PICO8_MODE" = splore ]; then
  exec "$PICO8_EXEC_BIN" -home "$PICO8_HOME" -root_path "$PICO8_CARTS_ROOT" -splore
else
  exec "$PICO8_EXEC_BIN" -home "$PICO8_HOME" -root_path "$PICO8_CARTS_ROOT" -run "$PICO8_CART"
fi
EOF
chmod 0700 "$wrapper"

if [ -n "${SWAYSOCK:-}" ]; then
  "$fb" --ipc-send "$SWAYSOCK" "pocket_port begin $$" >/dev/null || { echo 'PICO-8: cannot hand over the display' >&2; exit 1; }
  registered=1
fi
set +e
"$app/bin/portmaster-exec" "$wrapper"
rc=$?
exit "$rc"
