#!/bin/sh
# The system supervises the whole foreground session and owns shutdown.
fatal() {
    echo "$*" >&2
    printf '%s\n' "$*" >"$PAPERPLANE_RUN/frontend_reason"
    exit 78
}

. "$PAPERPLANE_LIB/common.sh"
device_facts || fatal "Cannot read device information"
mark start_enter
# What the card had read by a mark, from the kernel's counters: reads, sectors, milliseconds. They run from
# power-on, so the difference of any two lines is what the time between them read, in other programs' lines too.
card=/sys/block/mmcblk0/stat
card_stamp() {
    up= reads= merged= sectors= ms= rest=
    { read -r up rest </proc/uptime; read -r reads merged sectors ms rest <"$card"; } 2>/dev/null
    stamp="$1 at uptime $up s, pid $$"
    [ -z "$ms" ] || stamp="$stamp, card $reads reads $sectors sectors $ms ms"
}
card_stamp start_enter
/bin/busybox modprobe panfrost &
gpu=$!
mount_games || fatal "Cannot mount GAMES"
games=$PAPERPLANE_GAMES
data=$games/pocket-ui
app=$PAPERPLANE_FRONTEND_FOLDER/app
[ ! -f "$data/dev/enable" ] || app=$data/dev/app
for program in brick-hw pocket-ui pocket-fb; do
    [ -x "$app/bin/$program" ] || fatal "Missing $program"
done
mkdir -p "$data/logs" || fatal "Cannot create log folder"
exec >>"$data/logs/boot.log" 2>&1
echo "$stamp"
"$app/bin/brick-hw" seed-rng "$data/random-seed" || echo "No random seed"
run=/run/pocket-ui
hw=$run/hwroot
storage=/storage
proc=/proc
light=/sys/class/backlight/backlight
drm=${POCKETUI_DRM_ROOT:-/sys/class/drm}
HDMI_SWITCH=$run/hdmi-switch
HDMI_FAILED_PLUG=$run/hdmi-failed-plug
mkdir -p "$data/storage/roms" "$games/Roms/savestates" "$games/Saves/savestates" "$run" ||
    fatal "Cannot create storage folders"

# Once per boot: a new screen or a restart starts these programs again.
boot_mark() {
    [ ! -e "$run/$1" ] || return 0
    true >"$run/$1"
    mark "$1"
    card_stamp "$1"
    echo "$stamp"
}
mounted() { /bin/busybox awk -v path="$1" '$2 == path { seen=1 } END { exit !seen }' /proc/mounts; }
bind() {
    mounted "$2" || mount -o bind "$1" "$2" || fatal "Cannot mount $2"
    mounted "$2" || fatal "Missing mount at $2"
}
fb= jack= power= radio_watch= hdmi_watch= tv_light=
# stop <pid> [tries]: TERM, then KILL after that many times 0.02 s.
stop() {
    [ -n "$1" ] || return 0
    kill "$1" 2>/dev/null || return 0
    # A watcher blocked in a device read may ignore TERM during shutdown.
    tries=0
    while kill -0 "$1" 2>/dev/null; do
        if [ "$tries" -ge "${2:-10}" ]; then
            kill -KILL "$1" 2>/dev/null
            break
        fi
        sleep 0.02
        tries=$((tries+1))
    done
    wait "$1" 2>/dev/null
}
cleanup() {
    trap '' TERM
    stop "$hdmi_watch"
    # The game saves through these mounts and needs the display until it ends.
    "$app/hwroot/usr/bin/game-end"
    ended=$?
    stop "$jack"
    stop "$power"
    stop "$radio_watch"
    # Stop jack events before disabling the speaker. Leave the saved level alone.
    if [ -w "$light/brightness" ]; then echo 0 >"$light/brightness"; fi
    if [ -n "$BRICK_AMIXER" ]; then
        "$BRICK_AMIXER" -q -c Codec cset 'name=Speaker Switch' off || echo "Cannot silence speaker"
    fi
    stop "$fb" 100
    rm -f "$run/pocket-ui.pid" "$run/audio-route" "$HDMI_SWITCH"
    # Without the mounts a late save would land in the folders below them.
    if [ "$ended" != 0 ]; then
        echo "Game did not end cleanly (exit $ended), keeping its folders mounted"
        return
    fi
    for path in "$storage/cores" "$storage/roms/savestates" "$storage/roms" "$storage"; do
        if mounted "$path"; then umount "$path" || echo "Still mounted: $path"; fi
    done
}
trap cleanup 0
trap 'exit 143' TERM
bind "$data/storage" "$storage"
bind "$games/Roms" "$storage/roms"
bind "$games/Saves/savestates" "$storage/roms/savestates"

