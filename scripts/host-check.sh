#!/bin/sh
# What does this Linux system offer pocket-ui? Run it on the handheld itself, from a shell, before porting pocket-ui to a
# system it does not know. It needs only sh and the usual small tools (coreutils or BusyBox), no Python and no compiler.
#   scripts/host-check.sh [--url HTTPS_ADDRESS] [--volume] [--data-dir DIR] [--rom-dir DIR]
#     --url HTTPS_ADDRESS  also make one real HTTPS request to this address (nothing goes online without it)
#     --volume             also set the volume to the level it already has, mute it and unmute it (the speaker is switched on
#                          again at that level, so ask for it only where a sound is welcome)
#     --data-dir DIR       where settings and saves go (default /storage)
#     --rom-dir DIR        where the games are (default /storage/roms)
# One line per check:  STATUS TIER NAME: reason
#   ok       it was used and it works
#   missing  the system does not have it
#   broken   it is there but does not work
# The last line is tier=N, the highest tier whose lines, and those of every tier below it, are all ok:
#   1  the interface runs        machine, libc, proc-sys, tmp, runtime-dir, display, input, data-dir, rom-dir
#   2  playing and saving        sound, volume, power-off
#   3  complete                  sleep, wifi, bluetooth, online-https, online-certificates, online-route, online-clock,
#                                online-address (only with --url), tv
# Exit 0 = tier 1 or higher, 1 = tier 0, 2 = usage or no working folder for the check.
# What it does to the system: it writes one small file in each folder it checks and removes it again, and plays two streams of
# silence. It makes no sound: without --volume it only reads a level above 0 % and never sets it, mutes it or ends a mute.
# It never switches off, restarts or suspends: those commands are only looked up.
# What it can't tell: whether GBM and EGL draw a picture, and whether picture and sound come back after sleep. Try those by hand.
# HOST_CHECK_ROOT puts another folder in front of /proc, /sys, /dev, /etc, /usr and the default folders (used by the test).
# Test: scripts/test-host-check.sh
set -u
LC_ALL=C
export LC_ALL
R=${HOST_CHECK_ROOT:-}
URL="" LOUD="" DATA=$R/storage ROMS=$R/storage/roms
usage() {
    echo "usage: host-check.sh [--url HTTPS_ADDRESS] [--volume] [--data-dir DIR] [--rom-dir DIR]" >&2
    exit 2
}
while [ $# -gt 0 ]; do
    case $1 in
        --url|--data-dir|--rom-dir)
            { [ $# -ge 2 ] && [ -n "$2" ]; } || usage
            case $1 in --url) URL=$2 ;; --data-dir) DATA=$2 ;; --rom-dir) ROMS=$2 ;; esac
            shift 2 ;;
        --volume) LOUD=1; shift ;;
        *) usage ;;
    esac
done
case $URL in ''|https://?*) ;; *) echo "host-check: --url needs an https:// address" >&2; exit 2 ;; esac

work="" probe="" silenced="" untried=""
cleanup() {
    [ -z "$silenced" ] || volume unmute >/dev/null 2>&1
    [ -z "$probe" ] || rm -f "$probe"
    [ -z "$work" ] || rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP

failed1=0 failed2=0 failed3=0
# say STATUS TIER NAME REASON
say() {
    echo "$1 $2 $3: $4"
    if [ "$1" != ok ]; then
        case $2 in 1) failed1=1 ;; 2) failed2=1 ;; *) failed3=1 ;; esac
    fi
}
have() { command -v "$1" >/dev/null 2>&1; }
opens() { ( exec 3<"$1" ) 2>/dev/null; }
opens_rw() { [ -e "$1" ] && ( exec 3<>"$1" ) 2>/dev/null; }
# bounded SECONDS COMMAND...: the command's own exit code, or above 128 when it did not answer in time and was stopped.
# The guard looks every two seconds and ends by itself once the command is gone: a signal to a guard that is just starting can
# get lost, and the check would wait for the whole limit.
bounded() {
    limit=$1
    shift
    "$@" &
    child=$!
    (
        while [ "$limit" -gt 0 ]; do
            sleep 2
            kill -0 "$child" || exit 0
            limit=$((limit - 2))
        done
        kill "$child"
        sleep 1
        kill -9 "$child"
    ) >/dev/null 2>&1 &
    wait "$child" 2>/dev/null
}
# folder TIER NAME DIR: write a file, flush it to the disk, read it back and remove it.
folder() {
    if [ ! -d "$3" ]; then say missing "$1" "$2" "there is no folder $3"; return; fi
    probe=$(mktemp "$3/.host-check.XXXXXX" 2>/dev/null) || { probe=""; say broken "$1" "$2" "can't create a file in $3"; return; }
    word="host-check $$"
    # A dd without conv=fsync flushes everything instead.
    { echo "$word" | dd of="$probe" conv=fsync || { echo "$word" >"$probe" && sync; }; } 2>/dev/null
    back=$(cat "$probe" 2>/dev/null)
    rm -f "$probe" 2>/dev/null
    if [ "$back" != "$word" ]; then say broken "$1" "$2" "a file written in $3 does not read back (is it full?)"
    elif [ -e "$probe" ]; then say broken "$1" "$2" "can't remove a file in $3"
    else say ok "$1" "$2" "$3 can be written and read back"
    fi
    probe=""
}

