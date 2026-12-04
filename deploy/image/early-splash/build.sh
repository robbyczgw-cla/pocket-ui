#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# Copyright (c) 2026 Robby Czesany
# Builds pocket-splash-early (early_splash.c, freestanding aarch64, no libc) the way the pinned one was built:
#   sh deploy/image/early-splash/build.sh            writes deploy/image/early-splash/pocket-splash-early, prints its sha256
#   sh deploy/image/early-splash/build.sh --check    builds into a temporary folder and compares with the pinned one
# The image kit takes the committed binary and checks its sha256 against PIN below (scripts/image/build.sh), so a card
# never carries an unpinned one. Needs Ubuntu 24.04's gcc-13-aarch64-linux-gnu 13.3.0 + binutils 2.42 (the RG556 stage-1
# helpers' compiler; another version gives other bytes): without it --check only checks the pin.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
PIN=df1cdeee1a5e3fc5d058eab52937a0124f364230921a989be8e5a95b040288ad
CC=${CC_AARCH64:-aarch64-linux-gnu-gcc}
FLAGS="-Wall -Wextra -Werror -Os -ffreestanding -fno-builtin -fno-tree-loop-distribute-patterns -fno-stack-protector -fno-asynchronous-unwind-tables -fno-unwind-tables -fno-ident -nostdlib -static -Wl,--build-id=none -Wl,-z,noexecstack"
s() { sha256sum "$1" | cut -d' ' -f1; }
check_pin() {
  [ "$(s "$HERE/pocket-splash-early")" = "$PIN" ] || { echo "pocket-splash-early is not the pinned build ($PIN)" >&2; return 1; }
}
build() { # out
  if ! command -v "$CC" >/dev/null 2>&1 || [ "$("$CC" -dumpfullversion 2>/dev/null)" != 13.3.0 ]; then
    echo "no $CC 13.3.0 here" >&2
    return 3
  fi
  # shellcheck disable=SC2086
  (cd "$HERE" && "$CC" $FLAGS -o "$1" early_splash.c)
  "${CC%gcc}strip" --strip-all "$1"
}
if [ "${1:-}" = --check ]; then
  check_pin || exit 1
  W=$(mktemp -d "${TMPDIR:-/tmp}/early-build.XXXXXX"); trap 'rm -rf "$W"' EXIT
  rc=0; build "$W/b" || rc=$?
  if [ $rc = 3 ]; then echo "pin ok; rebuild skipped (no compiler of that version)"; exit 0; fi
  [ $rc = 0 ] || exit 1
  [ "$(s "$W/b")" = "$PIN" ] || { echo "early_splash.c builds to $(s "$W/b"), the pin is $PIN: rebuild and pin (build.sh)" >&2; exit 1; }
  echo "pin ok, rebuild matches"
  exit 0
fi
build "$HERE/pocket-splash-early"
chmod 755 "$HERE/pocket-splash-early"
echo "pocket-splash-early $(s "$HERE/pocket-splash-early") ($(wc -c <"$HERE/pocket-splash-early") bytes): put it into PIN in this file"
