#!/bin/sh
# pocket-ui/start.sh on the Brick card (docs/TRIMUI-BRICK-REMOTE.md): the one fixed file of the pocket-ui folder. The entries
# (.tmp_update/updater, trimui/app/MainUI) call it; it runs the program folder app/start.sh and keeps the card working across updates:
#   pocket-ui/app/           the program (bin, lib, cores, ...): what an update replaces as a whole
#   pocket-ui/app.previous/  the one before the last update, kept for the way back
#   pocket-ui/app.new/       an update being unpacked; `.ready` in it once it is complete and checked
#   pocket-ui/storage/, logs/, authorized_keys   the player's: settings, Tailscale's login, Remote access; never touched by an update
# 1. A power cut in the middle of a swap (app renamed away, app.new not yet in its place) is finished, or undone, here.
# 2. pocket-ui exits with 75 after it installed an update: app/start.sh ends with 75 and this script starts the new app/.
# 3. While storage/pocket-ui/update-pending names the version in app/, any end of app/start.sh is that version failing to start
#    (pocket-ui confirms itself by removing the file once its first picture is on screen): app.previous goes back in its place.
#    That works on a full card too: update-pending itself is renamed into the note that the way back has begun
#    (app.previous/.restore-assets) and in the end into the one pocket-ui tells the player about (rolled-back). No file is written.
# Plain sh (BusyBox ash). BRICK_DATA moves the folder for the tests (scripts/test-brick-card.sh).
D=${BRICK_DATA:-$(cd "$(dirname "$0")" && pwd)}
ENTRY=${1:-direct}
STATE=$D/storage/pocket-ui
PENDING=$STATE/update-pending
mkdir -p "$D/logs" 2>/dev/null
say() { echo "$(date '+%H:%M:%S' 2>/dev/null) boot: $*" >>"$D/logs/boot.log" 2>/dev/null; }
release() { cat "$1/RELEASE" 2>/dev/null || echo unknown; }

