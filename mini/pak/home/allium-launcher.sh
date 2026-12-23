#!/bin/sh
# POCKET-MINI-WRAPPER 3: pocket-ui mini as the home screen, in the place of Allium's launcher
# (.allium/bin/allium-launcher). Put here by pocket-ui mini's Settings > System & updates > Start at power on
# (mini/src/home.rs); Allium's own launcher is kept beside this file as allium-launcher.allium and comes back with
# Settings > System & updates > Start at power on > Allium.
# alliumd starts this file whenever no game runs: at power on and after every game. It starts pocket-ui mini, or
# Allium's own launcher when
#   - pocket-ui mini asked for Allium's list (MENU on Home > Exit to Allium, or MENU held while starting): a note in /tmp, used once,
#   - pocket-ui mini did not come up twice in a row (counted in /tmp, so a restart tries again),
#   - the app folder or its program is gone,
#   - the card has a file pocket-mini-off.txt in its top folder (the switch from any computer).
# Only shell builtins before the exec: each program started costs on the A7.
SD="${ALLIUM_SD_ROOT:-/mnt/SDCARD}"
SD="${SD%/}"
BIN="${0%/*}"
ORIG="$BIN/allium-launcher.allium"
PAK="$SD/Apps/pocket-ui mini.pak"
T="${POCKET_MINI_TMP:-/tmp}"
STARTS="$T/pocket-mini-starts"
NOTE="$T/pocket-mini-to-allium"
LOGDIR="$SD/.pocket-mini/log"
LOG="$LOGDIR/pocket-mini.log"
[ -d "$LOGDIR" ] || mkdir -p "$LOGDIR" 2>/dev/null
allium() {
    echo "home: $1: Allium's own launcher" >>"$LOG" 2>/dev/null
    exec "$ORIG"
}
if [ -f "$ORIG" ]; then
    if [ -f "$NOTE" ]; then
        rm -f "$NOTE"
        allium "Allium's list asked for"
    fi
    [ -f "$SD/pocket-mini-off.txt" ] && allium "$SD/pocket-mini-off.txt is on the card"
    [ -f "$PAK/launch.sh" ] || allium "no $PAK/launch.sh"
    n=0
    [ -f "$STARTS" ] && read -r n <"$STARTS"
    case "$n" in '' | *[!0-9]*) n=0 ;; esac
    # A missing program may still have a journal and a .prev file. Let launch.sh check first.
    [ -f "$PAK/bin/pocket-mini" ] && [ "$n" -ge 2 ] && allium "pocket-ui mini did not come up $n times in a row"
elif [ ! -f "$PAK/launch.sh" ]; then
    # Neither is there: wait, so alliumd does not start this again at once, over and over.
    echo "home: neither $ORIG nor $PAK/launch.sh is there" >>"$LOG" 2>/dev/null
    sleep 10
    exit 1
fi
# The app's own start (its update rollback, its count of starts, its settings), as from Allium's Apps.
export POCKET_MINI_HOME=1
cd "$PAK" || allium "no $PAK"
exec /bin/sh ./launch.sh
