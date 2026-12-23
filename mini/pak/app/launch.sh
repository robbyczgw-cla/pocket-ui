#!/bin/sh
# pocket-ui mini as a plain Allium app: Allium's launcher, its migrations and its boot stay as they are. Started from
# Allium's Apps; MENU on Home (or Settings > Allium's list) ends it and alliumd brings Allium's list back. A game
# started here runs as Allium starts games; after it, Allium's list comes back.
# On OnionOS its Apps start App/pocket-ui-mini/launch.sh, which hands over to this one (POCKET_MINI_FROM set): the same
# program and settings; nothing here is Allium's alone.
cd "$(dirname "$0")" || exit 1
PAK="$(pwd)"
SD="${ALLIUM_SD_ROOT:-/mnt/SDCARD}"
SD="${SD%/}"
# The player's device settings (config-example.sh copied to config.sh): never in the zip or an update, so they stay.
[ -f ./config.sh ] && . ./config.sh
DATA="${POCKET_MINI_DATA:-$SD/.pocket-mini}"
export POCKET_MINI_DATA="$DATA"
LOGDIR="$SD/.pocket-mini/log"
LOG="$LOGDIR/pocket-mini.log"
STARTS="${POCKET_MINI_TMP:-/tmp}/pocket-mini-starts"
[ -d "$LOGDIR" ] || mkdir -p "$LOGDIR" 2>/dev/null
n=0
[ -f "$STARTS" ] && read -r n <"$STARTS"
case "$n" in '' | *[!0-9]*) n=0 ;; esac
# An update not yet confirmed (mini/src/update.rs): its journal is there. Back to the files before it when the swap was
# cut short (power off), the program is missing, or the new version already failed to come up once.
U="$DATA/update"
# External data gets the migration screen. Only replay a journal on this card.
on_card_update() {
    case "$(cd -P "$U" 2>/dev/null && pwd -P)" in
        "$SD"/*/update) return 0 ;;
        *) return 1 ;;
    esac
}
# Home must still reach Allium if recovery fails or the app is incomplete.
start_failed() {
    orig="${ALLIUM_BASE_DIR:-$SD/.allium}/bin/allium-launcher.allium"
    if [ "$POCKET_MINI_HOME" = 1 ] && [ -x "$orig" ]; then
        exec "$orig"
    fi
    exit 1
}
if [ -f "$U/pending.version" ] && on_card_update; then
    if [ "$n" -ge 1 ] || [ ! -f "$U/pending.swapped" ] || [ ! -f "$PAK/bin/pocket-mini" ]; then
        if [ -f "$U/pending.list" ]; then
            while IFS= read -r f; do
                case "$f" in
                    bin/pocket-mini|launch.sh|config.json|VERSION|README.txt) ;;
                    *) start_failed ;;
                esac
                if [ -f "$PAK/$f.prev" ]; then
                    mv -f "$PAK/$f.prev" "$PAK/$f" || start_failed
                fi
            done <"$U/pending.list"
        fi
        read -r v <"$U/pending.version"
        echo "$v" >"$U/rolled-back"
        rm -f "$U/pending.version" "$U/pending.list" "$U/pending.swapped"
        echo "launch.sh: update $v did not come up (earlier starts $n): back to the version before" >>"$LOG"
        n=0
    fi
fi
if [ ! -x "$PAK/bin/pocket-mini" ]; then
    echo "launch.sh: no $PAK/bin/pocket-mini" >>"$LOG"
    start_failed
fi
echo $((n + 1)) >"$STARTS"
export POCKET_MINI_APP=1 POCKET_MINI_STARTS_FILE="$STARTS" POCKET_MINI_ORIG_FD=3 POCKET_MINI_LOG="$LOG" POCKET_MINI_PAK="$PAK"
FROM="$POCKET_MINI_FROM"
[ -n "$FROM" ] || FROM="Allium's Apps"
echo "launch.sh: start $((n + 1)) from $FROM" >>"$LOG"
# fd 3: alliumd's own stdout (allium.log), handed back to a game before it takes over.
exec 3>&1
# This shell stays (a few hundred KB) while the shelf and the built-in player take turns in one process: when a core
# falls over (killed by a signal) while the player runs (its mark play-running is there), the shelf comes back, at most
# three times in a row; the mark is kept as play-crashed for the next start of that game. A signal for us (power off)
# goes on to the program and nothing is started again.
crashes=0
stop=0
child=
trap 'stop=1; [ -n "$child" ] && kill -TERM "$child" 2>/dev/null' TERM INT HUP
while :; do
    export POCKET_MINI_SESSION="${POCKET_MINI_TMP:-/tmp}/pocket-mini-$$-$crashes"
    rm -f "$POCKET_MINI_SESSION"
    ./bin/pocket-mini >>"$LOG" 2>&1 &
    child=$!
    rc=0
    while :; do
        wait "$child"
        rc=$?
        kill -0 "$child" 2>/dev/null || break
    done
    player=
    if [ -f "$POCKET_MINI_SESSION" ]; then
        read -r player <"$POCKET_MINI_SESSION"
        rm -f "$POCKET_MINI_SESSION"
    fi
    [ "$stop" = 1 ] && exit "$rc"
    [ "$rc" -gt 128 ] && [ "$player" = "$child" ] || exit "$rc"
    mv -f "$DATA/play-running" "$DATA/play-crashed" 2>/dev/null
    crashes=$((crashes + 1))
    echo "launch.sh: the game's core fell over (signal $((rc - 128))), crash $crashes" >>"$LOG"
    [ "$crashes" -ge 3 ] && exit "$rc"
    echo 1 >"$STARTS"
    export POCKET_MINI_BACK_FROM_PLAYER=1 POCKET_MINI_FAILURE="Core stopped (signal $((rc - 128)))"
done
