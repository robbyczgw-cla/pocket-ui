#!/bin/sh
# Removes only the files installed by deploy/kwin/install-desktop.sh.
# Never touches user settings (~/.config/pocket-ui), ROMs, saves, or Steam directories.
#
# Usage:
#   sh uninstall-desktop.sh [options]
#     --prefix DIR     install directory (default: ${XDG_DATA_HOME:-$HOME/.local/share}/pocket-ui-desktop)
#     --apps-dir DIR   desktop entry directory (default: ${XDG_DATA_HOME:-$HOME/.local/share}/applications)
#     -h, --help       show this help
set -u

DATA_HOME=${XDG_DATA_HOME:-$HOME/.local/share}
PREFIX=$DATA_HOME/pocket-ui-desktop
APPS_DIR=$DATA_HOME/applications

usage() {
  sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//'
}

say() { printf '%s\n' "$@"; }
ok() { say "  ok    $*"; }
die() { say "" "STOPPED: $*" >&2; exit 1; }

while [ $# -gt 0 ]; do
  case $1 in
    --prefix) [ $# -ge 2 ] || die "--prefix requires a directory"; PREFIX=$2; shift 2 ;;
    --apps-dir) [ $# -ge 2 ] || die "--apps-dir requires a directory"; APPS_DIR=$2; shift 2 ;;
    -h | --help) usage; exit 0 ;;
    *) die "unknown option: $1 (see sh uninstall-desktop.sh --help)" ;;
  esac
done

say "== removing pocket-ui desktop installation"

DESKTOP_FILE="$APPS_DIR/pocket-ui-desktop.desktop"
if [ -f "$DESKTOP_FILE" ]; then
  if grep -q 'run-pocket-ui-desktop\.sh' "$DESKTOP_FILE" 2>/dev/null; then
    rm -f "$DESKTOP_FILE" || die "cannot remove $DESKTOP_FILE"
    ok "removed desktop entry $DESKTOP_FILE"
  else
    die "$DESKTOP_FILE does not belong to pocket-ui desktop; left untouched"
  fi
else
  ok "no desktop entry ($DESKTOP_FILE)"
fi

if [ -d "$PREFIX" ]; then
  if [ -f "$PREFIX/installed-by-desktop" ] || [ -f "$PREFIX/run-pocket-ui-desktop.sh" ]; then
    rm -rf "$PREFIX" || die "cannot remove $PREFIX"
    ok "removed $PREFIX"
  else
    die "$PREFIX does not look like a pocket-ui desktop installation; left untouched"
  fi
else
  ok "no install directory ($PREFIX)"
fi

say "" "Done. User settings, ROMs, and saves were left untouched."