# Keep large core bundles on GAMES. An enabled development build can
# supply its own cores directory, or reuse the same card bundle.
unset POCKETUI_HOST_BIN POCKETUI_CORES
if [ -x "$app/bin/pocket-core" ]; then
    cores_src=$data/app/cores
    if [ "$app" = "$data/dev/app" ] && [ -d "$app/cores" ]; then cores_src=$app/cores; fi
    mkdir -p "$games/Roms/bios" "$cores_src" "$storage/cores" || fatal "Cannot prepare game folders"
    bind "$cores_src" "$storage/cores"
    # Only the player keeps compiled shaders: 3D games start faster, and the
    # cold start of the display and the menu stays as it is. The name matters,
    # game-end looks for it.
    export PAPERPLANE_PLAYER=$app/bin/pocket-core PAPERPLANE_SHADERS=$data/cache/mesa
    mkdir -p "$PAPERPLANE_SHADERS" || echo "No shader cache"
    player=$run/player/pocket-core
    mkdir -p "$run/player" && cat >"$player" <<'EOF'
#!/bin/sh
unset MESA_SHADER_CACHE_DISABLE
export MESA_SHADER_CACHE_DIR="$PAPERPLANE_SHADERS" MESA_SHADER_CACHE_MAX_SIZE=64M
exec "$PAPERPLANE_PLAYER" "$@"
EOF
    chmod 755 "$player" || fatal "Cannot prepare the player"
    export POCKETUI_HOST_BIN=$player POCKETUI_CORES=$storage/cores
fi

export HOME=$storage/home BRICK_STATE=$storage/.config/pocket-ui BRICK_RUN=$run
# Where Runs on keeps its choices.
export POCKETUI_SYSTEM_CFG=$storage/.config/system/configs/system.cfg
mkdir -p "$HOME" "$BRICK_STATE" "$storage/.config/emulationstation" "$storage/pocket-ui" ||
    fatal "Cannot prepare settings"
install_config() {
    /bin/busybox cmp -s "$1" "$2" || { cp "$1" "$2.new" && mv -f "$2.new" "$2"; } || fatal "Cannot install $1"
}
install_config "$app/asoundrc" "$HOME/.asoundrc"
install_config "$app/es_systems.cfg" "$storage/.config/emulationstation/es_systems.cfg"

mkdir -p "$hw/run/systemd/system" "$hw/usr" "$hw/sys/class" "$hw/storage" || fatal "Cannot prepare hardware"
/bin/busybox ln -sfn "$app/hwroot/usr/bin" "$hw/usr/bin" || fatal "Missing adapters"
/bin/busybox ln -sfn "$storage/.config" "$hw/storage/.config"
for class in backlight power_supply; do
    /bin/busybox ln -sfn "/sys/class/$class" "$hw/sys/class/$class" || fatal "Missing $class"
