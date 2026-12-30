#!/bin/bash
# The way back from an update that does not start, on a card without a free block (deploy/brick/boot.sh, the start script of the
# Brick, BaseOS and dArkOS cards): the real script on small made-up cards. Renaming works there, writing a file does not.
#   bash scripts/test-brick-rollback-full.sh                  under dash and BusyBox ash (one that is not installed is named)
#   BRICK_BOOT_SCRIPT=FILE bash scripts/test-brick-rollback-full.sh     the same with another start script, such as an older one
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
BOOT=${BRICK_BOOT_SCRIPT:-$ROOT/deploy/brick/boot.sh}
[ -f "$BOOT" ] || { echo "test-brick-rollback-full: no start script $BOOT"; exit 2; }
WORK=$(mktemp -d "${TMPDIR:-/tmp}/brick-rollback-full.XXXXXX") || exit 1
trap 'rm -rf "${WORK:?}"' EXIT
trap 'exit 143' TERM INT HUP
B=$WORK/card
checks=0 fails=0
ok() { checks=$((checks + 1)); echo "ok   $1"; }
bad() { checks=$((checks + 1)); fails=$((fails + 1)); echo "FAIL $1"; sed 's/^/     | /' "$WORK/output"; }
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; } # label, condition

# Every command that changes the card counts as a step, and at step $STOP_AT the power goes (kill) or the command fails (fail).
# They are functions in front of the script under test: BusyBox prefers its own mv and rm to anything in PATH. sync flushes
# nothing here, the states on either side of it are what the steps go through.
cat >"$WORK/steps.sh" <<'STEPS'
step() {
  [ -n "${STOP_AT:-}" ] || return 0
  # One folder per step: a full card still takes those.
  step_no=1
  while ! command mkdir "$BRICK_DATA/../steps/$step_no" 2>/dev/null; do step_no=$((step_no + 1)); done
  [ "$step_no" = "$STOP_AT" ] || return 0
  command mkdir "$BRICK_DATA/../stopped-$1"
  [ "$STOP_HOW" = fail ] || kill -9 $$
  return 1
}
mv() { step mv && command mv "$@"; }
rm() { step rm && command rm "$@"; }
mkdir() { step mkdir && command mkdir "$@"; }
sync() { step sync; }
STEPS

