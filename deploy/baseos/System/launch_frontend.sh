#!/bin/sh
# BaseOS generic frontend entry point: /mnt/sdcard/System/launch_frontend.sh
# BaseOS exports /etc/baseos-release (BASEOS_TARGET, BASEOS_PANEL_ROTATION_CCW, ...)
# and runs this script with /bin/sh and cwd=/mnt/sdcard.
# pocket-ui/start.sh is the card's fixed boot script (deploy/brick/boot.sh, as on the Brick card and the dArkOS port): it
# finishes or undoes an update swap a power cut interrupted and takes back a just-installed version that does not start, then
# runs pocket-ui/app/start.sh. A card without it (copied by hand from an older package) starts the program folder directly.
CARD=$(cd "$(dirname "$0")/.." && pwd)
if [ -f "$CARD/pocket-ui/start.sh" ]; then
  exec /bin/sh "$CARD/pocket-ui/start.sh" baseos "$@"
fi
exec /bin/sh "$CARD/pocket-ui/app/start.sh" baseos "$@"
