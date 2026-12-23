#!/bin/sh
# Shared compile-first stage for the merge gate and the queue client's precheck.
# No linking, packaging or test execution. The caller owns its heavy/target slot.
set -eu
cd "${1:-$(dirname "$0")/..}"
profile=${GATE_PROFILE:-gate}
case $profile in release) pflag=--release ;; *) pflag="--profile $profile" ;; esac
start=$(date +%s)
stage=linux
cc_tmp= brick_pid= plat_pid=
cleanup_cc() {
    rc=$?
    [ -z "$brick_pid" ] || kill "$brick_pid" 2>/dev/null || true
    [ -z "$plat_pid" ] || kill "$plat_pid" 2>/dev/null || true
    [ -z "$cc_tmp" ] || rm -rf "$cc_tmp"
    [ "$rc" -eq 0 ] || echo "compile-first: $stage FAILED ($(( $(date +%s) - start )) s)"
}
trap cleanup_cc EXIT
trap 'exit 143' INT TERM HUP
# The build script fresh by content, not by file time (a shared target, rsynced file times: scripts/build-scripts-fresh.py
# runs each cargo under its lock).
fresh() { if [ -f scripts/build-scripts-fresh.py ]; then python3 -I scripts/build-scripts-fresh.py "${CARGO_TARGET_DIR:-$PWD/target}" . -- "$@"; else "$@"; fi; }
echo 'compile-first: linux --all-targets (including examples)'
fresh cargo check $pflag --locked --all-targets
has_brick=0
if grep -Eq '^[[:space:]]*brick[[:space:]]*=' Cargo.toml; then has_brick=1; fi
# Check only configurations this tree still ships. A branch may remove a
# platform (and its check-platforms argument) while another train is in flight.
parts=
if [ -f android/player/Cargo.toml ]; then parts=android; fi
has_platforms=0
if [ -n "$parts" ] && [ -f scripts/check-platforms.sh ]; then has_platforms=1; fi
compile_mem_ok=1
if [ -r /proc/meminfo ]; then
    cmem_kb=$(awk '/^MemTotal:/ { print $2; exit }' /proc/meminfo 2>/dev/null)
    case $cmem_kb in ''|*[!0-9]*) ;; *) [ "$cmem_kb" -ge 12582912 ] || compile_mem_ok=0 ;; esac
fi
default_tdir=${CARGO_TARGET_DIR:-$PWD/target}
android_tdir=${GATE_ANDROID_TARGET_DIR:-}
if [ -z "$android_tdir" ] && [ -n "${CARGO_TARGET_DIR:-}" ]; then
    android_tdir="${CARGO_TARGET_DIR}-android"
fi
compile_parallel=0
if [ "$has_brick" -eq 1 ] && [ "$has_platforms" -eq 1 ]; then
    case ${GATE_COMPILE_PARALLEL:-auto} in
        0) compile_parallel=0 ;;
        1) [ -n "$android_tdir" ] && [ "$android_tdir" != "$default_tdir" ] && compile_parallel=1 ;;
        *) [ "$compile_mem_ok" -eq 1 ] && [ -n "$android_tdir" ] && [ "$android_tdir" != "$default_tdir" ] && compile_parallel=1 ;;
    esac
fi
if [ "$compile_parallel" -eq 1 ]; then
    cc_tmp=$(mktemp -d "${TMPDIR:-/tmp}/compile-first.XXXXXX")
    brick_log=$cc_tmp/brick.log
    plat_log=$cc_tmp/platforms.log
    stage=brick
    echo 'compile-first: brick --all-targets (parallel with platforms)'
    (
        fresh cargo check $pflag --locked --all-targets --features brick
    ) >"$brick_log" 2>&1 &
    brick_pid=$!
    (
        GATE_ANDROID_TARGET_DIR="$android_tdir" sh scripts/check-platforms.sh $parts
    ) >"$plat_log" 2>&1 &
    plat_pid=$!
    brick_rc=0 plat_rc=0
    wait "$brick_pid" || brick_rc=$?
    brick_pid=
    wait "$plat_pid" || plat_rc=$?
    plat_pid=
    cat "$brick_log"
    cat "$plat_log"
    rm -rf "$cc_tmp"
    cc_tmp=
    if [ "$brick_rc" -ne 0 ]; then
        stage=brick
        exit "$brick_rc"
    fi
    if [ "$plat_rc" -ne 0 ]; then
        stage=platforms
        exit "$plat_rc"
    fi
else
    if [ "$has_brick" -eq 1 ]; then
        stage=brick
        echo 'compile-first: brick --all-targets'
        fresh cargo check $pflag --locked --all-targets --features brick
    fi
    if [ "$has_platforms" -eq 1 ]; then
        stage=platforms
        sh scripts/check-platforms.sh $parts
    fi
fi
echo "compile-first: ok ($(( $(date +%s) - start )) s)"