# --- tier 1: the interface runs ---
machine=$(uname -m 2>/dev/null)
if [ "$machine" = aarch64 ]; then say ok 1 machine "aarch64"
else say broken 1 machine "${machine:-unknown}, pocket-ui needs 64-bit ARM (aarch64)"; fi

# The builds need glibc 2.33 (the TrimUI Brick's) or 2.38 (every other handheld).
libc=$(ldd --version 2>&1 | head -n 1)
case $libc in
    *GLIBC*|*glibc*|*"GNU libc"*) libc=$(echo "$libc" | sed -n 's/.* \([0-9][0-9]*\.[0-9][0-9]*\)[^ ]*$/\1/p') ;;
    *) libc="" ;;
esac
for f in "$R/usr/lib/libc.so.6" "$R/lib/libc.so.6" "$R/lib64/libc.so.6" "$R/lib/aarch64-linux-gnu/libc.so.6"; do
    [ -z "$libc" ] && [ -r "$f" ] || continue
    libc=$(tr -c 'A-Za-z0-9 .' '\n' <"$f" | sed -n 's/.*release version \([0-9][0-9]*\.[0-9][0-9]*\).*/\1/p' | head -n 1)
done
major=${libc%%.*} minor=${libc#*.}
if [ -z "$libc" ]; then say missing 1 libc "no glibc found (musl and others can't start pocket-ui)"
elif [ "$major" -gt 2 ] || [ "$minor" -ge 38 ]; then say ok 1 libc "glibc $libc"
elif [ "$minor" -ge 33 ]; then say ok 1 libc "glibc $libc, enough for the glibc 2.33 build but not for the 2.38 one"
else say broken 1 libc "glibc $libc is too old, pocket-ui needs 2.33 or newer"; fi

if [ ! -d "$R/proc" ] || [ ! -d "$R/sys" ]; then say missing 1 proc-sys "/proc and /sys must both be mounted"
elif [ -n "$(head -n 1 "$R/proc/mounts" 2>/dev/null)" ] && [ -n "$(ls "$R/sys/class" 2>/dev/null)" ]; then say ok 1 proc-sys "/proc and /sys can be read"
else say broken 1 proc-sys "/proc/mounts or /sys/class can't be read"; fi

folder 1 tmp "${TMPDIR:-/tmp}"
if [ -n "${XDG_RUNTIME_DIR:-}" ]; then folder 1 runtime-dir "$XDG_RUNTIME_DIR"
else say missing 1 runtime-dir "XDG_RUNTIME_DIR is not set"; fi
work=$(mktemp -d "${TMPDIR:-/tmp}/host-check.XXXXXX" 2>/dev/null) || work=""

# A DRM card with a connector, or a 32-bit framebuffer. Only one program at a time can own the screen, except through a
# Wayland compositor, which owns it for everyone.
wayland=""
case ${WAYLAND_DISPLAY:-} in
    '') ;;
    /*) [ ! -S "$WAYLAND_DISPLAY" ] || wayland=1 ;;
    *) [ ! -S "${XDG_RUNTIME_DIR:-}/$WAYLAND_DISPLAY" ] || wayland=1 ;;
esac
card="" owner="" unknown="" connectors="" seen=""
for f in "$R"/dev/dri/card*; do
    [ -e "$f" ] || continue
    seen="${f#"$R"} can't be opened"
    opens_rw "$f" || continue
    seen="${f#"$R"} has no connector"
    name=${f##*/}
    found=""
    for c in "$R/sys/class/drm/$name"-*; do
        [ -d "$c" ] || continue
        c=${c##*/}
        c=${c#"$name"-}
        case $c in Writeback*) ;; *) found="$found $c" ;; esac
    done
    [ -n "$found" ] || continue
    connectors="$connectors$found"
    [ -z "$card" ] || continue
    card=${f#"$R"}
    clients=$R/sys/kernel/debug/dri/${name#card}/clients
    # Columns: command, process, device, master (y or n), ...
    if [ -r "$clients" ]; then owner=$(sed -n 's/^ *\(.*[^ ]\)  *[0-9][0-9]*  *[0-9][0-9]*  *y .*/\1/p' "$clients" | head -n 1)
    else unknown=", can't see whether another program owns the screen"; fi
done
bits=$(cat "$R/sys/class/graphics/fb0/bits_per_pixel" 2>/dev/null)
if [ -n "$card" ]; then
    case $owner in
        ''|pocket-*) say ok 1 display "$card opens, connectors:$connectors${unknown}" ;;
        *) if [ -n "$wayland" ]; then say ok 1 display "$card opens, connectors:$connectors, shown through $owner"
           else say broken 1 display "$owner owns the screen of $card, stop it before pocket-ui starts"; fi ;;
    esac