ASSETS='cores/test.so bios-data/nested/test.dat bin/curl zoneinfo/Europe/Berlin zoneinfo/UTC licences/cores/mgba.txt'
MANIFEST='cores/test.so bios-data/nested/test.dat bin/curl move:zoneinfo move:licences/cores'
app_script() { # name, exit code: each start leaves a folder, so it is counted on a full card as well
  printf '#!/bin/sh\nn=1; while ! mkdir "$BRICK_DATA/ran-%s-$n" 2>/dev/null; do n=$((n + 1)); done\nexit %s\n' "$1" "$2"
}
# What update::install_folder_with leaves: version 2 in app/ with the unchanged parts moved into it, version 1 with their list in
# app.previous/, update-pending without a line end. Version 2 ends with 76. A complete older update lies in app.new.
fixture() {
  rm -rf "$B" "$WORK"/stopped-* "$WORK/steps"
  mkdir -p "$B/app/bin" "$B/app/bios-data/nested" "$B/app/licences/cores" "$B/app/cores" "$B/app/zoneinfo/Europe" "$B/app.new" "$WORK/steps" \
    "$B/app.previous/cores" "$B/app.previous/bios-data/nested" "$B/app.previous/bin" "$B/app.previous/licences" \
    "$B/storage/pocket-ui" "$B/storage/.config/pocket-ui" "$B/storage/saves" "$B/logs"
  cat "$WORK/steps.sh" "$BOOT" >"$B/start.sh"
  app_script new 76 >"$B/app/start.sh"; echo 2 >"$B/app/RELEASE"
  app_script old 0 >"$B/app.previous/start.sh"; echo 1 >"$B/app.previous/RELEASE"
  app_script stale 0 >"$B/app.new/start.sh"; echo 3 >"$B/app.new/RELEASE"; true >"$B/app.new/.ready"
  for a in $ASSETS; do echo "original $a" >"$B/app/$a"; done
  printf '%s\n' $MANIFEST >"$B/app.previous/.asset-moves"
  printf 2 >"$B/storage/pocket-ui/update-pending"
  echo 'theme=night' >"$B/storage/.config/pocket-ui/settings"; printf 'save\000\001' >"$B/storage/saves/game.srm"
  echo 'ssh-ed25519 key' >"$B/authorized_keys"
  player_before=$(player)
}
player() { (cd "$B" && sha256sum storage/.config/pocket-ui/settings storage/saves/game.srm authorized_keys 2>&1); }
restored() { # count: that many entries of the list are back in app.previous
  n=0
  for a in $MANIFEST; do
    [ "$n" -lt "$1" ] || break
    mv "$B/app/${a#move:}" "$B/app.previous/${a#move:}"; n=$((n + 1))
  done
}
# boot [full]: one start. On a full card every write of data is refused; the limit counts for the started program too.
boot() {
  rm -rf "$B"/ran-*
  (
    [ "${1:-}" != full ] || { trap '' XFSZ; ulimit -f 0; }
    BRICK_DATA=$B STOP_AT=${STOP_AT:-} STOP_HOW=${STOP_HOW:-} timeout 10 $SH "$B/start.sh" 2>&1
  ) | cat >"$WORK/output"
  rc=${PIPESTATUS[0]}
}
ran() { ls -d "$B/ran-$1-"* 2>/dev/null | wc -l; }
assets_in() { for a in $ASSETS; do [ "$(cat "$1/$a" 2>/dev/null)" = "original $a" ] || return 1; done; }
nothing_left() {
  [ ! -e "$B/app.previous" ] && [ ! -e "$B/app/.asset-moves" ] && [ ! -e "$B/storage/pocket-ui/update-pending" ] &&
    [ -z "$(find "$B/app" "$B/storage" -name '.restore-assets*' -o -name '*.tmp')" ]
}
# Version 1 is whole and in its place, the note names version 2, the player's files are untouched.
back() {
  assets_in "$B/app" && [ "$(cat "$B/app/RELEASE")" = 1 ] && nothing_left && [ "$(player)" = "$player_before" ] &&
    [ ! -L "$B/storage/pocket-ui/rolled-back" ] && [ "$(cat "$B/storage/pocket-ui/rolled-back" 2>/dev/null)" = 2 ]
}
runs() { [ "$(ran new) $(ran old) $(ran stale)" = "$1" ]; } # new, old, stale
again() { boot full; check "$1: the next start runs the old version once" '[ "$rc" = 0 ] && runs "0 1 0" && back'; }
untouched() { # refused before anything moved
  [ "$rc" = 1 ] && [ "$(ran old) $(ran stale)" = '0 0' ] && assets_in "$B/app" && [ "$(cat "$B/app/RELEASE")" = 2 ] &&
    [ ! -e "$B/app.previous/cores/test.so" ] && [ ! -e "$B/app.failed" ] && [ "$(player)" = "$player_before" ]
}

