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
# The first picture needs hundreds of small, scattered pieces of the programs, and waits for the card at each. The
# kernel reads up to 128 KB around a piece, most of it for nothing here: with 32 KB the card reads a sixth less and the
# picture comes 0.25 s sooner (RG35XX Plus). Only the first start after power-on, and only until that picture.
read_ahead=/sys/block/mmcblk0/queue/read_ahead_kb
usual_reads=
if [ ! -e /run/pocket-ui/pu_fb_launch ]; then
    { read -r usual_reads <"$read_ahead" && echo 32 >"$read_ahead"; } 2>/dev/null || usual_reads=
fi
restore_reads() { [ -z "$usual_reads" ] || { echo "$usual_reads" >"$read_ahead"; } 2>/dev/null; }
# A start that ends before the session stands (no GAMES, a missing program) gives the size back too; cleanup takes over.
trap restore_reads 0
trap 'exit 143' TERM
/bin/busybox modprobe panfrost &
gpu=$!
mount_games || fatal "Cannot mount GAMES"
games=$PAPERPLANE_GAMES
data=$games/pocket-ui
app=$PAPERPLANE_FRONTEND_FOLDER/app
[ ! -f "$data/dev/enable" ] || app=$data/dev/app
# The system's SSH server would take the system's own password, which everybody knows. Remote access is brick-ssh here, and
# off after every start.
system_ssh=$games/PaperPlane/ssh/enabled saved=
{ read -r saved <"$system_ssh"; } 2>/dev/null
case $saved in ''|0) ;; *) echo 0 >"$system_ssh" ;; esac
for program in brick-hw pocket-ui pocket-fb; do
    [ -x "$app/bin/$program" ] || fatal "Missing $program"
