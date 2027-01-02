#!/bin/sh
# One supervised lane; all children inherit the caller's process group and CPU affinity.
set -u
lane=$1 name=$2 RCD=$3
unset POCKETUI_SNAPSHOT_CACHE_DIR GATE_SHARD GATE_NEXTEST_PART GATE_RUNNER
# scripts/test-release-fast.sh runs only where it exists: the gate's own fixture trees (scripts/test-gate-paths.sh) count the suites they stub.
L=/tmp/gate-launcher-$name.log V=/tmp/gate-verify-$name.log C=/tmp/gate-licences-$name.log
P=/tmp/gate-package-$name.log Q=/tmp/gate-grub-$name.log G=/tmp/gate-image-grub-$name.log F=/tmp/gate-fat-hook-$name.log
B=/tmp/gate-brick-card-$name.log PP=/tmp/gate-paperplane-$name.log
date +%s >"$RCD/$lane.start"
case $lane in
 launcher)
    sh deploy/test-run-pocket-ui.sh >"$L" 2>&1; echo $? >"$RCD/l"
    ;;
 small)
    { sh scripts/test-verify-device.sh && python3 scripts/test-device-portability.py && python3 scripts/test-device-transfer.py && python3 -I scripts/android/test-release-check.py && python3 -I scripts/test-package-complete.py && { [ ! -f scripts/test-release-fast.sh ] || bash scripts/test-release-fast.sh; } && { [ ! -f scripts/test-release-routes.py ] || python3 -I scripts/test-release-routes.py; }; } >"$V" 2>&1; echo $? >"$RCD/v"
    bash scripts/test-check-core-licences.sh >"$C" 2>&1; echo $? >"$RCD/c"
    sh deploy/package/test-package.sh >"$P" 2>&1; echo $? >"$RCD/p"
    sh deploy/test-grub-quiet.sh >"$Q" 2>&1; echo $? >"$RCD/q"
    { sh scripts/image/test-grub-checks.sh && sh scripts/image/test-bios-checks.sh && sh scripts/test-check-release-tree.sh && sh scripts/image/test-rocknix-source.sh && sh scripts/image/test-h700-pins.sh && sh scripts/image/test-storage-budget.sh && python3 -I scripts/image/test-receipts.py && { [ ! -f scripts/test-image-storage-once.sh ] || sh scripts/test-image-storage-once.sh; }; } >"$G" 2>&1; echo $? >"$RCD/g"
    { sh deploy/fat/test-hook.sh && sh deploy/image/test-mount-storage.sh && bash scripts/image/test-first-boot-sim.sh && sh deploy/darkos/test-make-port.sh; } >"$F" 2>&1; echo $? >"$RCD/f"
    # The Brick card's whole suite (its start and boot scripts: recovery after a power cut, restarts, rollback, power,
    # licences; about 20 minutes): the nightly run and the release check (GATE_FULL=1). The merge gate runs its slider
    # part through the Brick stage. Where the tree has no such suite (the gate's own fixture trees) nothing runs.
    if [ -n "${GATE_FULL:-}" ] && [ -f scripts/test-brick-card.sh ]; then
        bash scripts/test-brick-card.sh >"$B" 2>&1; echo $? >"$RCD/b"
    else
        echo 0 >"$RCD/b"
    fi
    if [ "${GATE_RUN_PAPERPLANE:-0}" = 1 ]; then
        if [ -f scripts/test-paperplane.py ] && [ -f scripts/gate-select.py ]; then
            python3 -I scripts/gate-select.py "$(pwd)" --run-paperplane >"$PP" 2>&1; echo $? >"$RCD/pp"
        else
            echo "gate-paperplane: required suite missing (scripts/test-paperplane.py or scripts/gate-select.py)" >"$PP"
            echo 1 >"$RCD/pp"
        fi
    else
        echo 0 >"$RCD/pp"
    fi
    ;;
 *) echo "gate: unknown shell lane $lane" >&2; exit 2 ;;
esac
date +%s >"$RCD/$lane.end"