suite() {
  fixture; : >"$WORK/output"
  check 'the test refuses data and still allows renaming' \
    '! (trap "" XFSZ; ulimit -f 0; $SH -c "echo x >\"$B/data\"") 2>/dev/null && [ ! -s "$B/data" ] && (trap "" XFSZ; ulimit -f 0; mv "$B/data" "$B/data2")'

  # The two files the way back once wrote, refused one at a time (/dev/full answers like a full card), then every write.
  fixture; ln -s /dev/full "$B/app.previous/.restore-assets.tmp"; boot
  check 'no room for the first marker: back to the old version' '[ "$rc" = 0 ] && runs "1 1 0" && back && [ "$(cat "$B/app.failed/RELEASE")" = 2 ]'
  again 'no room for the first marker'
  fixture; ln -s /dev/full "$B/storage/pocket-ui/rolled-back.tmp"; boot
  check 'no room for the note: back to the old version' '[ "$rc" = 0 ] && runs "1 1 0" && back'
  again 'no room for the note'
  fixture; boot full
  check 'a full card: back to the old version' '[ "$rc" = 0 ] && runs "1 1 0" && back && [ "$(cat "$B/app.failed/RELEASE")" = 2 ]'
  again 'a full card'
  fixture; boot
  check 'a card with room: back to the old version' '[ "$rc" = 0 ] && runs "1 1 0" && back'
  fixture; for a in $MANIFEST; do a=${a#move:}; cp -R "$B/app/$a" "$B/app.previous/$a"; done; rm "$B/app.previous/.asset-moves"; boot full
  check 'an update that copied its parts, without a list: back to the old version' '[ "$rc" = 0 ] && runs "1 1 0" && back'

  # The power goes before each step in turn, or that step fails. The next start, still on a full card, finishes the way back.
  for how in kill fail; do
    step=1 blocked_moves=0
    while [ "$step" -lt 80 ]; do
      fixture; STOP_AT=$step STOP_HOW=$how boot full
      stopped=$(ls -d "$WORK"/stopped-* 2>/dev/null); stopped=${stopped##*/stopped-}
      [ -n "$stopped" ] || break
      if [ $how = fail ] && [ "$stopped" = mv ]; then
        blocked_moves=$((blocked_moves + 1))
        check "a move that fails (step $step) starts nothing" '[ "$rc" = 1 ] && [ "$(ran old) $(ran stale)" = "0 0" ]'
      fi
      boot full
      check "$how at step $step ($stopped): the next start ends with the old version" '[ "$rc" = 0 ] && [ "$(ran old) $(ran stale)" = "1 0" ] && back'
      step=$((step + 1))
    done
    check "$how was tried at every step" '[ "$step" -gt 12 ] && [ "$step" -lt 80 ] && { [ $how = kill ] || [ "$blocked_moves" -ge 7 ]; }'
  done

  # What an older start script left behind when the power went or the card was full: its marker is a file of its own, so
  # update-pending may still be there. The full card also left the empty beginnings of its two files.
  for pending in kept gone; do
    for at in marked restored-2 restored-5 failed-renamed old-renamed noted cleaned; do
      fixture; echo 2 >"$B/app.previous/.restore-assets"; true >"$B/app.previous/.restore-assets.tmp"
      [ $pending = kept ] || rm "$B/storage/pocket-ui/update-pending"
      case $at in marked) ;; restored-2) restored 2 ;; *) restored 5 ;; esac
      case $at in failed-renamed|old-renamed|noted|cleaned) mv "$B/app" "$B/app.failed" ;; esac
      case $at in old-renamed|noted|cleaned) mv "$B/app.previous" "$B/app"; true >"$B/storage/pocket-ui/rolled-back.tmp" ;; esac
      case $at in noted|cleaned) echo 2 >"$B/storage/pocket-ui/rolled-back" ;; esac
      [ $at != cleaned ] || rm -f "$B/app/.asset-moves" "$B/storage/pocket-ui/update-pending"
      boot full
      check "older script stopped at $at, update-pending $pending: finished, the old version runs once" '[ "$rc" = 0 ] && runs "0 1 0" && back'
    done
  done

  # Nothing moves when the list, the version or a file in the way is not what it must be.
  fixture; echo ../outside >>"$B/app.previous/.asset-moves"; boot full
  check 'a bad line at the end of the list: nothing moves' 'untouched && [ -f "$B/storage/pocket-ui/update-pending" ]'
  fixture; rm "$B/app/bin/curl"; assets=$ASSETS; ASSETS=${ASSETS/bin\/curl /}; boot full
  check 'a listed part that is in neither folder: nothing moves' 'untouched && [ -f "$B/storage/pocket-ui/update-pending" ]'
  ASSETS=$assets
  fixture; echo 'printf 9 >"$BRICK_DATA/storage/pocket-ui/update-pending"; exit 76' >"$B/app/start.sh"; boot
  check 'update-pending names another version after the start: nothing moves' 'untouched && [ ! -e "$B/app.previous/.restore-assets" ]'
  fixture; mv "$B/storage/pocket-ui/update-pending" "$B/elsewhere"; ln -s "$B/elsewhere" "$B/storage/pocket-ui/update-pending"; boot full
  check 'update-pending is a link: nothing moves and nothing starts' 'untouched && [ "$(ran new)" = 0 ] && [ -L "$B/storage/pocket-ui/update-pending" ] && [ "$(cat "$B/elsewhere")" = 2 ]'
  fixture; echo 9 >"$B/elsewhere"; rm "$B/storage/pocket-ui/update-pending"; ln -s "$B/elsewhere" "$B/storage/pocket-ui/update-pending"; boot full
  check 'update-pending is a link that names another version: the same' 'untouched && [ "$(ran new)" = 0 ] && [ -L "$B/storage/pocket-ui/update-pending" ]'
  fixture; echo 'rm "$BRICK_DATA/storage/pocket-ui/update-pending"; ln -s "$BRICK_DATA/app/RELEASE" "$BRICK_DATA/storage/pocket-ui/update-pending"; exit 76' >"$B/app/start.sh"; boot full
  check 'update-pending became a link after the start: nothing moves' 'untouched && [ ! -e "$B/app.previous/.restore-assets" ]'
  fixture; ln -s "$B/authorized_keys" "$B/app.previous/.restore-assets"; boot full
  check 'the marker is a link: nothing moves and nothing starts' 'untouched && [ "$(ran new)" = 0 ]'
  fixture; ln -s "$B/nowhere" "$B/app.previous/.restore-assets"; boot full
  check 'the marker is a link to nothing: the same' 'untouched && [ "$(ran new)" = 0 ]'
  fixture; echo 9 >"$B/app.previous/.restore-assets"; boot full
  check 'the marker names another version: nothing moves and nothing starts' 'untouched && [ "$(ran new)" = 0 ]'
  fixture; mv "$B/app" "$B/elsewhere"; ln -s "$B/elsewhere" "$B/app"; boot full
  check 'the new version is a link: it is never started and nothing moves' '[ "$rc" = 1 ] && runs "0 0 0" && [ -f "$B/storage/pocket-ui/update-pending" ] && assets_in "$B/elsewhere" && [ -L "$B/app" ] && [ ! -e "$B/app.previous/cores/test.so" ]'
  rm "$B/storage/pocket-ui/update-pending"; boot full
  check 'the same without update-pending' '[ "$rc" = 1 ] && runs "0 0 0" && [ -L "$B/app" ]'
  fixture; mv "$B/app/start.sh" "$B/elsewhere"; ln -s "$B/elsewhere" "$B/app/start.sh"; boot full
  check 'the start script of the new version is a link: the same' 'untouched && [ "$(ran new)" = 0 ]'
  fixture; mv "$B/app.previous/start.sh" "$B/elsewhere"; ln -s "$B/elsewhere" "$B/app.previous/start.sh"; boot full
  check 'the start script of the old version is a link: it is never started' '[ "$rc" = 1 ] && runs "1 0 0"'
  # The marker is compared with the failed version once more after each of the two folder changes.
  for at in failed-renamed old-renamed cleaned; do
    fixture; echo 9 >"$B/app.previous/.restore-assets"; restored 5; mv "$B/app" "$B/app.failed"; kept=$B/app.previous
    [ $at = failed-renamed ] || { mv "$B/app.previous" "$B/app"; kept=$B/app; }
    [ $at != cleaned ] || rm "$B/app/.asset-moves" "$B/storage/pocket-ui/update-pending"
    boot full
    check "the marker names another version than app.failed ($at): no note, nothing starts, the marker stays" \
      '[ "$rc" = 1 ] && runs "0 0 0" && [ ! -e "$B/storage/pocket-ui/rolled-back" ] && [ "$(cat "$kept/.restore-assets")" = 9 ] && assets_in "$kept" && [ "$(cat "$B/app.failed/RELEASE")" = 2 ]'
    echo 2 >"$kept/.restore-assets"; boot full
    check "and with the right version ($at) the way back is finished" '[ "$rc" = 0 ] && runs "0 1 0" && back'
  done
  fixture; ln -s "$B/authorized_keys" "$B/storage/pocket-ui/rolled-back"; boot full
  check 'a link in the place of the note is replaced, what it names stays' '[ "$rc" = 0 ] && runs "1 1 0" && back'
}

# Both shells at once, each in a folder of its own; the reports follow in order.
shells=0
for SH in dash 'busybox ash'; do
  command -v "${SH%% *}" >/dev/null 2>&1 || { echo "skip   $SH is not installed"; continue; }
  shells=$((shells + 1))
  mkdir "$WORK/$shells"
  (
    trap - EXIT
    cp "$WORK/steps.sh" "$WORK/$shells/"; WORK=$WORK/$shells; B=$WORK/card
    echo "== the way back on a full card under $SH"
    suite
    echo "$checks $fails" >"$WORK/counts"
  ) >"$WORK/$shells.log" 2>&1 &
done
wait
[ "$shells" -gt 0 ] || { echo 'test-brick-rollback-full: neither dash nor BusyBox is installed'; exit 1; }
for i in $(seq "$shells"); do
  cat "$WORK/$i.log"
  if read -r c f <"$WORK/$i/counts"; then checks=$((checks + c)) fails=$((fails + f)); else echo 'FAIL one shell stopped early'; fails=$((fails + 1)); fi
done 2>/dev/null
if [ "$fails" = 0 ]; then echo "test-brick-rollback-full: all passed ($checks checks)"; else echo "test-brick-rollback-full: $fails of $checks FAILED"; exit 1; fi