done
mkdir -p "$data/logs" || fatal "Cannot create log folder"
exec >>"$data/logs/boot.log" 2>&1
echo "$stamp"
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
fb= jack= power= radio_watch= hdmi_watch= reads_watch= tv_light=
# The system gives the number of a process that has ended to another one, so a helper is known by its start time too.
# Sets helper to "PID START", empty when there is no such process. No program is started for it: until the shell runs
# one or waits, a child of its own that has ended keeps its number.
identify() {
    helper=$1 line=
    { read -r line <"/proc/$1/stat"; } 2>/dev/null
    # The name before the last bracket can hold anything. The start time is the 20th word after it.
    set -- ${line##*) }
    helper=${20:+$helper ${20}}
}
running() { [ -n "$1" ] && identify "${1% *}" && [ "$helper" = "$1" ]; }
# stop <helper> [tries]: TERM, then KILL after that many times 0.02 s.
stop() {
    running "$1" || return 0
    set -- "$1" "${2:-10}" "${1% *}"
    kill "$3" 2>/dev/null || return 0
    # A watcher blocked in a device read may ignore TERM during shutdown.
    tries=0
    while running "$1"; do
        if [ "$tries" -ge "$2" ]; then
            kill -KILL "$3" 2>/dev/null
            break
        fi
        sleep 0.02
        tries=$((tries+1))
    done
    wait "$3" 2>/dev/null
}
# The card in the second slot. Its games join the shelf where they lie and their saves land beside them on that card.
# Nothing on it is moved or renamed, and a card that isn't one of games is only ever mounted read-only. pocket-ui reads
# the games' folder from $run/games-card-root, and once the word in $run/games-card-note for a card it hasn't got.
card2=/run/paperplane-gamescard
card2_dev=/dev/mmcblk1
card2_sys=/sys/class/block

card2_job=

# card2_mount DEVICE ro|rw: as FAT, exFAT or ext4, whichever it is.
card2_mount() {
    for fs in vfat exfat ext4; do
        case $fs in
            vfat) opts=,utf8,iocharset=ascii ;;
            exfat) opts= ;;
            # A look must not replay the journal, and no link on the card leads a save elsewhere.
            ext4) opts=,nosymfollow; [ "$2" = rw ] || opts=$opts,noload ;;
        esac
        mount -t "$fs" -o "$2,noatime,nosuid,nodev,noexec$opts" "$1" "$card2" 2>/dev/null && return 0
    done
    return 1
}
card2_read_only() {
    /bin/busybox awk -v path="$card2" '$2 == path { options=$4 } END { exit options !~ /(^|,)ro(,|$)/ }' /proc/mounts
}
# The card's partitions, the largest first; a card without a table is one volume itself.
card2_volumes() {
    list=
    for part in "$card2_dev"p[0-9]*; do
        [ -e "$part" ] || continue
        size=0
        { read -r size <"$card2_sys/${part##*/}/size"; } 2>/dev/null
        list="$list$size $part
"
    done
    if [ -z "$list" ]; then echo "$card2_dev"; return; fi
    printf %s "$list" | sort -rn | while read -r size part; do echo "$part"; done
}
card2_has_files() {
    for file in "$1"/*/*; do [ ! -f "$file" ] || return 0; done
    return 1
}
# What the mounted volume holds. kind: games (root: the folder with the systems' folders), boot (a system starts from
# it), empty or other.
card2_kind() {
    kind=other root= systems=0 boot= content= roms=
    names=$(ls -1A "$card2" 2>/dev/null | tr 'A-Z ' 'a-z_')
    while IFS= read -r name; do
        case $name in
            ''|.*|system_volume_information|'$recycle.bin'|lost+found) continue ;;
            extlinux|efi|boot.ini|boot.scr|uenv.txt|image|uimage|zimage|kernel|uinitrd|*.dtb) boot=1 ;;
            gb|gbc|gba|nes|snes|sfc|famicom|n64|nds|psx|psp|megadrive|genesis|mastersystem|gamegear|segacd|sega32x|\
            dreamcast|pcengine|arcade|mame|fbneo|neogeo|atari2600|atarilynx|ngp|ngpc|wonderswan|wonderswancolor)
                systems=$((systems+1)) ;;
        esac
        content=1
    done <<EOF
$names
EOF
    if [ -n "$boot" ]; then kind=boot; return; fi
    for dir in "$card2"/[Rr][Oo][Mm][Ss]; do
        [ ! -L "$dir" ] || continue
        for sub in "$dir"/*/; do
            [ ! -d "$sub" ] || roms=$dir
        done
    done
    # ArkOS keeps the systems at the top; a roms folder of empty folders beside them is another system's leftover.
    if [ "$systems" -ge 2 ] && { [ -z "$roms" ] || ! card2_has_files "$roms"; }; then
        kind=games root=$card2
    elif [ -n "$roms" ]; then
        kind=games root=$roms
    elif [ -z "$content" ]; then
        kind=empty
    fi
}
# A volume of games, mounted for the saves. Never checked or repaired here: a repair can cut a save file short, and the
# systems the card comes from mount it as it is. Sets note when it can't be used.
card2_use() {
    card2_mount "$1" rw || { note=readonly; return 1; }
    if card2_read_only; then
        note=readonly
        umount "$card2"
        return 1
    fi
    card2_kind
    [ "$kind" != games ] || echo "$root" >"$run/games-card-root"
}
card2_join() {
    # A session before this one left it mounted.
    if mounted "$card2"; then
        card2_kind
        [ "$kind" != games ] || echo "$root" >"$run/games-card-root"
        return
    fi
    /bin/busybox modprobe exfat
    mkdir -p "$card2" || return
    seen= booting= note=
    for dev in $(card2_volumes); do
        card2_mount "$dev" ro || continue
        seen=1
        card2_kind
        umount "$card2" || { echo "Games card: $card2 stays mounted"; return; }
        echo "Games card: $dev holds $kind"
        case $kind in
            boot) booting=1 ;;
            games) card2_use "$dev" && return ;;
        esac
    done
    # A card another system starts from is left alone without a word.
    if [ -z "$note" ] && [ -z "$booting" ]; then
        note=nogames
        [ -n "$seen" ] || note=unreadable
    fi
    [ -z "$note" ] || echo "$note" >"$run/games-card-note"
}
# Beside the display's start. The kernel may find the card after this script has begun, so the slot is looked at for a
# few seconds. games-card-done appears when the job has ended.
card2_start() {
    card2_job=
    for file in games-card-root games-card-note games-card-done; do
        [ ! -e "$run/$file" ] || rm -f "$run/$file"
    done
    (
        trap - TERM
        trap ': >"$run/games-card-done"' 0
        n=0
        while [ ! -e "$card2_dev" ]; do
            [ "$n" -lt 25 ] || exit 0
            sleep 0.2
            n=$((n+1))
        done
        # Its partitions follow it at once; a card without a table has none.
        set -- "$card2_dev"p[0-9]*
        [ -e "$1" ] || sleep 0.3
        card2_join
    ) &
    card2_job=$!
}
# pocket-ui never waits for the card. While the job still runs it is told which file to wait for.
card2_wait() {
    unset POCKETUI_GAMES_CARD_PENDING
    [ -n "$card2_job" ] || return 0
    if [ -e "$run/games-card-done" ]; then
        wait "$card2_job"
        card2_job=
    else
        export POCKETUI_GAMES_CARD_PENDING="$run/games-card-done"
    fi
}
# A card job still under way ends with the session: the system's shutdown, or the next one, must find the card free.
card2_stop() {
    [ -n "$card2_job" ] && [ ! -e "$run/games-card-done" ] || return 0
    kill "$card2_job" 2>/dev/null
}
cleanup() {
    trap '' TERM
    stop "$hdmi_watch"
    stop "$reads_watch"
    restore_reads
    card2_stop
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
bind "$data/storage" "$storage"
bind "$games/Roms" "$storage/roms"
bind "$games/Saves/savestates" "$storage/roms/savestates"

export HOME=$storage/home BRICK_STATE=$storage/.config/pocket-ui BRICK_RUN=$run
# Where Runs on keeps its choices.
export POCKETUI_SYSTEM_CFG=$storage/.config/system/configs/system.cfg
export BRICK_HEADPHONES=$run/headphones
# brick-hw hands this to sh. Power off follows even when the game had to be killed.
export BRICK_POWER_CMD="game-end; systemctl poweroff" BRICK_JACK_CMD=$hw/usr/bin/volume
export BRICK_HW=$app/bin/brick-hw BRICK_FB=$app/bin/pocket-fb
export BRICK_AMIXER=$app/bin/amixer
[ -x "$BRICK_AMIXER" ] || BRICK_AMIXER=amixer
# The system writes these two models without the hyphen that pocket-ui's table has.
case $PP_DEVICE in
    [rR][gG]40[xX][xX][hH]|[rR][gG]40[xX][xX]-[hH]) pocket_device=rg40xx-h ;;
    [rR][gG]40[xX][xX][vV]|[rR][gG]40[xX][xX]-[vV]) pocket_device=rg40xx-v ;;
    *) pocket_device=$PP_DEVICE ;;