# A manifest is written into the OLD app before any unchanged asset is renamed.
# Validate every entry before touching either tree. In particular, never follow a
# symlink, overwrite an old file, or silently continue with an asset missing in both.
asset_path() {
  case "$1" in
    cores/*|bios-data/*|port-data/*|bin/brick-egl|bin/curl|bin/dropbearmulti|bin/syncthing|bin/tailscale|bin/tailscaled) ;;
    *) return 1 ;;
  esac
  case "/$1/" in *'\'*|*"$(printf '\r')"*|*'//'*|*'/./'*|*'/../'*) return 1 ;; esac
}
asset_location() { # tree, relative path [any]: absent is OK, links are not; the last part is a file (a file or a folder with `any`)
  tree=$1; rest=$2
  [ ! -L "$tree" ] && { [ ! -e "$tree" ] || [ -d "$tree" ]; } || return 1
  while [ "${rest#*/}" != "$rest" ]; do
    tree=$tree/${rest%%/*}; rest=${rest#*/}
    [ ! -L "$tree" ] && { [ ! -e "$tree" ] || [ -d "$tree" ]; } || return 1
  done
  [ ! -L "$tree/$rest" ] && { [ ! -e "$tree/$rest" ] || [ -f "$tree/$rest" ] || { [ "${3:-}" = any ] && [ -d "$tree/$rest" ]; }; }
}
# `move:<path>` lines: a file or a whole folder of the program folder that the update moved unchanged instead of unpacking it
# again (src/update/brick_delta.rs). Any plain relative path, no hidden part, nothing of the start itself or of storage/.
move_path() {
  case "$1" in ''|/*|.*|*/|*/.*|*'\'*|*"$(printf '\r')"*) return 1 ;; esac
  case "/$1/" in *'//'*|*'/./'*|*'/../'*) return 1 ;; esac
  case "$1" in start.sh|RELEASE|VERSION|asset-packages.json|storage|storage/*) return 1 ;; esac
}
check_assets() { # old, source; a missing manifest is the legacy copy-based update
  old=$1; source=$2
  [ ! -L "$old" ] && [ -d "$old" ] && [ ! -L "$source" ] &&
    { [ ! -e "$source" ] || [ -d "$source" ]; } || return 1
  [ ! -L "$old/.asset-moves" ] || return 1
  [ -e "$old/.asset-moves" ] || return 0
  [ -f "$old/.asset-moves" ] || return 1
  # ash/dash cannot represent NUL bytes; reject rather than letting read erase them.
  LC_ALL=C tr -d '\000' <"$old/.asset-moves" | cmp -s "$old/.asset-moves" - || return 1
  while :; do
    asset=
    IFS= read -r asset
    read_rc=$?
    if [ "$read_rc" != 0 ]; then [ -z "$asset" ] && break; return 1; fi
    case "$asset" in
      move:*)
        asset=${asset#move:}
        move_path "$asset" && asset_location "$old" "$asset" any && asset_location "$source" "$asset" any || return 1
        [ -e "$old/$asset" ] || [ -e "$source/$asset" ] || return 1 ;;
      *)
        asset_path "$asset" && asset_location "$old" "$asset" && asset_location "$source" "$asset" || return 1
        [ -f "$old/$asset" ] || [ -f "$source/$asset" ] || return 1 ;;
    esac
  done <"$old/.asset-moves"
}
restore_assets() { # first check the WHOLE manifest, then restore only absent old files and folders
  check_assets "$1" "$2" || return 1
  old=$1; source=$2
  [ -f "$old/.asset-moves" ] || return 0
  while IFS= read -r asset; do
    case "$asset" in
      move:*)
        asset=${asset#move:}
        if [ ! -e "$old/$asset" ]; then
          case "$asset" in */*) mkdir -p "${old}/${asset%/*}" || return 1 ;; esac
          mv "$source/$asset" "$old/$asset" && sync || return 1
        fi ;;
      *)
        if [ ! -f "$old/$asset" ]; then
          mkdir -p "${old}/${asset%/*}" && mv "$source/$asset" "$old/$asset" && sync || return 1
        fi ;;
    esac
  done <"$old/.asset-moves"
}
blocked() { say "asset recovery blocked: $*; kept program folders for recovery"; exit 1; }
regular() { [ -f "$1" ] && [ ! -L "$1" ]; }
folder() { [ -d "$1" ] && [ ! -L "$1" ]; }
state_folder() { folder "$D/storage" && folder "$STATE"; }
names() { [ ! -e "$2" ] || [ "$(cat "$1")" = "$(release "$2")" ]; } # marker, program folder: the version of that folder, while it is there
finish_rollback() {
  regular "$D/app/.restore-assets" && check_assets "$D/app" "$D/app.failed" && names "$D/app/.restore-assets" "$D/app.failed" &&
    restore_assets "$D/app" "$D/app.failed" || return 1
  mkdir -p "$STATE" && state_folder || return 1
  # The marker goes last and becomes the note itself: until then every start comes back here. A link in the note's place is
  # removed, never followed. The two .tmp files are what an older version of this script left when the card was full.
  if [ -L "$STATE/rolled-back" ]; then rm -f "$STATE/rolled-back" || return 1; fi
  [ ! -d "$STATE/rolled-back" ] || return 1
  rm -f "$PENDING" "$D/app/.asset-moves" "$D/app/.restore-assets.tmp" "$STATE/rolled-back.tmp" && sync &&
    mv -f "$D/app/.restore-assets" "$STATE/rolled-back" && sync
}
rollback() {
  # The phase marker stays in the old tree until BOTH renames and the health
  # markers are durable. A reboot can resume before/after either directory rename.
  old=$D/app.previous; marker=$old/.restore-assets
  folder "$old" || return 1
  if [ -e "$D/app" ] || [ -L "$D/app" ]; then folder "$D/app" || return 1; source=$D/app; else source=$D/app.failed; fi
  if [ ! -e "$marker" ] && [ ! -L "$marker" ]; then
    # Nothing has moved yet: the whole list and the version must be right before anything does.
    check_assets "$old" "$source" && state_folder && regular "$PENDING" &&
      [ "$(cat "$PENDING")" = "$(release "$source")" ] || return 1
    mv -f "$PENDING" "$marker" && sync || return 1
  fi
  regular "$marker" && check_assets "$old" "$source" && names "$marker" "$source" || return 1
  restore_assets "$D/app.previous" "$source" || return 1
  if [ -e "$D/app" ]; then
    rm -rf "$D/app.failed" && mv "$D/app" "$D/app.failed" && sync || return 1
  fi
  mv "$D/app.previous" "$D/app" && sync && finish_rollback
}

