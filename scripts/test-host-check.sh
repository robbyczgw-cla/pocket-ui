#!/bin/sh
# Test of scripts/host-check.sh: a made-up system (HOST_CHECK_ROOT) and a PATH that holds nothing but the small tools the check
# needs and stand-ins for the commands of the system. One thing at a time is taken away or broken, and the check must name it
# and lower the tier. No device, no network, no sound.
# Its four parts run side by side, each in a folder of its own.
#   sh scripts/test-host-check.sh        (under a minute; needs python3 to create two sockets)
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
CHECK=$HERE/host-check.sh
T=$(mktemp -d "${TMPDIR:-/tmp}/test-host-check.XXXXXX") || exit 2
trap 'rm -rf "${T:?}"' EXIT
trap 'exit 130' INT TERM
fails=0 cases=0
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); sed 's/^/     | /' "$T/out"; }
SHELL_PATH=$(command -v sh) SHELL_ARG=""
REAL_SLEEP=$(command -v sleep) REAL_MKTEMP=$(command -v mktemp)

TOOLS=$T/tools
mkdir "$TOOLS"
for t in cat dd grep head ls mktemp rm sed sync tr; do ln -s "$(command -v $t)" "$TOOLS/$t" || exit 2; done

# gone PATH...: takes parts of the made-up system away. They are moved inside $T and never deleted one by one.
gone() { for g in "$@"; do moved=$((moved + 1)); mv "$g" "$T/gone/$cases-$moved" || exit 2; done; }
# fake NAME: a stand-in from stdin. S is the folder with its state, every call goes to $S/calls.
fake() {
    [ ! -L "$BIN/$1" ] || gone "$BIN/$1"
    { echo '#!/bin/sh'; echo "S='$S'; echo \"$1 \$*\" >>\"\$S/calls\""; cat; } >"$BIN/$1"
    chmod +x "$BIN/$1"
}