done
# devtmpfs has no stable event numbers.
input_path() {
    /bin/busybox awk -v pattern="$1" '/^N: Name=/ { found=($0 ~ pattern) }
      found && /^H: Handlers=/ { sub(/^H: Handlers=/,"")
        for(i=1;i<=NF;i++) if($i ~ /^event[0-9]+$/) { print "/dev/input/" $i; exit }
      }' /proc/bus/input/devices
}
BRICK_POWER_DEV=$(input_path 'axp20x-pek')
BRICK_JACK_DEV=$(input_path 'Headphone|Headset')
export BRICK_POWER_DEV BRICK_JACK_DEV BRICK_HEADPHONES=$run/headphones
# brick-hw hands this to sh. Power off follows even when the game had to be killed.
export BRICK_POWER_CMD="game-end; systemctl poweroff" BRICK_JACK_CMD=$hw/usr/bin/volume
export BRICK_HW=$app/bin/brick-hw BRICK_FB=$app/bin/pocket-fb
export BRICK_AMIXER=$app/bin/amixer
[ -x "$BRICK_AMIXER" ] || BRICK_AMIXER=amixer
export POCKETUI_HOST=paperplane POCKETUI_DEVICE=$PP_DEVICE POCKETUI_HW_ROOT=$hw
export POCKETUI_FRAME_FILE=$PAPERPLANE_RUN/menu_first_draw
export POCKETUI_BACKLIGHT=$light POCKETUI_BATTERY=/sys/class/power_supply/battery
export POCKETUI_POWER_KEY=1 POCKETUI_H700_SUSPEND_MODE=inherit
export POCKETUI_BRICK_BLUETOOTHCTL=$hw/usr/bin/brick-bluetoothctl
export XDG_RUNTIME_DIR=$run WAYLAND_DISPLAY=$run/wayland-0 SWAYSOCK=$run/sway.sock
export LD_LIBRARY_PATH=$app/lib:/usr/lib/aarch64-linux-gnu
# The system has curl only when it was built with "ports". The package's own
# comes last, so it steps in only where the system has none.
export PATH=$hw/usr/bin:$app/tools:/usr/sbin:/usr/bin:/sbin:/bin:$app/bin
system_certs=/etc/ssl/certs/ca-certificates.crt
own_certs=$app/etc/ssl/certs/ca-certificates.crt
has_certs() { [ -f "$1" ] && [ -r "$1" ] && [ -s "$1" ]; }
# Any of the three is a choice made before, and curl would prefer
# CURL_CA_BUNDLE to the other two: then nothing is added.
if [ -z "$CURL_CA_BUNDLE$SSL_CERT_FILE$SSL_CERT_DIR" ]; then
    certs=
    if has_certs "$system_certs"; then
        # The system's curl finds them by itself. The package's would use the
        # ones built into it, which know nothing of a CA added to the system.
        [ "$(command -v curl)" != "$app/bin/curl" ] || certs=$system_certs
    elif has_certs "$own_certs"; then
        certs=$own_certs
    fi
    [ -z "$certs" ] || export CURL_CA_BUNDLE="$certs" SSL_CERT_FILE="$certs"
fi
export MESA_SHADER_CACHE_DISABLE=true MALLOC_ARENA_MAX=1
export POCKET_CORE_SOFTWARE=1 POCKET_CORE_BRICK_DIRECT=0 POCKET_CORE_BRICK_WINDOW=gbm-pbuffer
unset POCKETUI_BRICK_CARD
# An image without Wi-Fi has no such file. Without the rfkill switch pocket-ui says there is no radio.
if [ -r "${PPWIFI_DEVICE_CONF:-/etc/ppwifi/device.conf}" ]; then
    mkdir -p "$hw/sys/class/rfkill/rfkill0" && wifictl status || fatal "Cannot prepare Wi-Fi"
    wifictl watch &
    radio_watch=$!
fi
# The system leaves the panel at half its light. A first start gets more.
brightness restore 75
"$BRICK_HW" jack-get >"$BRICK_HEADPHONES" || echo 0 >"$BRICK_HEADPHONES"
# Without sound the menu and the games still work. Muted, because nobody knows
# how loud the chip is now. The volume keys try it again.
volume restore || { echo "Cannot configure Codec, starting muted"; volume mute; }
"$BRICK_HW" jack-watch &
jack=$!
"$BRICK_HW" power-watch 6 &
power=$!

