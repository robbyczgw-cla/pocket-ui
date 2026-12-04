#!/bin/sh
# Early entry for a Brick on TrimUI's own firmware: its start script runs the card's System/starts/*.sh first, before its own
# services and before the card's trimui/app/MainUI. This only puts pocket-ui's start picture up (pocket-ui/app/start.sh picture:
# docs/TRIMUI-BRICK-STANDALONE.md) and returns at once; the real start through MainUI takes the picture over. Nothing happens
# without pocket-ui and its MainUI entry on the card, and nothing outside the card is touched.
C=$(cd "$(dirname "$0")/../.." && pwd)
[ -f "$C/trimui/app/MainUI" ] && [ -f "$C/pocket-ui/app/start.sh" ] || exit 0
sh "$C/pocket-ui/app/start.sh" picture >/dev/null 2>&1
exit 0