# A complete system in a folder of its own: every check is ok and the tier is 3.
reset() {
    cases=$((cases + 1)) moved=0
    C=$T/case$cases
    ROOT=$C/root BIN=$C/bin S=$C/state TMP=$C/tmp RUN=$C/run
    mkdir -p "$ROOT/proc/asound" "$ROOT/proc/net" "$ROOT/sys/class/drm/card0-DSI-1" "$ROOT/sys/class/drm/card0-HDMI-A-1" \
        "$ROOT/sys/class/drm/card0-Writeback-1" "$ROOT/sys/power" "$ROOT/dev/dri" "$ROOT/dev/input" "$ROOT/etc/ssl/certs" \
        "$ROOT/storage/roms" "$BIN" "$S" "$TMP" "$RUN"
    echo "rootfs / rootfs rw 0 0" >"$ROOT/proc/mounts"
    printf ' 0 [Codec          ]: simple-card - Codec\n                      Codec\n' >"$ROOT/proc/asound/cards"
    printf 'Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n' >"$ROOT/proc/net/route"
    printf 'wlan0\t00000000\t010200C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\nwlan0\t000200C0\t00000000\t0001\t0\t0\t600\t00FFFFFF\t0\t0\t0\n' >>"$ROOT/proc/net/route"
    echo "freeze mem" >"$ROOT/sys/power/state"
    true >"$ROOT/dev/dri/card0"
    true >"$ROOT/dev/input/event0"
    true >"$ROOT/dev/input/event1"
    printf '# a list\n-----BEGIN CERTIFICATE-----\nMA==\n-----END CERTIFICATE-----\n' >"$ROOT/etc/ssl/certs/ca-certificates.crt"
    cp -P "$TOOLS"/* "$BIN/"
    echo mix >"$S/pcm-pipewire"; echo mix >"$S/pcm-default"
    echo 35 >"$S/level"; echo no >"$S/muted"; echo 0 >"$S/curl-exit"; true >"$S/calls"
    ENVS="XDG_RUNTIME_DIR=$RUN POCKETUI_DEVICE=example" ARGS=""
    echo 'echo aarch64' | fake uname
    echo 'echo "ldd (GNU libc) 2.41"' | fake ldd
    echo 'echo 2026' | fake date
    # The one-second pause of the check is a moment here. Its time limits, counted in steps of two seconds, stay as they are.
    # It keeps no record: one may outlive its case by a moment and must not write into a folder that is being removed.
    printf '#!/bin/sh\n[ "$1" != 1 ] || set -- 0.05\nexec %s "$1"\n' "$REAL_SLEEP" >"$BIN/sleep"
    chmod +x "$BIN/sleep"
    # The long stream plays until the short one is through, so nothing here depends on the speed of the computer.
    # mix: both at once. busy: the second is refused. queue: the second waits for the first. none: no such device.
    printf 'nap() { %s "$1"; }\n' "$REAL_SLEEP" >"$S/nap"
    fake aplay <<'FAKE'
. "$S/nap"
while [ $# -gt 1 ]; do case $1 in -D) pcm=$2 ;; -d) secs=$2 ;; esac; shift; done
[ "$1" = /dev/zero ] || exit 9
mode=$(cat "$S/pcm-$pcm")
[ "$mode" != none ] || exit 1
if [ "$secs" = 3 ]; then
    true >"$S/playing"
    n=0
    while [ "$mode" = mix ] && [ ! -e "$S/through" ] && [ $n -lt 500 ]; do n=$((n + 1)); nap 0.02; done
    nap 0.5
    rm -f "$S/playing"
    exit 0
fi
[ "$mode" != mix ] || { true >"$S/through"; exit 0; }
[ ! -e "$S/playing" ] || [ "$mode" = queue ] || exit 1
while [ -e "$S/playing" ]; do nap 0.02; done
# The first one's end is noted before the second can start.
nap 0.5
exit 0
FAKE
    fake volume <<'FAKE'
[ ! -e "$S/volume-ignores-$1" ] || exit 0
case $1 in
    mute) echo yes >"$S/muted" ;;
    unmute) echo no >"$S/muted" ;;
    ''|*[!0-9]*) exit 2 ;;
    *) echo "$1" >"$S/level"; echo no >"$S/muted" ;;
esac
# A call that leaves the speaker on at a level above 0 % can be heard on a real handheld.
[ "$(cat "$S/muted")" = yes ] || [ "$(cat "$S/level")" = 0 ] || echo "volume $1" >>"$S/audible"
FAKE
    fake pactl <<'FAKE'
l=$(cat "$S/level")
case $1 in
    get-sink-volume) echo "Volume: front-left: 22937 /  $l% / -27.36 dB,   front-right: 22937 /  $l% / -27.36 dB" ;;
    get-sink-mute) echo "Mute: $(cat "$S/muted")" ;;
esac
FAKE
    # No first line that names a shell: to the check this is a program, which it asks for its help.
    { echo "echo \"systemctl \$*\" >>'$S/calls'"; echo '[ "$1" = --help ] && echo "poweroff reboot suspend"'; } >"$BIN/systemctl"
    chmod +x "$BIN/systemctl"
    echo '[ "$*" = "-t -f NAME,UUID,TYPE,ACTIVE,STATE connection show" ] || exit 2; echo "home:1:802-11-wireless:yes:activated"' | fake nmcli
    echo 'echo "Controller 00:00:5E:00:53:01 (public)"' | fake bluetoothctl
    fake curl <<'FAKE'
case " $* " in
    *" --version "*) echo "curl 8.11.0"; echo "Protocols: $(cat "$S/protocols" 2>/dev/null || echo "file http https")"; echo "Features: SSL" ;;
    *) exit "$(cat "$S/curl-exit")" ;;
esac
FAKE
}
run() {
    # shellcheck disable=SC2086
    env -i PATH="$BIN" HOST_CHECK_ROOT="$ROOT" TMPDIR="$TMP" $ENVS "$SHELL_PATH" $SHELL_ARG "$CHECK" $ARGS >"$T/out" 2>"$T/err"
    rc=$?
}
# expect LABEL TIER [LINE...]: the tier in the last line, its exit code, every LINE (its beginning), nothing on stderr,
# nothing left behind and, unless --volume asked for it, no call that can be heard. No line but the named ones may be other than ok.
expect() {
    label=$1 tier=$2
    shift 2
    run
    want=0
    [ "$tier" -ge 1 ] || want=1
    wrong=""
    [ "$(tail -n 1 "$T/out")" = "tier=$tier" ] || wrong="$wrong, not tier=$tier"
    [ $rc -eq $want ] || wrong="$wrong, exit $rc"
    [ ! -s "$T/err" ] || wrong="$wrong, stderr: $(head -n 2 "$T/err")"
    [ -z "$(find "$C" -name '*host-check.*')" ] || wrong="$wrong, files left behind"
    case " $ARGS " in *" --volume "*) ;; *) [ ! -e "$S/audible" ] || wrong="$wrong, audible without --volume: $(head -n 1 "$S/audible")" ;; esac
    others=$(grep -c '^missing \|^broken ' "$T/out")
    for l in "$@"; do
        case $l in ok*) ;; *) others=$((others - 1)) ;; esac
        found=""
        while IFS= read -r have; do case $have in "$l"*) found=1 ;; esac; done <"$T/out"
        [ -n "$found" ] || wrong="$wrong, no line '$l'"
    done
    [ "$others" -eq 0 ] || wrong="$wrong, other lines are not ok"
    if [ -z "$wrong" ]; then ok "$label"; else bad "$label$wrong"; fi
}
calls() { grep -c "$1" "$S/calls"; }
# that LABEL COMMAND...: the command succeeds.
that() { what=$1; shift; if "$@"; then ok "$what"; else bad "$what"; fi; }

part_shells() {
# --- a complete system, in every shell a handheld may have ---
names="machine libc proc-sys tmp runtime-dir display input data-dir rom-dir sound volume power-off sleep wifi bluetooth online-https online-certificates online-route online-clock"
for shell in sh dash "bash --posix" "busybox sh"; do
    SHELL_PATH=$(command -v "${shell%% *}") || continue
    SHELL_ARG=""
    case $shell in *" "*) SHELL_ARG=${shell#* } ;; esac
    # A BusyBox shell may prefer its own uname to the stand-in, then this computer's processor decides about tier 1.
    set -- 3 2 "ok 1 machine"
    case $shell in busybox*)
        reset
        [ "$(PATH=$BIN "$SHELL_PATH" sh -c 'uname -m')" = aarch64 ] || set -- 0 0 "broken 1 machine" ;;
    esac
    reset; ARGS="--url https://example.org/"
    expect "a complete system reaches tier $1 under $shell" "$1" "$3" "ok 3 online-address: the address answers over HTTPS"
    that "one line for every check, in order" [ "$(sed -n 's/^[a-z]* [123] \([a-z-]*\): ..*/\1/p' "$T/out" | tr '\n' ' ')" = "$names online-address tv " ]
    reset; gone "$BIN/curl"
    expect "no curl, no tier 3, under $shell" "$2" "$3" "missing 3 online-https"
done
}