elif opens_rw "$R/dev/fb0"; then
    if [ "$bits" = 32 ]; then say ok 1 display "/dev/fb0 opens with 32 bits per pixel"
    else say broken 1 display "/dev/fb0 has ${bits:-an unknown number of} bits per pixel, pocket-ui needs 32"; fi
elif [ -e "$R/dev/fb0" ]; then say broken 1 display "/dev/fb0 can't be opened"
elif [ -n "$seen" ]; then say broken 1 display "$seen"
else say missing 1 display "neither a DRM card in /dev/dri nor /dev/fb0"; fi

all=0 open=0
for f in "$R"/dev/input/event*; do
    [ -e "$f" ] || continue
    all=$((all + 1))
    ! opens "$f" || open=$((open + 1))
done
if [ -n "${POCKETUI_DEVICE:-}" ]; then model="POCKETUI_DEVICE is $POCKETUI_DEVICE"
else model="POCKETUI_DEVICE is not set, so pocket-ui guesses the handheld"; fi
if [ $all -eq 0 ]; then say missing 1 input "no input device in /dev/input"
elif [ $open -eq 0 ]; then say broken 1 input "none of the $all input devices can be read"
else say ok 1 input "$open of $all input devices can be read, $model"; fi

folder 1 data-dir "$DATA"
folder 1 rom-dir "$ROMS"

# --- tier 2: playing and saving ---
silence() { bounded $(($2 + 8)) aplay -q -D "$1" -t raw -f S16_LE -r 48000 -c 2 -d "$2" /dev/zero >/dev/null 2>&1; }
# The second stream must start and end while the first one still plays: a menu sound over a game.
two_streams() {
    rm -f "$work/first"
    { silence "$1" 3; echo $? >"$work/first"; } &
    player=$!
    sleep 1
    silence "$1" 1
    second=$?
    overlap=1
    [ ! -e "$work/first" ] || overlap=0
    wait "$player"
    [ "$(cat "$work/first") $second $overlap" = "0 0 1" ]
}
if ! grep -q '^ *[0-9][0-9]* \[' "$R/proc/asound/cards" 2>/dev/null; then say missing 2 sound "no ALSA sound card"
elif ! have aplay; then say missing 2 sound "aplay is needed to try the sound card"
elif [ -z "$work" ]; then say broken 2 sound "not tried, it needs a folder for temporary files"
else
    state=broken reason="neither the ALSA device pipewire nor default plays"
    for pcm in pipewire default; do
        if two_streams "$pcm"; then state=ok reason="two silent streams at once through $pcm"; break; fi
        ! silence "$pcm" 1 || reason="$pcm plays only one stream at a time"
    done
    say $state 2 sound "$reason"
fi

level() { bounded 5 pactl get-sink-volume @DEFAULT_SINK@ 2>/dev/null | sed -n 's/^[^%]*[^0-9%]\([0-9][0-9]*\)%.*/\1/p' | head -n 1; }
muted() { bounded 5 pactl get-sink-mute @DEFAULT_SINK@ 2>/dev/null | sed -n 's/^Mute: \([a-z]*\).*/\1/p' | head -n 1; }
adapter() { bounded 5 volume "$1" >/dev/null 2>&1; }
if ! have volume; then say missing 2 volume "no volume command (volume N, volume mute, volume unmute)"
elif ! have pactl; then say missing 2 volume "no pactl command to read the level"
else
    was=$(level) mute=$(muted)
    # Setting a level above 0 % or ending a mute switches the speaker on, so that needs --volume. At 0 % all of it is silent.
    case $was:$mute:$LOUD in
        [0-9]*:yes:*)
            # Whoever muted it wants it quiet, also with --volume.
            if adapter mute && [ "$(muted)" = yes ]; then say ok 2 volume "at $was %, muted now, so only volume mute was tried"
            else say broken 2 volume "volume mute fails"; fi ;;
        [1-9]*:no:)
            untried=1
            say ok 2 volume "at $was %, not muted, only read (add --volume to try the command)" ;;
        [0-9]*:no:*)
            now="" bad=""
            if adapter "$was"; then now=$(level); fi
            if [ -z "$now" ] || [ $((now - was)) -gt 2 ] || [ $((was - now)) -gt 2 ]; then bad="volume $was does not keep the level at $was %"
            else
                silenced=1
                { adapter mute && [ "$(muted)" = yes ]; } || bad="volume mute does not mute"
                if adapter unmute && [ "$(muted)" = no ]; then silenced=""; else bad="${bad:+$bad, }volume unmute does not end the mute"; fi
            fi
            if [ -z "$bad" ]; then say ok 2 volume "set, mute and unmute work, still at $was %"
            else say broken 2 volume "$bad"; fi ;;
        *) say broken 2 volume "pactl does not say the level and whether it is muted" ;;
    esac
