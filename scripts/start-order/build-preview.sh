#!/usr/bin/env bash
# build-preview.sh profile|compare: a private pocket-ui for the Brick family (glibc 2.33) whose start is ordered.
#   profile   the program with its symbols and its map, for make-list.py
#   compare   the same program, ordered by brick.txt, next to the unordered one
# From the work root: tools/air-build.sh --host air -m arm -x -f a61.tar WT bash scripts/start-order/build-preview.sh MODE
# The result is $CARGO_TARGET_DIR/a61.tar; `link.py verify` checks the unpacked folder. Nothing here is a release step.
set -euo pipefail

if [ "${A61_WRAPS_RUSTC:-}" = 1 ]; then
    # cargo calls this script as RUSTC_WRAPPER: rustc and its arguments. Both builds get the same build time, and only
    # the program's own link goes through link.py.
    rustc=$1; shift
    [ -z "${POCKETUI_BUILD_UNIX:-}" ] || export POCKETUI_BUILD_UNIX=$A61_BUILD_UNIX
    ours=1
    for part in "--crate-name pocket_ui" "--crate-type bin" "--target aarch64-unknown-linux-gnu"; do
        case " $* " in *" $part "*) ;; *) ours=0 ;; esac
    done
    [ $ours = 0 ] || set -- "$@" -C linker="$A61_OUT/a61-cc"
    exec env -u A61_WRAPS_RUSTC "$rustc" "$@"
fi

mode=${1:-}
case $mode in profile|compare) ;; *) echo "usage: build-preview.sh profile|compare" >&2; exit 64 ;; esac
here=$(cd "$(dirname "$0")" && pwd -P)
cd "$here/../.."
: "${CARGO_TARGET_DIR:?set by tools/air-build.sh}"
export REMAP_ROOT=$PWD
. scripts/release-rustflags.sh
case ${RUSTFLAGS:-} in *relr*|*relative-relocs*) echo "build-preview: RELR is not for this build" >&2; exit 1 ;; esac

out=$CARGO_TARGET_DIR/a61
mark=$out/.a61-preview-work             # only a folder this script made is ever deleted
if [ -L "$out" ] || { [ -e "$out" ] && [ ! -f "$mark" ]; }; then
    echo "build-preview: $out was not made by this script (no .a61-preview-work in it), it is left alone" >&2; exit 1
fi
rm -rf -- "$out" "$CARGO_TARGET_DIR/a61.tar"
mkdir -p "$CARGO_TARGET_DIR"
mkdir "$out"
: >"$mark"
python=$(command -v python3)
"$python" -c 'import sys; sys.exit(sys.version_info < (3, 9))' || { echo "build-preview: Python 3.9 or newer is needed" >&2; exit 1; }
cat >"$out/a61-cc" <<CC
#!/bin/sh
exec "$python" "$here/link.py" link --mode $mode --variant brick --glibc 2.33 --out "$out/result" \\
    --list "$here/brick.txt" --original "\${CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER:?no original linker}" -- "\$@"
CC
chmod 755 "$out/a61-cc"

export A61_OUT=$out A61_WRAPS_RUSTC=1 RUSTC_WRAPPER=$here/build-preview.sh
export A61_BUILD_UNIX=${A61_BUILD_UNIX:-1798447039}     # one time for both builds: build.rs takes the clock's
export ZIG_GLOBAL_CACHE_DIR=${A61_ZIG_CACHE:-$out/zig}
export CARGO_PROFILE_RELEASE_STRIP=none
touch build.rs src/lib.rs src/main.rs                   # a program that is still fresh would not be linked again
cargo zigbuild --locked --release --features brick --target aarch64-unknown-linux-gnu.2.33 --bin pocket-ui

[ -s "$out/result/report.json" ] || { echo "build-preview: the link did not go through link.py" >&2; exit 1; }
order=off; [ "$mode" = profile ] || order=on
"$python" "$here/link.py" verify "$out/result" --order $order --variant brick --glibc 2.33 --list "$here/brick.txt"
cmp "$out/result/base.elf" "$CARGO_TARGET_DIR/aarch64-unknown-linux-gnu/release/pocket-ui"
tar -C "$out" -cf "$CARGO_TARGET_DIR/a61.tar.new" result
mv "$CARGO_TARGET_DIR/a61.tar.new" "$CARGO_TARGET_DIR/a61.tar"
rm -rf -- "$out"