part_basics() {
# --- tier 1 ---
( cd "$T" && python3 -I -c 'import socket
for n in ("sock1", "sock2"): socket.socket(socket.AF_UNIX).bind(n)' ) || exit 2
reset; echo 'echo x86_64' | fake uname; expect "another processor" 0 "broken 1 machine: x86_64"
reset; echo 'echo "musl libc (aarch64)" >&2; exit 1' | fake ldd; expect "musl instead of glibc" 0 "missing 1 libc"
reset; echo 'echo "ldd (GNU libc) 2.31"' | fake ldd; expect "an old glibc" 0 "broken 1 libc: glibc 2.31 is too old"
reset; echo 'echo "ldd (Debian GLIBC 2.36-9+deb12u9) 2.36"' | fake ldd
expect "a glibc for one of the two builds" 3 "ok 1 libc: glibc 2.36, enough for the glibc 2.33 build"
reset; gone "$BIN/ldd"; mkdir -p "$ROOT/usr/lib"
printf '\000\001GNU C Library (GNU libc) stable release version 2.40.\n\000' >"$ROOT/usr/lib/libc.so.6"
expect "no ldd: the library itself says its version" 3 "ok 1 libc: glibc 2.40"
reset; gone "$ROOT/proc/mounts"; expect "/proc is there but empty" 0 "broken 1 proc-sys"
reset; gone "$ROOT/sys"
expect "no /sys" 0 "missing 1 proc-sys" "broken 1 display: /dev/dri/card0 has no connector" "missing 3 sleep" "missing 3 tv"
reset; ENVS="XDG_RUNTIME_DIR=$C/none"; expect "a runtime folder that does not exist" 0 "missing 1 runtime-dir: there is no folder"
reset; ENVS=""; expect "no runtime folder" 0 "missing 1 runtime-dir: XDG_RUNTIME_DIR is not set"
reset; gone "$ROOT/storage/roms"; expect "no folder for the games" 0 "missing 1 rom-dir"
reset; mkdir "$C/games"; ARGS="--rom-dir $C/games --data-dir $C/nothing"
expect "other folders" 0 "ok 1 rom-dir: $C/games" "missing 1 data-dir: there is no folder $C/nothing"
reset; printf 'for t in "$@"; do :; done; case $t in "%s"/*) exit 1 ;; esac; exec %s "$@"\n' "$ROOT/storage/roms" "$REAL_MKTEMP" | fake mktemp
expect "a games folder that can't be written" 0 "broken 1 rom-dir: can't create a file"
reset; echo 'exit 0' | fake dd; expect "a full disk" 0 "broken 1 tmp" "broken 1 runtime-dir" "broken 1 data-dir" "broken 1 rom-dir"
reset; echo 'exit 1' | fake dd; expect "a dd that can't flush: sync does it" 3
reset; gone "$ROOT/dev/dri/card0"; expect "no screen at all" 0 "missing 1 display" "missing 3 tv"
mkdir "$ROOT/dev/dri/card0"; expect "a card that can't be opened" 0 "broken 1 display: /dev/dri/card0 can't be opened" "missing 3 tv"
reset; gone "$ROOT/dev/dri/card0"; mkdir -p "$ROOT/sys/class/graphics/fb0"; true >"$ROOT/dev/fb0"
echo 32 >"$ROOT/sys/class/graphics/fb0/bits_per_pixel"; expect "a 32-bit framebuffer instead of a card" 2 "ok 1 display: /dev/fb0" "missing 3 tv"
echo 16 >"$ROOT/sys/class/graphics/fb0/bits_per_pixel"; expect "a 16-bit framebuffer" 0 "broken 1 display: /dev/fb0 has 16" "missing 3 tv"
clients() {
    mkdir -p "$ROOT/sys/kernel/debug/dri/0"
    printf '             command  tgid dev master a   uid      magic\n%s\n' "$1" >"$ROOT/sys/kernel/debug/dri/0/clients"
}
reset; clients '        other   412   0   n    y     0          0'; expect "another program uses the card without owning it" 3
clients '        pocket-ui   412   0   y    y     0          0'; expect "pocket-ui itself owns the screen" 3
clients '            other ui   412   0   y    y     0          0'; expect "another program owns the screen" 0 "broken 1 display: other ui owns the screen"
mv "$T/sock1" "$RUN/wayland-1"; ENVS="$ENVS WAYLAND_DISPLAY=wayland-1"; expect "a compositor owns the screen for everyone" 3 "ok 1 display"
echo 'echo "Output HDMI-A-1 (focused)"; echo "  Current mode: 1920x1080"' | fake swaymsg
expect "the compositor passes on the connector's name" 3 "ok 3 tv"
echo 'echo "Output WL-1 (focused)"' | fake swaymsg; expect "the compositor makes up a name" 2 "broken 3 tv: the compositor names its outputs WL-1"
reset; gone "$ROOT"/dev/input/event*; expect "no input device" 0 "missing 1 input"
mv "$T/sock2" "$ROOT/dev/input/event0"; expect "input that can't be read" 0 "broken 1 input"
}

part_sound() {
# --- it changes nothing and says what it did not do ---
reset
expect "without --url the tier stands" 3
that "and the missing request is named" grep -q '^note: no real HTTPS request was made' "$T/out"
that "without --url nothing goes online" [ "$(calls '^curl')" = 1 ]
that "systemctl was only asked for its help" [ "$(calls '^systemctl')" = "$(calls '^systemctl --help$')" ]
that "the volume is as before" [ "$(cat "$S/level") $(cat "$S/muted")" = "35 no" ]
that "a level that can be heard is only read" [ "$(calls '^volume')" = 0 ]
that "and the check says so" grep -q '^note: the volume command was found but not tried' "$T/out"
that "only silence was played" [ "$(calls '^aplay .*/dev/zero$')" = "$(calls '^aplay')" ]
ENVS="XDG_RUNTIME_DIR=$RUN"
expect "POCKETUI_DEVICE may be unset, with a hint" 3 "ok 1 input: 2 of 2 input devices can be read, POCKETUI_DEVICE is not set"

# --- usage ---
for ARGS in "--volume 35" "--volume=35" "--url http://example.org/" "--url" "--url https://" "--data-dir" "--nonsense" "extra"; do
    run
    that "refused: $ARGS" [ "$rc $(wc -c <"$T/out" | tr -d ' ') $(grep -c . "$T/err")" = "2 0 1" ]
done

# --- tier 2 ---
reset; echo '--- no soundcards ---' >"$ROOT/proc/asound/cards"; expect "no sound card" 1 "missing 2 sound: no ALSA sound card"
reset; gone "$BIN/aplay"; expect "nothing to try the sound with" 1 "missing 2 sound: aplay"
reset; echo none >"$S/pcm-pipewire"; expect "sound without PipeWire" 3 "ok 2 sound: two silent streams at once through default"
reset; echo none >"$S/pcm-pipewire"; echo none >"$S/pcm-default"; expect "a card that does not play" 1 "broken 2 sound: neither"
echo busy >"$S/pcm-default"; expect "one stream at a time" 1 "broken 2 sound: default plays only one stream"
echo queue >"$S/pcm-default"; expect "a second stream that waits for the first" 1 "broken 2 sound: default plays only one stream"
reset; gone "$BIN/volume"; expect "no volume command" 1 "missing 2 volume: no volume command"
reset; gone "$BIN/pactl"; expect "no way to read the level" 1 "missing 2 volume: no pactl"
reset; echo 'exit 1' | fake pactl; expect "a sound server that does not answer" 1 "broken 2 volume: pactl"
reset; ARGS=--volume; expect "with --volume the command is tried at the level it has" 3 "ok 2 volume: set, mute and unmute work, still at 35 %"
that "that level and no other, and it is back afterwards" [ "$(grep '^volume' "$S/calls" | tr '\n' ',') $(cat "$S/level") $(cat "$S/muted")" = "volume 35,volume mute,volume unmute, 35 no" ]
that "nothing is left to hint at" [ "$(grep -c '^note: the volume' "$T/out")" = 0 ]
reset; echo 0 >"$S/level"; expect "at 0 % the command is tried without --volume" 3 "ok 2 volume: set, mute and unmute work, still at 0 %"
that "and stays at 0 %" [ "$(cat "$S/level") $(cat "$S/muted")" = "0 no" ]
reset; ARGS=--volume; true >"$S/volume-ignores-mute"; expect "mute does nothing" 1 "broken 2 volume: volume mute does not mute"
reset; ARGS=--volume; true >"$S/volume-ignores-unmute"; expect "unmute does nothing" 1 "broken 2 volume: volume unmute"
reset; ARGS=--volume; echo 'exit 2' | fake volume; expect "volume takes no level" 1 "broken 2 volume: volume 35"
reset; echo yes >"$S/muted"; expect "a muted system" 3 "ok 2 volume: at 35 %, muted now"
that "stays muted all the time" [ "$(cat "$S/muted") $(calls '^volume mute$')" = "yes $(calls '^volume')" ]
reset; echo yes >"$S/muted"; ARGS=--volume; expect "a muted system, with --volume" 3 "ok 2 volume: at 35 %, muted now"
that "stays muted as well" [ "$(cat "$S/muted") $(calls '^volume mute$') $(ls "$S" | grep -c '^audible$')" = "yes $(calls '^volume') 0" ]
reset; gone "$BIN/systemctl"; expect "no systemctl" 1 "missing 2 power-off"
echo 'case $1 in suspend|reboot|poweroff) ;; esac' | fake systemctl; expect "a script as systemctl" 3 "ok 2 power-off"
that "a script as systemctl is read, never run" [ "$(calls '^systemctl')" = 0 ]
echo 'exit 1' | fake systemctl; expect "a systemctl that can't switch off" 1 "broken 2 power-off"

# --- a lower tier holds back the higher ones ---
reset; echo 'echo x86_64' | fake uname; gone "$BIN/volume"; expect "tier 1 decides first" 0 "broken 1 machine" "missing 2 volume"
reset; gone "$BIN/volume" "$BIN/nmcli"; expect "tier 2 decides before tier 3" 1 "missing 2 volume" "missing 3 wifi"
}

part_online() {
# --- tier 3 ---
reset; echo freeze >"$ROOT/sys/power/state"; expect "no suspend to memory" 2 "missing 3 sleep"
reset; gone "$BIN/nmcli"; expect "no nmcli" 2 "missing 3 wifi"
echo 'exit 8' | fake nmcli; expect "NetworkManager is not running" 2 "broken 3 wifi"
reset; gone "$BIN/bluetoothctl"; expect "no bluetoothctl" 2 "missing 3 bluetooth"
echo 'echo "No default controller available"; exit 1' | fake bluetoothctl; expect "no Bluetooth adapter" 2 "broken 3 bluetooth"
printf 'echo "Waiting to connect to bluetoothd..."; exec %s 60\n' "$REAL_SLEEP" | fake bluetoothctl
expect "a bluetoothctl that waits without end is stopped" 2 "broken 3 bluetooth"
reset; echo "file http" >"$S/protocols"; expect "a curl without HTTPS" 2 "broken 3 online-https"
ARGS="--url https://example.org/"; expect "and the address is not tried" 2 "broken 3 online-https" "missing 3 online-address"
that "nothing went to the address" [ "$(calls 'example.org')" = 0 ]
gone "$BIN/curl"; expect "no curl for the address" 2 "missing 3 online-https" "missing 3 online-address"
bundle=etc/ssl/certs/ca-certificates.crt
reset; true >"$ROOT/$bundle"; expect "an empty certificate list" 2 "broken 3 online-certificates: /$bundle"
gone "$ROOT/$bundle"; expect "no certificates" 2 "missing 3 online-certificates"
cert() { printf '%s\n' '-----BEGIN CERTIFICATE-----' 'MA==' '-----END CERTIFICATE-----' >"$1"; }
mkdir -p "$ROOT/etc/pki/tls/certs"; cert "$ROOT/etc/pki/tls/certs/ca-bundle.crt"
expect "certificates in another usual place" 3 "ok 3 online-certificates: /etc/pki/tls/certs/ca-bundle.crt"
for v in CURL_CA_BUNDLE SSL_CERT_FILE SSL_CERT_DIR; do
    reset; ENVS="$ENVS $v=$C/none"; expect "$v names nothing, although the system has a list" 2 "broken 3 online-certificates: $v"
    reset; gone "$ROOT/$bundle"; w=$C/own
    if [ $v = SSL_CERT_DIR ]; then mkdir "$w"; cert "$w/0a1b2c3d.0"; else cert "$w"; fi
    ENVS="$ENVS $v=$w"; expect "$v names certificates of its own" 3 "ok 3 online-certificates: $w ($v)"
done
reset; ENVS="$ENVS CURL_CA_BUNDLE=$C/none SSL_CERT_FILE=$ROOT/$bundle"
expect "CURL_CA_BUNDLE wins, as in curl" 2 "broken 3 online-certificates: CURL_CA_BUNDLE"
# The certificate is there each time, only not in the kind of place the variable stands for.
for v in CURL_CA_BUNDLE SSL_CERT_FILE; do
    reset; mkdir "$C/folder"; cert "$C/folder/0a1b2c3d.0"; ENVS="$ENVS $v=$C/folder"
    expect "$v names a folder, not a file" 2 "broken 3 online-certificates: $v names $C/folder, which is not a file"
done
reset; cert "$C/file"; ENVS="$ENVS SSL_CERT_DIR=$C/file"
expect "SSL_CERT_DIR names a file, not a folder" 2 "broken 3 online-certificates: SSL_CERT_DIR names $C/file, which is not a folder"
reset; mkdir "$C/folder"; ENVS="$ENVS SSL_CERT_DIR=$C/folder"
expect "SSL_CERT_DIR names an empty folder" 2 "broken 3 online-certificates: SSL_CERT_DIR names $C/folder, which holds no readable certificate"
routes() { sed "$1" "$ROOT/proc/net/route" >"$C/route"; cat "$C/route" >"$ROOT/proc/net/route"; }
reset; routes '2s/0003/0002/'; expect "a default route that is down" 2 "missing 3 online-route"
routes '2d'; expect "no default route" 2 "missing 3 online-route"
gone "$ROOT/proc/net/route"; expect "no routing table" 2 "missing 3 online-route"
reset; echo 'echo 1970' | fake date; expect "a clock that was never set" 2 "broken 3 online-clock: the year is 1970"
reset; ARGS="--url https://example.org/"; expect "the address answers" 3 "ok 3 online-address"
that "with HTTPS all the way and a time limit" grep -q '^curl -q -fsSL --proto =https --proto-redir =https --max-time 8 .*https://example.org/$' "$S/calls"
for c in "60 the certificate" "77 the certificate" "6 the name" "7 no connection" "22 the address answers with an error" "28 no answer" "56 the request failed"; do
    echo "${c%% *}" >"$S/curl-exit"; expect "the address fails with curl ${c%% *}" 2 "broken 3 online-address: ${c#* }"
done
}

parts="shells basics sound online"
for part in $parts; do
    (
        T=$T/$part
        mkdir "$T" "$T/gone"
        trap - EXIT
        "part_$part"
        [ $fails -eq 0 ]
    ) >"$T/$part.log" 2>&1 &
    eval "pid_$part=\$!"
done
failed=0
for part in $parts; do
    eval "wait \"\$pid_$part\"" || failed=1
    cat "$T/$part.log"
done
if [ $failed -eq 0 ]; then echo "test-host-check: ok"; else echo "test-host-check: FAILED"; exit 1; fi