fi

# Looked up, never run. A script in systemctl's place is only read: it may not know --help.
if ! have systemctl; then say missing 2 power-off "no systemctl command"
else
    file=$(command -v systemctl)
    first=""
    { read -r first <"$file"; } 2>/dev/null
    case $first in
        '#!'*) words=$(cat "$file" 2>/dev/null) ;;
        *) words=$(bounded 5 systemctl --help 2>/dev/null) ;;
    esac
    case $words in *poweroff*) off=1 ;; *) off="" ;; esac
    case $words in *reboot*) again=1 ;; *) again="" ;; esac
    if [ "$off$again" = 11 ]; then say ok 2 power-off "systemctl knows poweroff and reboot (neither was tried)"
    else say broken 2 power-off "systemctl does not know poweroff and reboot"; fi
fi

# --- tier 3: complete ---
if [ ! -r "$R/sys/power/state" ]; then say missing 3 sleep "no /sys/power/state"
else
    case " $(cat "$R/sys/power/state") " in
        *" mem "*) say ok 3 sleep "the kernel can suspend to memory (not tried)" ;;
        *) say missing 3 sleep "the kernel can't suspend to memory" ;;
    esac
fi

if ! have nmcli; then say missing 3 wifi "no nmcli command"
elif bounded 10 nmcli -t -f NAME,UUID,TYPE,ACTIVE,STATE connection show >/dev/null 2>&1; then say ok 3 wifi "nmcli lists the saved networks"
else say broken 3 wifi "nmcli does not list the saved networks (is NetworkManager running?)"; fi

# bluetoothctl waits for its service without end when that is not running.
if ! have bluetoothctl; then say missing 3 bluetooth "no bluetoothctl command"
else
    case $(bounded 5 bluetoothctl show 2>/dev/null) in
        *Controller*) say ok 3 bluetooth "bluetoothctl shows an adapter" ;;
        *) say broken 3 bluetooth "bluetoothctl shows no adapter (is the Bluetooth service running?)" ;;
    esac
fi

# Game art, saves on a server and updates go through curl.
https=""
if ! have curl; then say missing 3 online-https "no curl command"
else
    case " $(bounded 5 curl -q --version 2>/dev/null | sed -n 's/^Protocols://p') " in
        *" https "*) https=1; say ok 3 online-https "curl speaks HTTPS" ;;
        *) say broken 3 online-https "this curl can't speak HTTPS" ;;
    esac
fi

