#!/bin/sh
# Unprivileged user-space installer for pocket-ui KDE Plasma 6 Desktop Mode (Steam Deck Desktop Mode and Linux desktops).
# Installs exclusively under ${XDG_DATA_HOME:-$HOME/.local/share}/pocket-ui-desktop (or --prefix DIR) and writes one
# desktop entry under ${XDG_DATA_HOME:-$HOME/.local/share}/applications. Never requires root, never touches /storage,
# Steam files, ROMs, or saves.
#
# Usage:
#   sh install-desktop.sh [options]
#     --check          verify package checksums and binaries without writing to the target prefix or applications dir
#     --prefix DIR     install directory (default: ${XDG_DATA_HOME:-$HOME/.local/share}/pocket-ui-desktop)
#     --apps-dir DIR   desktop entry directory (default: ${XDG_DATA_HOME:-$HOME/.local/share}/applications)
#     --source DIR     folder containing the binaries (files/ subfolder or flat binaries; default: script directory)
#     -h, --help       show this help
set -u

HERE=$(cd "$(dirname "$0")" && pwd)
DATA_HOME=${XDG_DATA_HOME:-$HOME/.local/share}
PREFIX=$DATA_HOME/pocket-ui-desktop
APPS_DIR=$DATA_HOME/applications
SOURCE=$HERE
CHECK_ONLY=0

usage() {
  sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//'
}

say() { printf '%s\n' "$@"; }
ok() { say "  ok    $*"; }

STAGE=
BACKUP=
cleanup_stage() {
  [ -z "$STAGE" ] || rm -rf "$STAGE"
  if [ -n "$BACKUP" ] && [ -d "$BACKUP" ] && [ ! -e "$PREFIX" ]; then
    mv "$BACKUP" "$PREFIX" 2>/dev/null || :
  fi
}
trap 'cleanup_stage' EXIT

die() {
  say "" "NOT INSTALLED: $*" >&2
  exit 1
}

while [ $# -gt 0 ]; do
  case $1 in
    --check) CHECK_ONLY=1; shift ;;
    --prefix) [ $# -ge 2 ] || die "--prefix requires a directory"; PREFIX=$2; shift 2 ;;
    --apps-dir) [ $# -ge 2 ] || die "--apps-dir requires a directory"; APPS_DIR=$2; shift 2 ;;
    --source) [ $# -ge 2 ] || die "--source requires a directory"; SOURCE=$2; shift 2 ;;
    -h | --help) usage; exit 0 ;;
    *) die "unknown option: $1 (see sh install-desktop.sh --help)" ;;
  esac
done

[ -d "$SOURCE" ] || die "source folder does not exist: $SOURCE"
if [ -d "$SOURCE/files" ]; then
  F=$SOURCE/files
else
  F=$SOURCE
fi

LAUNCHER_SRC=$HERE/run-pocket-ui-desktop.sh
UNINSTALL_SRC=$HERE/uninstall-desktop.sh
DESKTOP_IN=$HERE/pocket-ui-desktop.desktop.in
[ -f "$F/run-pocket-ui-desktop.sh" ] && LAUNCHER_SRC=$F/run-pocket-ui-desktop.sh
[ -f "$F/uninstall-desktop.sh" ] && UNINSTALL_SRC=$F/uninstall-desktop.sh
[ -f "$F/pocket-ui-desktop.desktop.in" ] && DESKTOP_IN=$F/pocket-ui-desktop.desktop.in

for req in "$LAUNCHER_SRC" "$UNINSTALL_SRC" "$DESKTOP_IN"; do
  [ -f "$req" ] || die "required file missing from desktop package: $req"
done

say "pocket-ui desktop installer (KDE Plasma 6 Wayland)"
say "== checks (nothing is changed yet)"

# Verify SHA256SUMS whenever present (required for release packages).
if [ -f "$F/SHA256SUMS" ]; then
  (cd "$F" && sha256sum -c SHA256SUMS >/dev/null 2>&1) || die "package integrity check failed (SHA256SUMS mismatch)"
  ok "package checksums verified (SHA256SUMS)"
else
  die "SHA256SUMS is missing in $F: unpack the full package before installing"
fi

VERSION=
if [ -f "$F/VERSION" ]; then
  VERSION=$(tr -d '\r\n' <"$F/VERSION")
fi

# Stage binaries in a temporary folder. During --check, stage strictly in TMPDIR so PREFIX/HOME stay untouched.
if [ "$CHECK_ONLY" = 1 ]; then
  STAGE=$(mktemp -d "${TMPDIR:-/tmp}/pocket-ui-desktop-check.XXXXXX") || die "cannot create temporary check directory"
else
  PREFIX_PARENT=$(dirname "$PREFIX")
  mkdir -p "$PREFIX_PARENT" || die "cannot create parent directory $PREFIX_PARENT"
  STAGE=$(mktemp -d "$PREFIX_PARENT/.pocket-ui-desktop-stage.XXXXXX") || die "cannot create staging directory in $PREFIX_PARENT"
fi

for b in pocket-ui pocket-core pocket-kwin; do
  [ -f "$F/$b" ] || die "$b is missing from $F"
  cp "$F/$b" "$STAGE/$b" && chmod 755 "$STAGE/$b" || die "cannot stage $b"
