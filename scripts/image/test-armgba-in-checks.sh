#!/bin/sh
# Every family's card check expects what make-image*.sh --armgba stages, exactly as scripts/armgba-files.sh --expected lists it
# (02./03.12.2026: check-h700.sh learned it in 1ca69b6c2, the SM8250 check.sh did not, so an SM8250 card with armGBA failed
# "exactly the expected files"). Runs each check's own armGBA block on staged trees, no Docker and no image.
#   sh scripts/image/test-armgba-in-checks.sh
cd "$(dirname "$0")/../.." || exit 2
ROOT=$(pwd)
bad=0
T=$(mktemp -d "${TMPDIR:-/tmp}/test-armgba-checks.XXXXXX") || exit 2
trap 'rm -rf "$T"' EXIT
V=9.9
# Four trees: "both" (the core staged and named by the binary, as make-image stages it), "file" (staged, the binary does not
# name it), "named" (the binary names it, nothing staged: the check must still run, and fail on the card), "none" (no armGBA).
for t in both file named none; do mkdir -p "$T/$t/pocket-ui/releases/$V"; : >"$T/$t/pocket-ui/releases/$V/pocket-ui"; done
for t in both file; do
  C=$T/$t/pocket-ui/releases/$V/cores
  mkdir -p "$C/armgba"
  : >"$C/armgba_libretro.so"; : >"$C/armgba/LICENSE"; : >"$C/armgba/SOURCE-OFFER.txt"; : >"$C/armgba/SOURCE.txt"
  (cd "$C/armgba" && { find . -type f ! -name SHA256SUMS | LC_ALL=C sort | xargs sha256sum; sha256sum ../armgba_libretro.so; } >SHA256SUMS)
done
for t in both named; do printf 'binary naming cores/armgba_libretro.so\n' >"$T/$t/pocket-ui/releases/$V/pocket-ui"; done
sh scripts/armgba-files.sh --expected "$V" "$T/both/pocket-ui/releases/$V/cores" >"$T/want.raw" || { echo "FAIL armgba-files.sh --expected"; exit 1; }
LC_ALL=C sort "$T/want.raw" >"$T/want"
# cores/, the core, armgba/, SHA256SUMS and the three files SHA256SUMS names in the folder
[ "$(wc -l <"$T/want")" -eq 7 ] && grep -qx "755 0:0 d ./pocket-ui/releases/$V/cores" "$T/want" \
  || { echo "FAIL armgba-files.sh --expected: not cores/, the core, its folder and the 4 files"; cat "$T/want"; exit 1; }
# Every check that builds the card's expected file list is a family check (check.sh: SM8250; check-h700.sh: the others).
for c in scripts/image/check.sh scripts/image/check-*.sh; do
  grep -q 'lists/storage.expected' "$c" || continue
  # The check's armGBA block: from its "# armGBA (scripts/armgba-files.sh" comment to the block's closing "fi".
  awk '/^# armGBA \(scripts\/armgba-files\.sh/ { f = 1 } f { print } f && /^fi$/ { exit }' "$c" | sed "s#/repo/#$ROOT/#g" >"$T/block"
  if ! grep -q 'armgba-files.sh --expected' "$T/block"; then
    echo "FAIL $c has no armGBA block (armgba-files.sh --expected), but make-image --armgba stages cores/armgba*"; bad=1; continue
  fi
  # The block must add to the STORAGE list before the check compares it ("exactly the expected files, owners and modes").
  at_block=$(grep -n '^# armGBA (scripts/armgba-files.sh' "$c" | head -n 1 | cut -d: -f1)
  at_compare=$(grep -nF 'same "$W/lists/storage" "$W/lists/storage.expected"' "$c" | head -n 1 | cut -d: -f1)
  if [ -z "$at_compare" ] || [ "$at_block" -gt "$at_compare" ]; then
    echo "FAIL $c adds the armGBA lines after its 'exactly the expected files' comparison (or has none)"; bad=1
  fi
  # ... and after the list is first written (a '>' write after the block would drop the armGBA lines).
  at_write=$(grep -nF ' >"$W/lists/storage.expected"' "$c" | tail -n 1 | cut -d: -f1)
  if [ -z "$at_write" ] || [ "$at_block" -lt "$at_write" ]; then
    echo "FAIL $c adds the armGBA lines before its STORAGE list is written (or never writes one)"; bad=1
  fi
  for t in both file named none; do
    W=$T/w-$t; mkdir -p "$W/lists"; : >"$W/lists/storage.expected"; : >"$T/checks"
    # check() records the command it would run, with this tree's variables (the real one runs it in the tools container).
    (check() { eval "printf '%s\n' \"$2\"" >>"$T/checks"; }; S=$T/$t; W=$W; . "$T/block") 2>/dev/null
    LC_ALL=C sort -o "$W/lists/storage.expected" "$W/lists/storage.expected"
    want_check="sh $ROOT/scripts/armgba-files.sh --check $T/$t/pocket-ui/releases/$V/cores"
    case $t in
      both|file)
        if cmp -s "$T/want" "$W/lists/storage.expected" && grep -qxF "$want_check" "$T/checks"; then
          echo "ok   $c ($t): expects exactly armgba-files.sh --expected and runs armgba-files.sh --check on the card's cores/"
        else
          echo "FAIL $c ($t): its armGBA lines differ from armgba-files.sh --expected, or it does not run --check on cores/"
          diff "$T/want" "$W/lists/storage.expected" | sed 's/^/     /'; sed 's/^/     ran: /' "$T/checks"; bad=1
        fi ;;
      named)
        if grep -qxF "$want_check" "$T/checks"; then echo "ok   $c (named): a binary that names armGBA gets the --check, also with nothing staged"
        else echo "FAIL $c (named): the binary names armGBA, but no --check ran"; bad=1; fi ;;
      none)
        if [ -s "$W/lists/storage.expected" ] || [ -s "$T/checks" ]; then echo "FAIL $c (none): expects armGBA files on a card without armGBA"; bad=1
        else echo "ok   $c (none): expects nothing of armGBA on a card without it"; fi ;;
    esac
  done
done
exit $bad