# A program folder or a start script that is a link is never followed, and neither is update-pending: look before reading.
[ ! -L "$D/app" ] && [ ! -L "$D/app/start.sh" ] || blocked "the program folder or its start script is a link"
[ ! -L "$PENDING" ] || blocked "update-pending is a link"
# Resume rollback before considering a staged update: a ready app.new left over
# from an older transaction must never win over a rollback already in progress.
if [ -e "$D/app/.restore-assets" ] || [ -L "$D/app/.restore-assets" ]; then
  [ ! -e "$D/app.previous" ] && finish_rollback || blocked "finishing rollback"
elif [ -e "$D/app.previous/.restore-assets" ] || [ -L "$D/app.previous/.restore-assets" ]; then
  rollback || blocked "resuming rollback"
fi
if [ -e "$D/app/.asset-moves" ] || [ -L "$D/app/.asset-moves" ]; then
  check_assets "$D/app" "$D/app.new" || blocked "invalid interrupted asset manifest"
  rm -f "$D/app.new/.ready" && sync && restore_assets "$D/app" "$D/app.new" &&
    rm -f "$D/app/.asset-moves" && sync || blocked "restoring interrupted asset moves"
fi
if [ ! -f "$D/app/start.sh" ]; then
  [ ! -e "$D/app" ] && [ ! -L "$D/app" ] || blocked "existing program folder has no start script"
  if [ -f "$D/app.new/.ready" ] && [ -f "$D/app.new/start.sh" ]; then
    if [ -e "$D/app.previous/.asset-moves" ] || [ -L "$D/app.previous/.asset-moves" ]; then
      check_assets "$D/app.previous" "$D/app.new" || blocked "invalid activation asset manifest"
    fi
    [ ! -L "$D/app.new" ] && mv "$D/app.new" "$D/app" && sync || blocked "finishing update swap"
    say "finished the update to $(release "$D/app") that a power cut interrupted"
  elif [ -f "$D/app.previous/start.sh" ]; then
    restore_assets "$D/app.previous" "$D/app.new" && rm -f "$D/app.previous/.asset-moves" && sync &&
      mv "$D/app.previous" "$D/app" && sync && rm -f "$PENDING" && sync || blocked "restoring previous program"
    say "no program folder: took back $(release "$D/app")"
  fi
fi
if [ -f "$PENDING" ] && [ "$(cat "$PENDING" 2>/dev/null)" != "$(release "$D/app")" ]; then
  say "update-pending names $(cat "$PENDING" 2>/dev/null), not $(release "$D/app"): dropped"
  rm -f "$PENDING"
fi

# The folder may have changed its place above.
[ ! -L "$D/app" ] && [ ! -L "$D/app/start.sh" ] || blocked "the start script is a link"
sh "$D/app/start.sh" "$ENTRY"
rc=$?
if [ "$rc" = 75 ]; then
  say "restart into $(release "$D/app") after an update"
  exec sh "$D/start.sh" "$ENTRY"
fi
if [ -f "$PENDING" ] && [ -f "$D/app.previous/start.sh" ]; then
  bad=$(release "$D/app")
  say "$bad did not start (exit $rc): back to $(release "$D/app.previous")"
  if rollback; then
    exec sh "$D/start.sh" "$ENTRY"
  fi
  blocked "the way back failed"
fi
exit "$rc"