esac
export POCKETUI_HOST=paperplane POCKETUI_DEVICE=$pocket_device POCKETUI_HW_ROOT=$hw
export POCKETUI_FRAME_FILE=$PAPERPLANE_RUN/menu_first_draw
export POCKETUI_BACKLIGHT=$light POCKETUI_BATTERY=/sys/class/power_supply/battery
export POCKETUI_POWER_KEY=1 POCKETUI_H700_SUSPEND_MODE=inherit
export POCKETUI_BRICK_BLUETOOTHCTL=$hw/usr/bin/brick-bluetoothctl
export XDG_RUNTIME_DIR=$run WAYLAND_DISPLAY=$run/wayland-0 SWAYSOCK=$run/sway.sock
export LD_LIBRARY_PATH=$app/lib:/usr/lib/aarch64-linux-gnu
# The system has curl only when it was built with "ports". The package's own
# comes last, so it steps in only where the system has none.
export PATH=$hw/usr/bin:$app/tools:/usr/sbin:/usr/bin:/sbin:/bin:$app/bin
export MESA_SHADER_CACHE_DISABLE=true MALLOC_ARENA_MAX=1
export POCKET_CORE_SOFTWARE=1 POCKET_CORE_BRICK_DIRECT=0 POCKET_CORE_BRICK_WINDOW=gbm-pbuffer
# A 3D game's picture stays in the GPU's memory and pocket-fb draws from there (--dmabuf below). Reading each one back
# costs this GPU some 70 ms. Without the GPU in pocket-fb the player reads back as before.
export POCKET_CORE_BRICK_DMABUF=1
unset POCKETUI_BRICK_CARD
install_config() {
    /bin/busybox cmp -s "$1" "$2" || { cp "$1" "$2.new" && mv -f "$2.new" "$2"; } || fatal "Cannot install $1"
}
# Nothing is written when the program is there as it should be.
install_script() {
    if [ -x "$1" ] && [ "$(cat "$1")" = "$2" ]; then return 0; fi
    mkdir -p "${1%/*}" && printf '%s\n' "$2" >"$1.new" && chmod 755 "$1.new" && mv -f "$1.new" "$1"
}
# The power button's device, then the headphone jack's, a line each (empty
# without one). devtmpfs has no stable event numbers.
input_devices() {
    /bin/busybox awk '/^N: Name=/ { is_power=/axp20x-pek/; is_jack=/Headphone|Headset/ }
      (is_power || is_jack) && /^H: Handlers=/ { sub(/^H: Handlers=/,"")
        for(i=1;i<=NF;i++) if($i ~ /^event[0-9]+$/) {
          if(is_power && !power) power="/dev/input/" $i
          if(is_jack && !jack) jack="/dev/input/" $i
          break
        }
        if(power && jack) exit
      }
      END { print power; print jack }' /proc/bus/input/devices
}
# The folders, links and settings that need neither the sound nor the games. The panel's first start does this while
# pocket-fb loads the GPU driver (start_display), any other start in prepare. Once per session: later the TV has its
# own link here (enter_tv). In this shell, for the exports and for fatal.
paths_ready=
prepare_paths() {
    [ -z "$paths_ready" ] || return 0
    mkdir -p "$HOME" "$BRICK_STATE" "$storage/.config/emulationstation" "$storage/pocket-ui" ||
        fatal "Cannot prepare settings"
    install_config "$app/asoundrc" "$HOME/.asoundrc"
    install_config "$app/es_systems.cfg" "$storage/.config/emulationstation/es_systems.cfg"

    mkdir -p "$hw/run/systemd/system" "$hw/usr" "$hw/sys/class" "$hw/storage" || fatal "Cannot prepare hardware"
    /bin/busybox ln -sfn "$app/hwroot/usr/bin" "$hw/usr/bin" || fatal "Missing adapters"
    /bin/busybox ln -sfn "$storage/.config" "$hw/storage/.config"
    for class in backlight power_supply; do
        /bin/busybox ln -sfn "/sys/class/$class" "$hw/sys/class/$class" || fatal "Missing $class"
    done
    # The system is read-only and has no zone data: the package brings it, and pocket-ui keeps the chosen zone's name
    # on GAMES. The links it reads are made anew here. A development app without the data uses the image's. TZ is
    # exported even for UTC, so pocket-ui only ever replaces it.
    zones=$app/zoneinfo
    [ -d "$zones" ] || zones=$PAPERPLANE_FRONTEND_FOLDER/app/zoneinfo
    if [ -d "$zones" ]; then
        # A short plain file or nothing: a pipe would hold the start, and an endless line would fill the memory.
        zone=
        [ ! -f "$BRICK_STATE/timezone" ] || zone=$(/bin/busybox head -c 64 "$BRICK_STATE/timezone" 2>/dev/null)
        case $zone in ''|/*|*..*|*[!A-Za-z0-9/_+-]*) zone=UTC ;; esac
        [ -f "$zones/$zone" ] || zone=UTC
        mkdir -p "$hw/etc" "$hw/usr/share" &&
            /bin/busybox ln -sfn "$zones" "$hw/usr/share/zoneinfo" &&
            /bin/busybox ln -sfn "../usr/share/zoneinfo/$zone" "$hw/etc/localtime" || echo "Cannot prepare the time zone"
        export TZ="$zones/$zone"
    fi
    { read -r BRICK_POWER_DEV; read -r BRICK_JACK_DEV; } <<EOF
$(input_devices)
EOF
    export BRICK_POWER_DEV BRICK_JACK_DEV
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
    paths_ready=1
}
# Everything pocket-ui and the games need besides the display. The first screen
# takes over a second to come up, most of it in the GPU driver, and this runs
# meanwhile: after pocket-fb is started, and always whole before pocket-ui is,
# so nothing can be heard before the saved volume is set. Once per session.
prepared=
prepare() {
    [ -z "$prepared" ] || return 0
    prepared=1
    "$app/bin/brick-hw" seed-rng "$data/random-seed" || echo "No random seed"

    # The player's own cores are on GAMES and come first, then the ones built
    # into the image. An enabled development build can supply its own cores
    # directory in place of the card's.
    unset POCKETUI_HOST_BIN POCKETUI_CORES POCKETUI_PPSSPP_ASSETS
    if [ -x "$app/bin/pocket-core" ]; then
        cores_src=$data/app/cores
        if [ "$app" = "$data/dev/app" ] && [ -d "$app/cores" ]; then cores_src=$app/cores; fi
        mkdir -p "$games/Roms/bios" "$cores_src" "$storage/cores" || fatal "Cannot prepare game folders"
        bind "$cores_src" "$storage/cores"
        cores=$storage/cores
        if [ -d "$app/cores" ] && [ "$cores_src" != "$app/cores" ]; then cores=$cores:$app/cores; fi
        if [ "$cores_src" = "$app/cores" ] && [ -d "$app/bios-data" ] && [ ! -L "$app/bios-data" ] && [ -d "$app/bios-data/PPSSPP" ] && [ ! -L "$app/bios-data/PPSSPP" ]; then
            export POCKETUI_PPSSPP_ASSETS="$app/bios-data/PPSSPP"
        elif [ -d "$data/app" ] && [ ! -L "$data/app" ] && [ -d "$data/app/bios-data" ] && [ ! -L "$data/app/bios-data" ] && [ -d "$data/app/bios-data/PPSSPP" ] && [ ! -L "$data/app/bios-data/PPSSPP" ]; then
            export POCKETUI_PPSSPP_ASSETS="$data/app/bios-data/PPSSPP"
        fi
        # Only the player keeps compiled shaders: 3D games start faster, and the
        # cold start of the display and the menu stays as it is. The name matters,
        # game-end looks for it.
        export PAPERPLANE_PLAYER=$app/bin/pocket-core PAPERPLANE_SHADERS=$data/cache/mesa
        mkdir -p "$PAPERPLANE_SHADERS" || echo "No shader cache"
        # A game keeps one arena: only pocket-ui paints on several threads (start_ui).
        player=$run/player/pocket-core
        install_script "$player" '#!/bin/sh
unset MESA_SHADER_CACHE_DISABLE
export MESA_SHADER_CACHE_DIR="$PAPERPLANE_SHADERS" MESA_SHADER_CACHE_MAX_SIZE=64M MALLOC_ARENA_MAX=1
exec "$PAPERPLANE_PLAYER" "$@"' || fatal "Cannot prepare the player"
        export POCKETUI_HOST_BIN=$player POCKETUI_CORES="$cores"
    fi

    prepare_paths
    # An image without Wi-Fi has no such file. Without the rfkill switch pocket-ui says there is no radio.
    if [ -r "${PPWIFI_DEVICE_CONF:-/etc/ppwifi/device.conf}" ]; then
        mkdir -p "$hw/sys/class/rfkill/rfkill0" && wifictl status || fatal "Cannot prepare Wi-Fi"
        wifictl watch &
        identify "$!"
        radio_watch=$helper
    fi
    # The system leaves the panel at half its light. A first start gets more.
    brightness restore 75
    "$BRICK_HW" jack-get >"$BRICK_HEADPHONES" || echo 0 >"$BRICK_HEADPHONES"
    # Without sound the menu and the games still work. Muted, because nobody knows
    # how loud the chip is now. The volume keys try it again.
    volume restore || { echo "Cannot configure Codec, starting muted"; volume mute; }
    "$BRICK_HW" jack-watch &
    identify "$!"
    jack=$helper
    "$BRICK_HW" power-watch 6 &
    identify "$!"
    power=$helper
    return 0
}

# Sets now to the hundredths of a second since power-on, 0 when unknown.
clock() {
    now=0 up=
    { read -r up rest </proc/uptime; } 2>/dev/null
    case $up in *[!0-9.]*|.*|*.*.*) ;; *.[0-9][0-9]) now=$((${up%.*}*100+1${up#*.}-100)) ;; esac
}
start_display() {
    rm -f "$WAYLAND_DISPLAY" "$SWAYSOCK"
    # The panel is on long before the shelf: a picture meanwhile, only the first time.
    first=
    [ "$screen" != panel ] || [ -e "$run/pu_fb_launch" ] || first=$app/boot-picture.png
    boot_mark pu_fb_launch
    "$BRICK_FB" --wayland "$WAYLAND_DISPLAY" --ipc "$SWAYSOCK" --fb /dev/fb0 --no-save-fb ${first:+--first-picture "$first"} \
        --sockets-first "$@" &
    identify "$!"
    fb=$helper
    n=0
    if [ "$screen" = panel ] && [ -z "$paths_ready" ]; then
        clock
        begun=$now
        prepare_paths
        clock
        # What that took counts towards the wait for the sockets.
        [ "$now" -le "$begun" ] || n=$(((now-begun)/2))
    fi
    while running "$fb"; do
        if [ -S "$WAYLAND_DISPLAY" ] && [ -S "$SWAYSOCK" ]; then return 0; fi
        n=$((n+1))
        [ "$n" -lt 600 ] || { stop "$fb"; fb=; return 1; }
        sleep 0.02
    done
    wait "${fb% *}"
    fb=
    return 1
}
stop_display() {
    # Putting the displays back takes a few frames.
    stop "$fb" 100
    fb=
}
# What is opened from then on, like a game, gets the usual size. A file keeps the size it was opened with: the menu's own
# program stays with small reads, so its work behind the picture (library, catalogue) ends about a second later, while the
# shelf answers sooner. A game that starts in place of the menu may never bring the picture: the wait ends after 20 s.
start_reads_watch() {
    [ -n "$usual_reads" ] && [ -z "$reads_watch" ] || return 0
    (
        trap - 0 TERM
        n=0
        until [ -e "$POCKETUI_FRAME_FILE" ] || [ "$n" -ge 400 ]; do sleep 0.05; n=$((n+1)); done
        restore_reads
    ) &
    identify "$!"
    reads_watch=$helper
}
start_ui() {
    boot_mark pu_ui_launch
    # Its helpers paint the first shelf beside it and must not wait for each
    # other's memory. The player goes back to one arena.
    MALLOC_ARENA_MAX=2 sh -c 'echo $$ >"$1" || exit 78; exec "$2"' ui "$run/pocket-ui.pid" "$app/bin/pocket-ui"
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
            identify "$pid"
            stop "$helper" 250
            exit 0
        done
    ) &
    identify "$!"
    hdmi_watch=$helper
}
# Without the TV pocket-fb goes on with the framebuffer and calls its screen
# FB-0. Asked for the TV, it has the GPU only while HDMI-A-1 shows the picture.
# It answers once that is decided.
tv_confirmed() {
    n=0
    while running "$fb" && [ "$n" -lt 20 ]; do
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

# A portrait panel used lying down (e.g. RG28XX, pp_rotate=270) is turned by
# pocket-fb in its framebuffer copy; the GPU path draws the panel unrotated.
panel_turn() {
    turn= line=
    { read -r line <"${POCKETUI_PROC_CMDLINE:-/proc/cmdline}"; } 2>/dev/null
    case $- in *f*) noglob=1 ;; *) noglob= ; set -f ;; esac
    for arg in $line; do
        case $arg in
            pp_rotate=270) turn="--turn ccw" ;;
            pp_rotate=90) turn="--turn cw" ;;
            pp_rotate=*) turn= ;;
        esac
    done
    [ -n "$noglob" ] || set +f
}
start_screen() {
    rm -f "$run/audio-route"
    if [ "$screen" = tv ]; then
        # The panel's light is restored before the TV darkens it.
        if [ -n "$gl" ] && start_display --output tv $gl && prepare && tv_confirmed; then
            [ -n "$tv_light" ] || enter_tv
            return 0
        fi
        echo "HDMI: no picture on the TV, staying on the panel until the cable is pulled"
        : >"$HDMI_FAILED_PLUG"
        stop_display
        screen=panel
    fi
    if [ -n "$turn" ]; then
        gl=
        start_display $turn || fatal "Cannot start display"
    else
        if [ -n "$gl" ] && ! start_display --output panel $gl; then gl=; fi
        if [ -z "$gl" ]; then
            echo "GPU unavailable, using framebuffer"
            start_display || fatal "Cannot start display"
        fi
    fi
    leave_tv
}
panel_turn
gl="--gl --gl-window gbm --gl-trust --dmabuf"
card2_start
wait "$gpu" || gl=
rm -f "$HDMI_SWITCH"
screen=$(plugged_screen)
if [ "$screen" = panel ]; then rm -f "$HDMI_FAILED_PLUG"; fi
if [ -e "$HDMI_FAILED_PLUG" ]; then screen=panel; fi
while :; do
    # The seats of the last session must not reach a game that starts now.
    rm -f /tmp/pocket-core.effective-players.json
    start_screen
    prepare
    card2_wait
    start_hdmi_watch
    start_reads_watch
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
    if [ -z "$gl" ] || running "$fb"; then exit "$result"; fi
    wait "${fb% *}"
    status=$?
    fb=
    [ "$status" = 142 ] || exit "$result"
    gl=
done
