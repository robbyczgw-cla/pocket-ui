#!/bin/sh
# pocket-ui mini in OnionOS's Apps. The program, its settings (config.sh) and its updates live in one place on the
# card, the app folder Allium uses (Apps/pocket-ui mini.pak/); this hands over to its launch.sh. OnionOS's own menu
# comes back when pocket-ui mini ends, and after a game started from it.
HERE="$(cd "$(dirname "$0")" && pwd)"
PAK="$(cd "$HERE/../../Apps/pocket-ui mini.pak" 2>/dev/null && pwd)"
if [ -z "$PAK" ] || [ ! -f "$PAK/launch.sh" ]; then
    SD="${ALLIUM_SD_ROOT:-/mnt/SDCARD}"
    PAK="${SD%/}/Apps/pocket-ui mini.pak"
fi
if [ ! -f "$PAK/launch.sh" ]; then
    echo "pocket-ui mini: no $PAK/launch.sh (unzip the whole zip into the card's top folder)" >&2
    exit 1
fi
export POCKET_MINI_FROM="OnionOS's Apps"
exec /bin/sh "$PAK/launch.sh" "$@"