start_display() {
    rm -f "$WAYLAND_DISPLAY" "$SWAYSOCK"
    boot_mark pu_fb_launch
    "$BRICK_FB" --wayland "$WAYLAND_DISPLAY" --ipc "$SWAYSOCK" --fb /dev/fb0 --no-save-fb --sockets-first "$@" &
    fb=$!
    n=0
    while kill -0 "$fb" 2>/dev/null; do
        if [ -S "$WAYLAND_DISPLAY" ] && [ -S "$SWAYSOCK" ]; then return 0; fi
        n=$((n+1))
        [ "$n" -lt 600 ] || { stop "$fb"; fb=; return 1; }
        sleep 0.02
    done
    wait "$fb"
    fb=
    return 1
}
stop_display() {
    # Putting the displays back takes a few frames.
    stop "$fb" 100
    fb=
}
start_ui() {
    boot_mark pu_ui_launch
    sh -c 'echo $$ >"$1" || exit 78; exec "$2"' ui "$run/pocket-ui.pid" "$app/bin/pocket-ui"
    ui_status=$?
    rm -f "$run/pocket-ui.pid"
    case $ui_status in 78|126|127) fatal "Cannot run pocket-ui (exit $ui_status)" ;; esac
    return "$ui_status"
}

# HDMI. The clients learn the size of the screen when they connect, so another
# screen means a new pocket-fb and a new pocket-ui.
hdmi_connected() {
    for port in "$drm"/card*-HDMI-A-1/status; do
        state=
        { read -r state <"$port"; } 2>/dev/null
        [ "$state" != connected ] || return 0
    done
    return 1
}
plugged_screen() { if hdmi_connected; then echo tv; else echo panel; fi; }
# The kernel starts with the port forced off. "detect" ends that, and "on"
# before it makes the driver read the TV anew.
wake_hdmi() {
    for port in "$drm"/card*-HDMI-A-1/status; do
        [ -w "$port" ] || continue
        echo on >"$port" && echo detect >"$port" || echo "HDMI: cannot wake $port"
    done
}
# The system is going to sleep or waking up. A process name has 15 characters.
suspending() {
    for dir in "$proc"/[0-9]*; do
        name=
        { read -r name <"$dir/comm"; } 2>/dev/null
        [ "$name" != paperplane-susp ] || return 0
    done
    return 1
}
start_hdmi_watch() {
    hdmi_watch=
    # A TV needs the GPU.
    [ -n "$gl" ] || return 0
    ls "$drm"/card*-HDMI-A-1/status >/dev/null 2>&1 || return 0
    (
        trap - 0 TERM
        if [ ! -e "$run/hdmi-awake" ]; then
            # Reading a TV blocks the display driver, so the first picture comes first.
            n=0
            until [ -e "$POCKETUI_FRAME_FILE" ] || [ "$n" -ge 20 ]; do sleep 1; n=$((n+1)); done
            hdmi_connected || wake_hdmi
            : >"$run/hdmi-awake"
        fi
        while sleep 1; do
            want=$(plugged_screen)
            # A plug that brought no picture is left alone until it is pulled.
            if [ -e "$HDMI_FAILED_PLUG" ]; then
                [ "$want" = panel ] || continue
            else
                [ "$want" != "$screen" ] || continue
            fi
            sleep 0.4
            if suspending || [ "$(plugged_screen)" != "$want" ]; then continue; fi
            rm -f "$HDMI_FAILED_PLUG"
            [ "$want" != "$screen" ] || continue
            pid=
            { read -r pid <"$run/pocket-ui.pid"; } 2>/dev/null
            case $pid in ''|*[!0-9]*) continue ;; esac
            # Without the request the end of pocket-ui would end the session.
            echo "$want" >"$HDMI_SWITCH.new" && mv -f "$HDMI_SWITCH.new" "$HDMI_SWITCH" || continue
            echo "HDMI: switching to the $want"
            stop "$pid" 250
            exit 0
        done
    ) &
    hdmi_watch=$!
}
# Without the TV pocket-fb goes on with the framebuffer and calls its screen
# FB-0. Asked for the TV, it has the GPU only while HDMI-A-1 shows the picture.
# It answers once that is decided.
tv_confirmed() {
    n=0
    while kill -0 "$fb" 2>/dev/null && [ "$n" -lt 20 ]; do
        case $("$BRICK_FB" --ipc-send "$SWAYSOCK" pocket_gpu 2>/dev/null) in
            *'"success":true'*) return 0 ;;
            *'"success":false'*) return 1 ;;
        esac
        n=$((n+1))
        sleep 0.1
    done
    return 1
}
start_tv_sound() {
    for module in snd_soc_sunxi_ahub_dam snd_soc_sunxi_ahub snd_soc_sunxi_machine; do
        /bin/busybox modprobe "$module" || return 1
    done
    n=0
    until [ -d /proc/asound/HDMI/pcm0p ]; do
        [ "$n" -lt 100 ] || return 1
        n=$((n+1))
        sleep 0.02
    done
    echo HDMI >"$run/audio-route.new" && mv -f "$run/audio-route.new" "$run/audio-route"
}
# pocket-ui lights a dark panel when it starts or wakes. On the TV it gets a
# stand-in for the backlight, so the panel stays dark.
enter_tv() {
    tv_light=0
    { read -r tv_light <"$light/brightness"; } 2>/dev/null
    stand_in=$run/tv-light/backlight
    if mkdir -p "$stand_in" && cat "$light/max_brightness" >"$stand_in/max_brightness" &&
        echo "$tv_light" >"$stand_in/brightness"; then
        /bin/busybox ln -sfn "$run/tv-light" "$hw/sys/class/backlight"
        POCKETUI_BACKLIGHT=$stand_in
    fi
    echo 0 >"$light/brightness" || echo "HDMI: the panel stays lit"
    start_tv_sound || echo "HDMI: no sound device, the sound stays on the handheld"
}
leave_tv() {
    [ -n "$tv_light" ] || return 0
    /bin/busybox ln -sfn /sys/class/backlight "$hw/sys/class/backlight"
    POCKETUI_BACKLIGHT=$light
    # The saved setting may not exist yet: then the panel keeps the light it had.
    [ "$tv_light" = 0 ] || echo "$tv_light" >"$light/brightness"
    brightness restore || echo "Cannot restore the brightness"
    tv_light=
}