# certificates FILE: it can be read and holds at least one certificate.
certificates() { grep -q '^-----BEGIN \(TRUSTED \)\{0,1\}CERTIFICATE-----' "$1" 2>/dev/null; }
# The variables win over the system's own list, in curl's order, so a wrong one is a fault even where that list is fine.
if [ -n "${CURL_CA_BUNDLE:-}" ]; then set -- CURL_CA_BUNDLE "$CURL_CA_BUNDLE"
elif [ -n "${SSL_CERT_DIR:-}" ]; then set -- SSL_CERT_DIR "$SSL_CERT_DIR"
elif [ -n "${SSL_CERT_FILE:-}" ]; then set -- SSL_CERT_FILE "$SSL_CERT_FILE"
else set --; fi
bundle=""
if [ $# -eq 2 ]; then
    # Only SSL_CERT_DIR names a folder. curl takes neither a folder for one of the files nor a file for the folder.
    if [ "$1" = SSL_CERT_DIR ]; then
        kind="a folder that can be read"
        if [ -d "$2" ] && [ -r "$2" ]; then set -- "$1" "$2" "$2"/*; fi
    else
        kind="a file that can be read"
        if [ -f "$2" ] && [ -r "$2" ]; then set -- "$1" "$2" "$2"; fi
    fi
    source=$1 place=$2 fits=""
    [ $# -eq 2 ] || fits=1
    shift 2
    for f in "$@"; do if certificates "$f"; then bundle=$place; break; fi; done
    if [ -n "$bundle" ]; then say ok 3 online-certificates "$bundle ($source)"
    elif [ -z "$fits" ]; then say broken 3 online-certificates "$source names $place, which is not $kind"
    else say broken 3 online-certificates "$source names $place, which holds no readable certificate"; fi
else
    there=""
    for f in /etc/ssl/certs/ca-certificates.crt /etc/ssl/cert.pem /etc/ssl/cacert.pem /etc/pki/tls/certs/ca-bundle.crt /etc/ssl/ca-bundle.pem; do
        [ -e "$R$f" ] || continue
        there=${there:-$f}
        if certificates "$R$f"; then bundle=$f; break; fi
    done
    if [ -n "$bundle" ]; then say ok 3 online-certificates "$bundle"
    elif [ -n "$there" ]; then say broken 3 online-certificates "$there holds no readable certificate"
    else say missing 3 online-certificates "no certificate list, such as /etc/ssl/certs/ca-certificates.crt"; fi
fi

# Columns: interface, destination, gateway, flags (bit 0: up), three counters, mask.
route=""
if [ -r "$R/proc/net/route" ]; then
    while read -r iface dest _ flags _ _ _ mask _; do
        case $dest:$mask:$flags in 00000000:00000000:*[13579BDFbdf]) route=$iface; break ;; esac
    done <"$R/proc/net/route"
fi
if [ -n "$route" ]; then say ok 3 online-route "the way to the internet is $route"
else say missing 3 online-route "no default route, connect to a network first"; fi

# Certificates are not valid yet for a clock that starts in 1970.
year=$(date +%Y 2>/dev/null)
case $year in
    ''|*[!0-9]*) say broken 3 online-clock "date does not say the year" ;;
    *) if [ "$year" -ge 2025 ]; then say ok 3 online-clock "the year is $year"
       else say broken 3 online-clock "the year is $year, set the clock from the network first"; fi ;;
esac

if [ -n "$URL" ]; then
    if [ -z "$https" ]; then say missing 3 online-address "not tried, it needs a curl with HTTPS"
    else
        # -q: a .curlrc that switches the certificate check off must not decide this.
        curl -q -fsSL --proto '=https' --proto-redir '=https' --max-time 8 -o /dev/null "$URL" >/dev/null 2>&1
        code=$?
        case $code in
            0) say ok 3 online-address "the address answers over HTTPS" ;;
            6) say broken 3 online-address "the name of the address was not found (DNS)" ;;
            7) say broken 3 online-address "no connection to the address" ;;
            22) say broken 3 online-address "the address answers with an error" ;;
            28) say broken 3 online-address "no answer within 8 seconds" ;;
            35|51|58|59|60|77|83|91) say broken 3 online-address "the certificate or the secure connection was refused (curl $code)" ;;
            *) say broken 3 online-address "the request failed (curl $code)" ;;
        esac
    fi
fi

# A TV is told apart from the built-in screen by the connector's name, so a compositor must pass on the kernel's names.
strange=""
if [ -n "$wayland" ] && have swaymsg; then
    for c in $(bounded 5 swaymsg -p -t get_outputs 2>/dev/null | sed -n 's/^Output \([^ ]*\).*/\1/p'); do
        case "$connectors " in *" $c "*) ;; *) strange="$strange $c" ;; esac
    done
fi
if [ -z "$connectors" ]; then say missing 3 tv "no DRM connector names, so a TV can't be recognised"
elif [ -n "$strange" ]; then say broken 3 tv "the compositor names its outputs$strange, the kernel has$connectors"
else
    case "$connectors " in
        *" HDMI-"*|*" DP-"*) say ok 3 tv "a TV can be recognised, connectors:$connectors" ;;
        *) say ok 3 tv "connector names are there, but none for a TV:$connectors" ;;
    esac
fi

[ -n "$URL" ] || echo "note: no real HTTPS request was made, name an address with --url to try one"
[ -z "$untried" ] || echo "note: the volume command was found but not tried, add --volume where a sound is welcome"
tier=0
if [ $failed1 -eq 0 ]; then
    tier=1
    if [ $failed2 -eq 0 ]; then
        tier=2
        [ $failed3 -ne 0 ] || tier=3
    fi
fi
echo "tier=$tier"
[ $tier -ge 1 ]