done
cp "$LAUNCHER_SRC" "$STAGE/run-pocket-ui-desktop.sh" && chmod 755 "$STAGE/run-pocket-ui-desktop.sh" || die "cannot stage launcher"
cp "$UNINSTALL_SRC" "$STAGE/uninstall-desktop.sh" && chmod 755 "$STAGE/uninstall-desktop.sh" || die "cannot stage uninstaller"
[ ! -d "$F/fonts" ] || cp -r "$F/fonts" "$STAGE/fonts" || die "cannot stage fonts"
[ ! -d "$F/cores" ] || cp -r "$F/cores" "$STAGE/cores" || die "cannot stage bundled cores"
[ ! -f "$F/VERSION" ] || cp "$F/VERSION" "$STAGE/VERSION" || die "cannot stage VERSION"

# Verify every binary executes cleanly and reports the expected version.
for b in pocket-ui pocket-core pocket-kwin; do
  got=$("$STAGE/$b" --version 2>&1)
  if [ -n "$VERSION" ]; then
    [ "$got" = "$b $VERSION" ] || die "$b --version reported '$got', expected '$b $VERSION'"
  else
    case $got in
      "$b "*) ;;
      *) die "$b --version failed (got: '$got')" ;;
    esac
  fi
done
ok "pocket-ui, pocket-core, and pocket-kwin pass --version${VERSION:+ ($VERSION)}"

# Check runtime launcher syntax.
sh -n "$STAGE/run-pocket-ui-desktop.sh" || die "desktop launcher has a syntax error"
ok "desktop launcher syntax verified"

if [ "$CHECK_ONLY" = 1 ]; then
  rm -rf "$STAGE"
  STAGE=
  say "" "All checks passed. Nothing was changed (--check)."
  exit 0
fi

say "== installing to $PREFIX"
# Refuse to replace an existing non-empty directory (or non-directory / symlink) that does not belong to pocket-ui desktop.
# Unmarked directories are never checked via `ls` or moved into a backup that is `rm -rf`'d; they are only removed
# atomically via `rmdir`, which fails safely if any file exists (hidden, unreadable, or added concurrently).
EXISTING_INSTALL=0
if [ -L "$PREFIX" ]; then
  die "$PREFIX is a symlink; refusing to overwrite it"
elif [ -e "$PREFIX" ]; then
  [ -d "$PREFIX" ] || die "$PREFIX exists and is not a directory; refusing to overwrite it"
  if [ -f "$PREFIX/installed-by-desktop" ] || [ -f "$PREFIX/run-pocket-ui-desktop.sh" ]; then
    EXISTING_INSTALL=1
  fi
fi

printf 'version=%s\ninstalled=%s\n' "${VERSION:-unknown}" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" >"$STAGE/installed-by-desktop" || die "cannot write install marker"

# Atomic directory swap with rollback on failure.
REMOVED_EMPTY=0
if [ "$EXISTING_INSTALL" = 1 ]; then
  BACKUP="$PREFIX_PARENT/.pocket-ui-desktop-old.$$"
  rm -rf "$BACKUP"
  mv "$PREFIX" "$BACKUP" || die "cannot back up existing installation at $PREFIX"
elif [ -e "$PREFIX" ]; then
  rmdir "$PREFIX" 2>/dev/null || die "$PREFIX already exists and does not look like a pocket-ui desktop installation; refusing to overwrite it"
  REMOVED_EMPTY=1
fi
if ! mv "$STAGE" "$PREFIX"; then
  if [ -n "$BACKUP" ] && [ -d "$BACKUP" ]; then
    mv "$BACKUP" "$PREFIX" 2>/dev/null || :
    BACKUP=
  elif [ "$REMOVED_EMPTY" = 1 ]; then
    mkdir "$PREFIX" 2>/dev/null || :
  fi
  die "cannot move staged installation into $PREFIX"
fi
STAGE=
if [ -n "$BACKUP" ] && [ -d "$BACKUP" ]; then
  rm -rf "$BACKUP"
  BACKUP=
fi
ok "installed files into $PREFIX"

# Write FreeDesktop .desktop entry safely (escaping spaces and special chars in Exec=).
mkdir -p "$APPS_DIR" || die "cannot create applications directory $APPS_DIR"
DESKTOP_FILE="$APPS_DIR/pocket-ui-desktop.desktop"
LAUNCHER_INSTALLED="$PREFIX/run-pocket-ui-desktop.sh"

# Desktop Entry Exec escaping: escape \, ", $, ` inside double quotes, and % as %%.
esc_exec=$(printf '%s' "$LAUNCHER_INSTALLED" | sed 's/\\/\\\\/g; s/"/\\"/g; s/\$/\\$/g; s/`/\\`/g; s/%/%%/g')
EXEC_LINE="\"$esc_exec\""

{
  while IFS= read -r line || [ -n "$line" ]; do
    case $line in
      Exec=@EXEC@) printf 'Exec=%s\n' "$EXEC_LINE" ;;
      Path=@WORKDIR@) printf 'Path=%s\n' "$PREFIX" ;;
      *) printf '%s\n' "$line" ;;
    esac
  done <"$DESKTOP_IN"
} >"$DESKTOP_FILE.new" || die "cannot generate desktop entry"
chmod 644 "$DESKTOP_FILE.new"
mv -f "$DESKTOP_FILE.new" "$DESKTOP_FILE" || die "cannot place desktop entry $DESKTOP_FILE"
ok "desktop entry $DESKTOP_FILE"

say "" "Installed pocket-ui Desktop Mode to $PREFIX."
say "Launch from your KDE application menu or run: \"$LAUNCHER_INSTALLED\""
say "Uninstall: sh \"$PREFIX/uninstall-desktop.sh\" --prefix \"$PREFIX\" --apps-dir \"$APPS_DIR\""