start_screen() {
    rm -f "$run/audio-route"
    if [ "$screen" = tv ]; then
        if [ -n "$gl" ] && start_display --output tv $gl && tv_confirmed; then
            [ -n "$tv_light" ] || enter_tv
            return 0
        fi
        echo "HDMI: no picture on the TV, staying on the panel until the cable is pulled"
        : >"$HDMI_FAILED_PLUG"
        stop_display
        screen=panel
    fi
    if [ -n "$gl" ] && ! start_display --output panel $gl; then gl=; fi
    if [ -z "$gl" ]; then
        echo "GPU unavailable, using framebuffer"
        start_display || fatal "Cannot start display"
    fi
    leave_tv
}
gl="--gl --gl-window gbm --gl-trust"
wait "$gpu" || gl=
rm -f "$HDMI_SWITCH"
screen=$(plugged_screen)
if [ "$screen" = panel ]; then rm -f "$HDMI_FAILED_PLUG"; fi
if [ -e "$HDMI_FAILED_PLUG" ]; then screen=panel; fi
while :; do
    # The seats of the last session must not reach a game that starts now.
    rm -f /tmp/pocket-core.effective-players.json
    start_screen
    start_hdmi_watch
    start_ui
    result=$?
    stop "$hdmi_watch"
    hdmi_watch=
    if [ -s "$PAPERPLANE_REQUEST" ]; then exit "$result"; fi
    if [ -f "$HDMI_SWITCH" ]; then
        read -r screen <"$HDMI_SWITCH"
        rm -f "$HDMI_SWITCH"
        # The game saves before it loses its display.
        "$hw/usr/bin/game-end" || echo "Game did not end cleanly before the switch"
        stop_display
        continue
    fi
    # Sockets can precede EGL. SIGALRM also disconnects an already waiting client.
    if [ -z "$gl" ] || kill -0 "$fb" 2>/dev/null; then exit "$result"; fi
    wait "$fb"
    status=$?
    fb=
    [ "$status" = 142 ] || exit "$result"
    gl=
done
