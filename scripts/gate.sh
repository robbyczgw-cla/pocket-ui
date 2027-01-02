#!/bin/sh
# Merge gate, two tiers (docs/dev/merge-gate.md "Merge gate"). Default: the fast tier (target 8-10 min on the train host) - every
# program compiles, unit tests, doctests, the integration suites except the slow layout matrices and the time budgets, plus what
# the change touches (scripts/gate-parts.py), the layout matrices as their sample (POCKETUI_TEST_QUICK). GATE_FULL=1 (nightly on
# main, scripts/release-check.sh): the tests at release level with their whole matrices (exit code, not grep), the time budgets
# alone, the serial timing tier, the Brick corpus and UI walk and the German/Spanish matrix,
# then the launcher tests, the verify-device test, the
# core-licence check's test, the install package's test and the quiet start script's test.
# Usage: scripts/gate.sh [--quick] [worktree]      (default: the repository this script is in)
#   GATE: ok (N passed)  exit 0     everything passed
#   GATE: ... FAILED     exit 1     the line says which part; the log is named in it
#   exit 2                          the worktree does not exist
# First step, both tiers (about 5 s): scripts/check-leaks.sh, the private-data scan of the export, on the tracked tree. A new
# leak (owner name, home path, host name, MAC or private address) fails here with the file:line list, before the long build.
# The shared compile-first stage then checks Linux all-targets, Brick and Android before any tests.
# Logs: /tmp/gate-test-<worktree>.log, /tmp/gate-launcher-<worktree>.log and /tmp/gate-verify-<worktree>.log (one set per worktree, so gates that run at
# the same time don't overwrite each other's), copied to /tmp/gate-test.log, /tmp/gate-launcher.log and
# /tmp/gate-verify.log at the end.
#
# What is different from a plain `cargo test --release` (docs/dev/merge-gate.md, "Merge gate"):
#  - the tests are built with [profile.gate] in Cargo.toml: release's optimisation level and checks (opt-level 3, no
#    debug assertions, no overflow checks), but no LTO, 16 codegen units and incremental compilation. Nothing that
#    ships is built with it: the app and the release builds keep [profile.release].
#  - the shell tests (launcher test in one lane, the small ones in another) run beside cargo on hosts with 8+ cores
#    after compilation, on separate SMT groups of an exclusive train host. Timing starts after all lanes join. They never retry a red verdict.
#  - paths changed against the merge base with main (GATE_BASE=<ref>; a remote gate: the list comes from tools/remote-gate.sh)
#    select a short gate only for strictly allowlisted, unembedded documents (scripts/gate-select.py).
#    Source, scripts, runtime assets/translations/manual, Cargo, unknown and mixed changes run every tier.
#    No list, or GATE_FULL=1:
#    everything runs. GATE_LEAKS_DONE=1 (set by remote-gate.sh, which scans where .git is; the remote host has no .git) skips the scan.
#  - GATE_PROFILE=release runs the tests with the production profile (thin LTO, one codegen unit, panic=abort for the
#    binaries): slow, use it when you changed [profile.*] or want the production binaries under test.
export PATH=$HOME/.cargo/bin:$HOME/opt/zig:$PATH
quick=0
if [ "${1:-}" = --quick ]; then quick=1; shift; fi
case ${1:-} in --*) echo "usage: scripts/gate.sh [--quick] [worktree]" >&2; exit 2 ;; esac
dir=${1:-$(cd "$(dirname "$0")/.." && pwd)}
cd "$dir" || exit 2
# GATE_SHARD: all (default), or disjoint parts of the same gate across hosts:
#   main  = full gate without the Brick stage (unpartitioned, GATE_FULL=1)
#   main1 = primary partitioned full-gate shard (compile-first, cheap checks, nextest --partition count:1/N,
#           doctests, shells, JVM companion, i18n snapshots, serial timing; default 1/2, GATE_FULL=1)
#   main2..mainN = worker full-gate nextest partition count:K/N only (default 2/2 for main2, GATE_FULL=1)
#   brick = only the Brick stage (GATE_FULL=1)
#   fast1 = primary partitioned merge-gate shard (full fast/merge tier incl. Brick when selected,
#           nextest --partition count:1/N; default 1/2, GATE_FULL unset; GATE_SKIP_BRICK=1 delegates Brick to fast-brick)
#   fast2..fastN = worker merge-gate nextest partition count:K/N only (exact same diff-based target
#           and filter selection as fast1; default 2/2 for fast2, GATE_FULL unset)
#   fast-brick = diff-selected merge-gate Brick stage only (GATE_FULL unset, no GATE_NEXTEST_PART)
# GATE_TEST_HALVES=1 (fast1 with 1/2 and fast2 with 2/2 only, set by the merge queue's two-host run): each host builds only
#   the tests it runs, divided by scripts/gate-halves.py instead of nextest --partition.
# GATE_NEXTEST_PART (optional I/N, 1 <= I <= N, N >= 2) overrides the partition for main1..mainN and fast1..fastN.
# GATE_FAIL_FAST=1 (merge gate only, ignored when GATE_FULL=1): pass --fail-fast to nextest and stop
# parallel lanes early on test failure instead of running the rest of the suite. Default: --no-fail-fast.
shard=${GATE_SHARD:-all}
nextest_part=${GATE_NEXTEST_PART:-}
is_worker_shard=0
nextest_ff=--no-fail-fast
case ${GATE_FAIL_FAST:-0} in
    0|'') ;;
    1) [ -n "${GATE_FULL:-}" ] || nextest_ff=--fail-fast ;;
    *) echo "GATE: unknown GATE_FAIL_FAST=${GATE_FAIL_FAST} (use 0 or 1)"; exit 2 ;;
esac
case $shard in
    all)
        [ -z "$nextest_part" ] || { echo "GATE: GATE_NEXTEST_PART requires GATE_SHARD=main1/main2..mainN or fast1/fast2..fastN, not all"; exit 2; } ;;
    brick)
        [ -n "${GATE_FULL:-}" ] || { echo "GATE: GATE_SHARD=$shard needs GATE_FULL=1 (shards split the full gate only)"; exit 2; }
        [ -z "$nextest_part" ] || { echo "GATE: GATE_NEXTEST_PART cannot be combined with GATE_SHARD=brick"; exit 2; } ;;
    fast-brick)
        [ -z "${GATE_FULL:-}" ] || { echo "GATE: GATE_SHARD=$shard is for the merge gate only (use GATE_SHARD=brick with GATE_FULL=1)"; exit 2; }
        [ -z "$nextest_part" ] || { echo "GATE: GATE_NEXTEST_PART cannot be combined with GATE_SHARD=fast-brick"; exit 2; } ;;
    main)
        [ -n "${GATE_FULL:-}" ] || { echo "GATE: GATE_SHARD=$shard needs GATE_FULL=1 (shards split the full gate only)"; exit 2; }
        [ -z "$nextest_part" ] || { echo "GATE: GATE_NEXTEST_PART requires GATE_SHARD=main1/main2..mainN, not main"; exit 2; } ;;
    main[1-9]|main[1-9][0-9]*|fast[1-9]|fast[1-9][0-9]*)
        case $shard in
            main*)
                [ -n "${GATE_FULL:-}" ] || { echo "GATE: GATE_SHARD=$shard needs GATE_FULL=1 (shards split the full gate only)"; exit 2; }
                shard_num=${shard#main} ;;
            fast*)
                [ -z "${GATE_FULL:-}" ] || { echo "GATE: GATE_SHARD=$shard is for the merge gate only (use main1..mainN with GATE_FULL=1)"; exit 2; }
                shard_num=${shard#fast} ;;
        esac
        if [ -z "$nextest_part" ]; then
            case $shard_num in
                1) nextest_part=1/2 ;;
                2) nextest_part=2/2 ;;
                *) echo "GATE: GATE_SHARD=$shard needs GATE_NEXTEST_PART=$shard_num/N (N >= $shard_num)"; exit 2 ;;
            esac
        fi
        case $nextest_part in
            *[!0-9/]*|""|/*|*/|*/*/*)
                echo "GATE: invalid GATE_NEXTEST_PART=$nextest_part (want I/N with 1 <= I <= N, N >= 2)"; exit 2 ;;
            */*)
                part_i=${nextest_part%/*} part_n=${nextest_part#*/}
                case $part_i:$part_n in
                    0*:*|*:0*) echo "GATE: invalid GATE_NEXTEST_PART=$nextest_part (indices start at 1)"; exit 2 ;;
                esac
                if [ "$part_n" -lt 2 ] || [ "$part_i" -lt 1 ] || [ "$part_i" -gt "$part_n" ]; then
                    echo "GATE: invalid GATE_NEXTEST_PART=$nextest_part (want 1 <= I <= N, N >= 2)"; exit 2
                fi
                if [ "$part_i" -ne "$shard_num" ]; then
                    echo "GATE: GATE_SHARD=$shard does not match GATE_NEXTEST_PART=$nextest_part"; exit 2
                fi ;;
            *)
                echo "GATE: invalid GATE_NEXTEST_PART=$nextest_part (want I/N with 1 <= I <= N, N >= 2)"; exit 2 ;;
        esac
        [ "$shard_num" -eq 1 ] || is_worker_shard=1 ;;
    *) echo "GATE: unknown GATE_SHARD=$shard (use all, main, main1..mainN, fast1..fastN, fast-brick or brick)"; exit 2 ;;
esac
skip_brick=0
case ${GATE_SKIP_BRICK:-0} in
    0|'') ;;
    1)
        if [ "$shard" != fast1 ] || [ -n "${GATE_FULL:-}" ]; then
            echo "GATE: GATE_SKIP_BRICK=1 is only permitted with GATE_SHARD=fast1 in non-full merge gates"
            exit 2
        fi
        skip_brick=1 ;;
    *) echo "GATE: unknown GATE_SKIP_BRICK=${GATE_SKIP_BRICK} (use 0 or 1)"; exit 2 ;;
esac
if [ -n "$nextest_part" ]; then
    case ${GATE_RUNNER:-auto} in
        auto|nextest) ;;
        cargo) echo "GATE: shard $shard (partition count:$nextest_part) requires cargo nextest (GATE_RUNNER=cargo refused)"; exit 2 ;;
        *) echo "GATE: unknown GATE_RUNNER (use auto, cargo or nextest)"; exit 2 ;;
    esac
    if ! cargo nextest --version >/dev/null 2>&1 || [ ! -f .config/nextest.toml ]; then
        echo "GATE: shard $shard (partition count:$nextest_part) requires cargo nextest and .config/nextest.toml"; exit 2
    fi
fi
halves= halves_on=0
if [ "${GATE_TEST_HALVES:-0}" = 1 ] && [ -z "${GATE_FULL:-}" ] && [ -f scripts/gate-halves.py ]; then
    case $shard:$nextest_part in fast1:1/2) halves=1 ;; fast2:2/2) halves=2 ;; esac
fi
# The runner guarantees one train per host only when EXCLUSIVE is set. CPU caps
# apply to every tier, including quick/docs; parallel lanes use whole SMT groups.
allocation=$(python3 scripts/gate-cpus.py) || exit 1
eval "$allocation"
if [ "${GATE_CPUSET+x}" = x ]; then
    taskset -pc "$gate_allowed" $$ >/dev/null || { echo "GATE: cannot enforce CPU cap"; exit 1; }
fi
# This run's own TMPDIR, removed when the gate ends (scripts/run-tmp.sh): a test that leaves folders behind can't fill /tmp
# across runs (14.11.: 8,700 leftovers, "Disk quota exceeded" in a train). Under 2 GB free it cleans old run folders first.
[ ! -f scripts/run-tmp.sh ] || { . scripts/run-tmp.sh; run_tmp_begin gate; }
# Refresh source and embedded inputs after rsync, while the remote caller holds the shared target slot lock.
# GATE_SOURCES_STAMPED=1 (tools/remote-gate.sh): its rsync --checksum --no-times already stamped exactly the files whose
# content differs, so cargo sees every changed file as new and every other one as built. Touching them all too would
# recompile the library and every test program for a change that only touched one test or one asset.
if [ -z "${GATE_SOURCES_STAMPED:-}" ]; then
    for input in src tests examples assets; do [ ! -d "$input" ] || find "$input" -type f -exec touch {} + || exit 1; done
fi
name=$(basename "$(pwd)")
[ "$shard" = all ] || name="$name-$shard"
T=/tmp/gate-test-$name.log L=/tmp/gate-launcher-$name.log V=/tmp/gate-verify-$name.log C=/tmp/gate-licences-$name.log
P=/tmp/gate-package-$name.log Q=/tmp/gate-grub-$name.log G=/tmp/gate-image-grub-$name.log F=/tmp/gate-fat-hook-$name.log
if [ "$quick" -eq 1 ]; then profile=${GATE_PROFILE:-quick}; else profile=${GATE_PROFILE:-gate}; fi
case $profile in release) pflag=--release ;; *) pflag="--profile $profile" ;; esac

# Keep shared builders responsive, even when the caller forgot the environment.
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
# Don't double the priority adjustment when the caller already used `nice -n 10`.
current_nice=$(ps -o nice= -p $$ 2>/dev/null | tr -d ' ')
case $current_nice in ''|*[!0-9-]*) current_nice=0 ;; esac
nice_increment=$((10 - current_nice))
[ "$nice_increment" -ge 0 ] || nice_increment=0

# Shared helpers used by both main/main1 and worker nextest shards so filters and reporting stay identical.
apply_host_budgets() {
    budget_tests= budget_suites=
    if [ -f scripts/host-budgets.txt ]; then
        budget_tests=$(sed -n 's/^test [^ ]* \([^ ]*\)$/\1/p' scripts/host-budgets.txt | tr '\n' ' ')
        budget_suites=$(sed -n 's/^suite \([^ ]*\)$/\1/p' scripts/host-budgets.txt | tr '\n' ' ')
        [ -z "$budget_tests$budget_suites" ] || echo "gate: host timing budgets are warnings (scripts/host-budgets.sh, nightly): $(echo $budget_tests $budget_suites | wc -w) tests and suites left out"
        flaky_skip="$flaky_skip $budget_tests"
        # The budget suites leave the named programs; GATE_FULL=1 runs every program: name them, without the budget suites.
        for suite in $budget_suites; do rust_targets=$(printf '%s\n' " $rust_targets " | sed "s/ --test $suite / /; s/^ *//; s/ *\$//"); done
        if [ -z "$rust_targets" ] && [ -n "$budget_suites" ] && [ "$docs_only" -eq 0 ]; then
            rust_targets="--lib --bins"
            for suite in tests/*.rs; do
                [ -f "$suite" ] || continue
                suite=$(basename "$suite" .rs)
                case " $budget_suites " in *" $suite "*) ;; *) rust_targets="$rust_targets --test $suite" ;; esac
            done
        fi
    fi
}

# From here on cargo compiles this half's library tests under a name of their own.
halves_start() {
    RUSTC_WORKSPACE_WRAPPER=$(python3 -I scripts/gate-halves.py wrapper "$halves") || { echo "GATE: cannot divide the tests"; exit 1; }
    export RUSTC_WORKSPACE_WRAPPER
    halves_last=$(dirname "$(dirname "$RUSTC_WORKSPACE_WRAPPER")")/last
    rm -f "$halves_last"
    halves_on=1
}
halves_targets() {
    halves_id=$(python3 -I scripts/gate-halves.py id $rust_targets) &&
        rust_targets=$(python3 -I scripts/gate-halves.py targets "$halves" $rust_targets) || { echo "GATE: cannot divide the tests"; exit 1; }
}
# Right after the runner, before another run replaces its junit.xml: the names of the tests that ran, for the comparison of
# both hosts (the merge queue), and what the library's tests cost.
halves_report() {
    [ "$halves_on" -eq 1 ] && [ "$trc" -eq 0 ] || return 0
    halves_junit=$1
    [ -f "$halves_junit" ] || halves_junit=$2
    halves_ran=$(python3 -I scripts/gate-halves.py names "$halves_junit") || { echo "GATE: list of the tests that ran FAILED"; exit 1; }
    printf '%s\n' "$halves_ran" | sed 's/^/gate-ran: /'
    echo "gate: test half $halves of 2: division $halves_id; library tests $(cat "$halves_last" 2>/dev/null || echo "not compiled again")"
}

print_nextest_slowest() {
    nextest_junit=
    if [ -f "$1" ]; then nextest_junit=$1
    elif [ -f "$2" ]; then nextest_junit=$2; fi
    if [ -n "$nextest_junit" ]; then
        python3 -I - "$nextest_junit" <<'SLOWEST' || true
import sys
import xml.etree.ElementTree as ET

try:
    root = ET.parse(sys.argv[1]).getroot()
except Exception:
    sys.exit(0)

cases = []
for suite in root.iter("testsuite"):
    sname = suite.attrib.get("name", "")
    for tc in suite.findall("testcase"):
        name = tc.attrib.get("name", "")
        cls = tc.attrib.get("classname", "") or sname
        label = f"{cls} {name}".strip() if cls else name
        try:
            dur = float(tc.attrib.get("time", "0"))
        except ValueError:
            dur = 0.0
        cases.append((dur, label))

if not cases:
    sys.exit(0)

cases.sort(key=lambda item: (-item[0], item[1]))
top = cases[:20]
total_s = sum(d for d, _ in cases)
print(f"gate: slowest {len(top)} nextest tests (of {len(cases)}, {total_s:.1f}s sum):")
for rank, (dur, label) in enumerate(top, 1):
    print(f"gate:   {rank:2d}. {dur:7.2f}s  {label}")
SLOWEST
    fi
}

# Gate tools always stay on the full tier with their self-tests, and lane selection uses the trusted base copy
# (origin/main when present) so a change to the selector can never approve itself.
GATE_TOOLS='^scripts/(gate[^/]*|test-gate[^/]*|preflight\.sh|test-preflight\.sh|run-tmp\.sh|test-run-tmp\.sh|check-compile\.sh|check-platforms\.sh|check-leaks\.sh|quick-tests\.py|test-timing\.sh|full-suite[^/]*|test-full-suite[^/]*|source-guards\.py)$|^\.config/'
trusted_base_ref() {
    if git rev-parse --verify -q origin/main >/dev/null 2>&1; then
        echo origin/main
    else
        echo "${1:-main}"
    fi
}
run_trusted_selector() {
    _rts_lbase=$1 _rts_paths=$2
    if printf '%s\n' "$_rts_paths" | grep -Eq "$GATE_TOOLS"; then
        echo full
        return 0
    fi
    _rts_tref=$(trusted_base_ref "$_rts_lbase")
    if git cat-file -e "$_rts_tref:scripts/gate-select.py" 2>/dev/null; then
        _rts_tmp=$(mktemp "${TMPDIR:-/tmp}/gate-select-base.XXXXXX.py") || { echo full; return 1; }
        git show "$_rts_tref:scripts/gate-select.py" >"$_rts_tmp" 2>/dev/null || { rm -f "$_rts_tmp"; echo full; return 1; }
        if grep -q -- '--base' "$_rts_tmp" 2>/dev/null; then
            _rts_out=$(printf '%s\n' "$_rts_paths" | python3 -I "$_rts_tmp" "$(pwd)" --base "$_rts_lbase") || { rm -f "$_rts_tmp"; return 1; }
        else
            _rts_out=$(printf '%s\n' "$_rts_paths" | python3 -I "$_rts_tmp" "$(pwd)") || { rm -f "$_rts_tmp"; return 1; }
        fi
        rm -f "$_rts_tmp"
        printf '%s\n' "$_rts_out"
        return 0
    fi
    if [ -e .git ]; then
        echo full
        return 0
    fi
    printf '%s\n' "$_rts_paths" | python3 -I scripts/gate-select.py "$(pwd)"
}
run_trusted_comments() {
    _rtc_lbase=$1 _rtc_paths=$2
    if printf '%s\n' "$_rtc_paths" | grep -Eq "$GATE_TOOLS"; then
        echo no
        return 0
    fi
    _rtc_tref=$(trusted_base_ref "$_rtc_lbase")
    if git cat-file -e "$_rtc_tref:scripts/gate-comments.py" 2>/dev/null; then
        _rtc_tmp=$(mktemp "${TMPDIR:-/tmp}/gate-comments-base.XXXXXX.py") || { echo no; return 0; }
        git show "$_rtc_tref:scripts/gate-comments.py" >"$_rtc_tmp" 2>/dev/null || { rm -f "$_rtc_tmp"; echo no; return 0; }
        _rtc_out=$(printf '%s\n' "$_rtc_paths" | python3 -I "$_rtc_tmp" "$(pwd)" "$_rtc_lbase" 2>/dev/null) || _rtc_out=no
        rm -f "$_rtc_tmp"
        printf '%s\n' "$_rtc_out"
        return 0
    fi
    if [ -e .git ]; then
        echo no
        return 0
    fi
    printf '%s\n' "$_rtc_paths" | python3 -I scripts/gate-comments.py "$(pwd)" "$_rtc_lbase" 2>/dev/null || echo no
}

# Worker nextest partition shard (GATE_SHARD=main2..mainN or fast2..fastN): runs only nextest
# --partition count:K/N with the exact same targets, filters, profile and host-budget exclusions as
# main1/fast1. Leaks, fast checks, compile-first, cheap checks, doctests, shells, JVM companion,
# i18n snapshots, Brick and serial timing run in main1/fast1 on the same commit.
if [ "$is_worker_shard" -eq 1 ]; then
    RCD=$(mktemp -d "${TMPDIR:-/tmp}/gate-rc.XXXXXX") || { echo "GATE: cannot create shard result directory"; exit 1; }
    export POCKETUI_SNAPSHOT_CACHE_DIR="$RCD/snapshots"
    trap 'rc=$?; rm -rf "$RCD"; if command -v run_tmp_end >/dev/null 2>&1; then run_tmp_end "$rc"; fi' EXIT
    trap 'exit 143' HUP INT TERM
    unset POCKETUI_TEST_QUICK POCKETUI_TEST_STATES POCKETUI_TEST_ALL_LANGS
    docs_only=0 comments_only=0 tier=full rust_targets= flaky_skip= android_skip= skip= nightly_tests= parts_ran=0 text_lane=0
    if [ -z "${GATE_FULL:-}" ]; then
        changed= base=
        if [ -f .gate-changed ]; then changed=$(cat .gate-changed)
        elif base=$(git merge-base "${GATE_BASE:-main}" HEAD 2>/dev/null); then
            changed=$( { git diff --no-renames --name-only "$base"; git ls-files -o --exclude-standard; } | sort -u )
        fi
        if [ -n "$changed" ] && [ -f scripts/gate-select.py ]; then
            mode=full
            if printf '%s\n' "$changed" | grep -Eq "$GATE_TOOLS"; then
                mode=full
            elif [ -f .gate-changed ]; then
                # Remote/split worker shard: fail closed unless .gate-select explicitly recorded a short/medium lane.
                if [ -f .gate-select ]; then
                    remote_mode=$(cat .gate-select 2>/dev/null)
                    lane_changed=$changed
                    [ ! -f .gate-lane-changed ] || lane_changed=$(cat .gate-lane-changed)
                    case $remote_mode in
                        docs|manual|scripts)
                            if ! printf '%s\n' "$lane_changed" | grep -Eq "$GATE_TOOLS"; then
                                local_mode=$(printf '%s\n' "$lane_changed" | python3 -I scripts/gate-select.py "$(pwd)") || exit 1
                                [ "$local_mode" != "$remote_mode" ] || mode=$remote_mode
                            fi ;;
                    esac
                fi
            else
                lbase=${GATE_LANE_BASE:-${GATE_BASE:-main}}
                if lmb=$(git merge-base "$lbase" HEAD 2>/dev/null); then
                    lane_changed=$( { git diff --no-renames --name-only "$lmb"; git ls-files -o --exclude-standard; } 2>/dev/null | sort -u )
                    mode=$(run_trusted_selector "$lbase" "$lane_changed") || exit 1
                fi
            fi
            case $mode in docs|manual|scripts) docs_only=1 ;; esac
        fi
        if [ "$docs_only" -eq 0 ] && [ -n "$changed" ] && [ -f scripts/gate-comments.py ]; then
            if printf '%s\n' "$changed" | grep -Eq "$GATE_TOOLS"; then lane=no
            elif [ -f .gate-changed ]; then lane=$(cat .gate-lane 2>/dev/null)
            else
                lbase=${GATE_LANE_BASE:-${GATE_BASE:-main}}
                lane_changed=$( { git diff --no-renames --name-only "$(git merge-base "$lbase" HEAD)"; git ls-files -o --exclude-standard; } 2>/dev/null | sort -u )
                lane=$(run_trusted_comments "$lbase" "$lane_changed") || lane=
            fi
            [ "$lane" != comments ] || comments_only=1
        fi
        if [ "$docs_only" -eq 1 ] || [ "$comments_only" -eq 1 ]; then
            rm -rf "$RCD"
            echo "gate: tier fast; shard $shard; nextest partition count:$nextest_part (skipped: docs/comment-only)"
            echo "GATE: ok (0 passed)"
            exit 0
        fi
        if [ -n "$changed" ] && [ -f scripts/gate-parts.py ]; then
            i18n_keys=
            if printf '%s\n' "$changed" | grep -Eq '^assets/i18n/(de|es|pt|fr|it)\.tsv$'; then
                if [ -f .gate-i18n-changed ]; then i18n_keys=$(pwd)/.gate-i18n-changed
                elif [ -n "${base:-}" ]; then
                    i18n_keys=$(mktemp "${TMPDIR:-/tmp}/gate-i18n-keys.XXXXXX") || exit 1
                    git diff -U0 "$base" -- assets/i18n/de.tsv assets/i18n/es.tsv assets/i18n/pt.tsv assets/i18n/fr.tsv assets/i18n/it.tsv | sed -n '/^+++/d; /^---/d; s/^[-+]\([^#\t][^\t]*\)\t.*/\1/p' | sort -u >"$i18n_keys"
                fi
            fi
            selection=$(printf '%s\n' "$changed" | GATE_I18N_KEYS="$i18n_keys" python3 scripts/gate-parts.py "$(pwd)") || exit 1
            eval "$selection"
            parts_ran=1
            case $i18n_keys in ''|"$(pwd)"/.gate-i18n-changed) ;; *) rm -f "$i18n_keys" ;; esac
        fi
        if [ -n "$changed" ]; then
            if [ -f .gate-states ]; then new_states=$(cat .gate-states)
            elif [ -n "${base:-}" ] && [ -f scripts/quick-tests.py ]; then new_states=$(python3 scripts/quick-tests.py --states "$base" 2>/dev/null) || new_states=
            else new_states=; fi
            export POCKETUI_TEST_QUICK=1 POCKETUI_TEST_STATES="$new_states"
            [ "$text_lane" -ne 1 ] || export POCKETUI_TEST_ALL_LANGS=1
        fi
        merge_full=0
        [ "$tier" != full ] || [ "$parts_ran" -eq 0 ] || merge_full=1
        if [ "$tier" = fast ] || [ "$merge_full" -eq 1 ]; then
            rust_targets="--lib --bins"
            for suite in tests/*.rs; do
                [ -f "$suite" ] || continue
                suite=$(basename "$suite" .rs)
                case " $skip " in *" $suite "*) ;; *) rust_targets="$rust_targets --test $suite" ;; esac
            done
            if [ -n "$halves" ]; then halves_start; halves_targets; fi
        fi
        flaky_skip=${GATE_SKIP_TESTS:-}
        flaky_skip="$flaky_skip${nightly_tests:+ $nightly_tests}"
    fi
    apply_host_budgets
    nthreads=$gate_cores; [ "$nthreads" -le 8 ] || nthreads=8
    nt=${GATE_TEST_THREADS:-${NEXTEST_TEST_THREADS:-$nthreads}}
    export NEXTEST_TEST_THREADS=$nt
    nextest_filter=
    for skipped in $android_skip; do nextest_filter="${nextest_filter:+$nextest_filter | }test(~${skipped}::)"; done
    for skipped in $flaky_skip; do nextest_filter="${nextest_filter:+$nextest_filter | }test(=${skipped})"; done
    set --
    [ "$halves_on" -eq 1 ] || set -- --partition "count:$nextest_part"
    if [ -n "$nextest_filter" ]; then set -- "$@" -E "not ($nextest_filter)"; fi
    nextest_junit_ws="$PWD/target/nextest/default/junit.xml"
    nextest_junit_td="${CARGO_TARGET_DIR:-$PWD/target}/nextest/default/junit.xml"
    rm -f "$nextest_junit_ws" "$nextest_junit_td"
    runner_started=$(date +%s)
    trc=0
    if [ "$halves_on" -eq 1 ]; then
        # Alone first: the library's tests need the memory the suites' compilers would take beside them.
        nice -n "$nice_increment" cargo test $pflag --no-run --lib >"$T" 2>&1 || trc=$?
        # The queue tells a host out of memory from a broken test by this word; cargo itself killed leaves none.
        [ "$trc" -ne 137 ] || echo "gate: compiler stopped from outside (signal: 9, SIGKILL)"
    fi
    if [ "$trc" -eq 0 ]; then
        # shellcheck disable=SC2086
        nice -n "$nice_increment" cargo nextest run --cargo-profile "$profile" $rust_targets "$nextest_ff" "$@" \
            --status-level retry --final-status-level flaky >"$T" 2>&1
        trc=$?
    fi
    runner_done=$(date +%s)
    print_nextest_slowest "$nextest_junit_ws" "$nextest_junit_td"
    halves_report "$nextest_junit_ws" "$nextest_junit_td"
    if [ -f "$RCD/snapshots/stats.jsonl" ]; then
        cp "$RCD/snapshots/stats.jsonl" "/tmp/gate-snapshots-$name.jsonl" || true
        python3 - "$RCD/snapshots/stats.jsonl" <<'CACHE' || true
import json, sys
rows = [json.loads(line) for line in open(sys.argv[1])]
hits = sum(bool(row.get("hit")) for row in rows)
print(f"gate: shared snapshots {len(rows)} requests, {hits} reused, {len(rows)-hits} renderer starts")
CACHE
    fi
    rm -rf "$RCD"
    cp "$T" /tmp/gate-test.log
    flaky=$(grep -E '^ *FLAKY ' "$T" 2>/dev/null | sed 's/^ *FLAKY *[0-9]*\/[0-9]* *\[[^]]*\] *([^)]*) *//' | sort -u)
    if [ -n "$flaky" ]; then
        echo "gate: flaky (failed once, passed on the one retry): $(echo "$flaky" | wc -l)"
        echo "$flaky" | sed 's/^/gate:   flaky: /'
    fi
    echo "gate: tier $tier; shard $shard; nextest partition count:$nextest_part"
    echo "gate: shard $shard; profile $profile; nextest partition count:$nextest_part; runner $((runner_done - runner_started)) s"
    if [ "$trc" -ne 0 ]; then
        echo "GATE: tests FAILED ($T)"
        grep -E "FAILED|panicked|^error|^ *(TRY 2 )?FAIL " "$T" | head -10
        exit 1
    fi
    part_passed=$(sed -n 's/.*tests run: \([0-9][0-9]*\) passed.*/\1/p' "$T" | tail -1)
    case $part_passed in
        ''|*[!0-9]*|0) echo "GATE: tests FAILED (partition count:$nextest_part ran 0 tests; $T)"; exit 1 ;;
    esac
    echo "GATE: ok ($part_passed passed)"
    exit 0
fi

# Private-data scan and fast checks (fail-fast, before any compile): independent read-only checks run in parallel
# so the leak scan overlaps the Python audits. Skipped for GATE_SHARD=brick and GATE_SHARD=fast-brick (main/fast1 checks the same commit).
if [ "$shard" != brick ] && [ "$shard" != fast-brick ]; then
    leaks_pid= leaks_log=/tmp/gate-leaks-$name.log leaks_rc=0 leaks_start=$(date +%s) leaks_done=0
    if [ -f scripts/check-leaks.sh ] && [ -z "${GATE_LEAKS_DONE:-}" ]; then
        sh scripts/check-leaks.sh "$(pwd)" >"$leaks_log" 2>&1 &
        leaks_pid=$!
    fi
    # What did the branch change? Against the merge base with main (committed, uncommitted and new files). A remote gate has no .git:
    # tools/remote-gate.sh writes the list to .gate-changed there. Nothing known or an empty list: run everything.
    changed=
    if [ -f .gate-changed ]; then changed=$(cat .gate-changed)
    elif base=$(git merge-base "${GATE_BASE:-main}" HEAD 2>/dev/null); then
        changed=$( { git diff --no-renames --name-only "$base"; git ls-files -o --exclude-standard; } | sort -u )
    fi
    # A tool's own self-test runs when the change touches the tool (25.11.2026, gate false reds): test-check-changelog.py went red
    # beside check-changelog.py for the same CHANGELOG line, and the gate's own fixtures ran in every train. GATE_FULL=1 (nightly,
    # release check) and an unknown change list run them all.  tool_changed ERE: the change list has a path matching ERE.
    tool_changed() { [ -n "${GATE_FULL:-}" ] || [ -z "$changed" ] || printf '%s\n' "$changed" | grep -Eq "$1"; }
    # Fast checks (19.11.2026, fail-fast): the script checks that turned the most trains red, before any build - seconds, not the
    # 20 minutes until the suites reach the same verdict. The translation audit (a painted string without a German line) and the
    # reader inventory (tests/data_sources.rs runs the same script later). Each only when the tree has it; all at once.
    # 20.11.2026: the CHANGELOG guard (scripts/check-changelog.py): the queue's union merge had put copies of [Unreleased] lines
    # back under the published [0.5.1] with a green gate. Here it checks the train's tree after that merge; --no-vetoed keeps
    # its verdict the same on every gate host (the vetoed list is the maintainer's, the queue client checks it before queueing).
    fast_started=$(date +%s) fast_pids= fast_names=
    for fast_check in i18n-extract.py reader-inventory.py check-changelog.py systems-gen.py devices-gen.py game-profiles-gen.py test-check-changelog.py test-reader-inventory.py \
        test-i18n-extract.py kern-walk.py curator-audit.py test-curator-data.py test-build-curatordb.py; do
        [ -f "scripts/$fast_check" ] || continue
        case $fast_check in
        # The Kern walker's own numbers on made-up pictures (no shell suite reads it; gate-parts.py NOT_SHELL).
        kern-walk.py) tool_changed '^scripts/kern-walk\.py$' && python3 -c 'import numpy' 2>/dev/null || continue ;;
        test-check-changelog.py) tool_changed '^scripts/(test-)?check-changelog\.py$|^scripts/changelog-published\.txt$' || continue ;;
        test-reader-inventory.py) tool_changed '^scripts/(test-)?reader-inventory\.py$' || continue ;;
        test-i18n-extract.py) tool_changed '^scripts/(test-)?i18n-extract\.py$' || continue ;;
        # The Lens data: its errors always (under a second), the builders' fixtures when a builder or the data changed.
        test-curator-data.py|test-build-curatordb.py) tool_changed '^scripts/(test-)?(curator[-_](audit|data)|build-(curatordb|gamedb))\.py$|^assets/(curatordb|gamedb)\.bin$|^assets/data/curator-' || continue ;;
        esac
        case $fast_check in i18n-extract.py|systems-gen.py|devices-gen.py|game-profiles-gen.py|curator-audit.py) fast_args=--check ;; check-changelog.py) fast_args=--no-vetoed ;; kern-walk.py) fast_args=--self-test ;; *) fast_args= ;; esac
        # shellcheck disable=SC2086
        python3 -I "scripts/$fast_check" $fast_args >"/tmp/gate-fast-$name.$fast_check.log" 2>&1 &
        fast_pids="$fast_pids $!" fast_names="$fast_names $fast_check"
    done
    if [ -n "$leaks_pid" ]; then
        wait "$leaks_pid" || leaks_rc=$?
        leaks_done=$(date +%s)
    fi
    fast_failed=
    set -- $fast_names
    for fast_pid in $fast_pids; do
        wait "$fast_pid" || fast_failed="$fast_failed $1"
        shift
    done
    if [ "$leaks_rc" -ne 0 ]; then
        echo "GATE: leak scan FAILED (scripts/check-leaks.sh; docs/dev/merge-gate.md \"Private-data scan\")"
        cat "$leaks_log"
        exit 1
    fi
    if [ -n "$leaks_pid" ]; then
        [ ! -s "$leaks_log" ] || cat "$leaks_log"
        echo "gate: leak scan ok ($((leaks_done - leaks_start)) s)"
    fi
    if [ -n "$fast_failed" ]; then
        for fast_check in $fast_failed; do
            echo "GATE: fast checks FAILED: scripts/$fast_check ($(( $(date +%s) - fast_started )) s; /tmp/gate-fast-$name.$fast_check.log)"
            tail -20 "/tmp/gate-fast-$name.$fast_check.log"
        done
        exit 1
    fi
    [ -z "$fast_names" ] || echo "gate: fast checks ok:$fast_names ($(( $(date +%s) - fast_started )) s)"
else
    changed= base=
    if [ "$shard" = fast-brick ]; then
        if [ -f .gate-changed ]; then changed=$(cat .gate-changed)
        elif base=$(git merge-base "${GATE_BASE:-main}" HEAD 2>/dev/null); then
            changed=$( { git diff --no-renames --name-only "$base"; git ls-files -o --exclude-standard; } | sort -u )
        fi
    fi
    tool_changed() { return 1; }
fi
if [ "$quick" -eq 1 ]; then
    T=/tmp/gate-quick-$name.log
    start=$(date +%s)
    # Full unit/doc-drift coverage. No snapshot matrix or wall-clock shell watchdogs here.
    nice -n "$nice_increment" cargo test $pflag --lib --bins -q >"$T" 2>&1 || {
        echo "QUICK: unit tests FAILED ($T)"; tail -20 "$T"; exit 1;
    }
    # All branch changes plus local edits; override the comparison base explicitly when needed.
    suites=$(python3 scripts/quick-tests.py "${GATE_BASE:-main}") || exit 1
    # The render matrices as their sample, as in the merge gate (GATE_FULL=1 runs them whole).
    if [ -n "$suites" ]; then
        extra_states=$(python3 scripts/quick-tests.py --states "${GATE_BASE:-main}") || exit 1
        POCKETUI_TEST_QUICK=1 POCKETUI_TEST_STATES="$extra_states" nice -n "$nice_increment" cargo test $pflag $suites -q >>"$T" 2>&1 || {
            echo "QUICK: integration tests FAILED ($T)"; tail -30 "$T"; exit 1;
        }
    fi
    shell_suites=$(python3 scripts/quick-tests.py --shell "${GATE_BASE:-main}") || exit 1
    for suite in $shell_suites; do
        case $suite in *licences*) interpreter=bash ;; *) interpreter=sh ;; esac
        nice -n "$nice_increment" "$interpreter" "$suite" >>"$T" 2>&1 || {
            echo "QUICK: $suite FAILED ($T)"; tail -20 "$T"; exit 1;
        }
    done
    echo "QUICK: ok ($(( $(date +%s) - start )) s; full merge gate still required)"
    exit 0
fi

start=$(date +%s)

# The short and medium paths are strict allowlists (scripts/gate-select.py):
#   docs     unembedded Markdown docs and translation audit notes (doc_checks:: + i18n::)
#   manual   embedded user guide pages under docs/user/ (doc_checks:: + document_check:: + manual:: + i18n::)
#   scripts  non-critical allowlisted scripts with dedicated suites and no Rust build
# Every unknown, critical, mixed-lane, non-content, embedded or Rust-read change retains the complete gate.
docs_only=0 manual_only=0 scripts_only=0 lane_changed= shell_tests=1 why_shell=full
if [ -n "$changed" ] && [ -z "${GATE_FULL:-}" ] && [ -f scripts/gate-select.py ]; then
    mode=full
    if printf '%s\n' "$changed" | grep -Eq "$GATE_TOOLS"; then
        mode=full
    elif [ -f .gate-changed ]; then
        if [ -f .gate-select ]; then
            remote_mode=$(cat .gate-select 2>/dev/null)
            if [ -f .gate-lane-changed ]; then lane_changed=$(cat .gate-lane-changed)
            else lane_changed=$changed; fi
            case $remote_mode in
                docs|manual|scripts)
                    if ! printf '%s\n' "$lane_changed" | grep -Eq "$GATE_TOOLS"; then
                        local_mode=$(printf '%s\n' "$lane_changed" | python3 -I scripts/gate-select.py "$(pwd)") || exit 1
                        [ "$local_mode" != "$remote_mode" ] || mode=$remote_mode
                    fi ;;
            esac
        elif [ "$shard" = all ]; then
            lane_changed=$changed
            mode=$(printf '%s\n' "$changed" | python3 -I scripts/gate-select.py "$(pwd)") || exit 1
        fi
    else
        lbase=${GATE_LANE_BASE:-${GATE_BASE:-main}}
        if lmb=$(git merge-base "$lbase" HEAD 2>/dev/null); then
            lane_changed=$( { git diff --no-renames --name-only "$lmb"; git ls-files -o --exclude-standard; } 2>/dev/null | sort -u )
            mode=$(run_trusted_selector "$lbase" "$lane_changed") || exit 1
        else
            lane_changed=$changed
            mode=$(printf '%s\n' "$changed" | python3 -I scripts/gate-select.py "$(pwd)") || exit 1
        fi
    fi
    case $mode in
        docs)    docs_only=1 ;;
        manual)  manual_only=1 ;;
        scripts) scripts_only=1 ;;
    esac
fi
if [ -n "${GATE_FULL:-}" ] || [ -z "$changed" ] || printf '%s\n' "$changed" | grep -Eq '^deploy/paperplane/frontend/|^scripts/test-paperplane\.py$'; then
    export GATE_RUN_PAPERPLANE=1
else
    export GATE_RUN_PAPERPLANE=0
fi
# The comment-only lane (13.11.): a change whose every file differs from main only in plain comments (Rust, shell, Python) and
# unembedded documents needs no suites - the compile stage, the cheap checks and the gate's own self-tests are the whole gate.
# scripts/gate-comments.py proves it against the base versions. A remote gate has no .git: tools/remote-gate.sh runs the proof
# where .git is and writes .gate-lane next to .gate-changed. Anything but "comments" keeps the normal tiers.
comments_only=0
if [ "$docs_only" -eq 0 ] && [ "$manual_only" -eq 0 ] && [ "$scripts_only" -eq 0 ] && [ -n "$changed" ] && [ -z "${GATE_FULL:-}" ] && [ -f scripts/gate-comments.py ]; then
    if printf '%s\n' "$changed" | grep -Eq "$GATE_TOOLS"; then lane=no
    elif [ -f .gate-changed ]; then lane=$(cat .gate-lane 2>/dev/null)
    else
        # Proved against the tree this train was built on (GATE_LANE_BASE): a train behind another one in flight carries that
        # one's changes, which its own gate tests. Without it: the same base as the change list.
        lbase=${GATE_LANE_BASE:-${GATE_BASE:-main}}
        lane_changed=$( { git diff --no-renames --name-only "$(git merge-base "$lbase" HEAD)"; git ls-files -o --exclude-standard; } 2>/dev/null | sort -u )
        lane=$(run_trusted_comments "$lbase" "$lane_changed") || lane=
    fi
    [ "$lane" != comments ] || comments_only=1
fi
# The merge gate's fast tier (2026-11-10, target <= 8 min on the train host): every program compiles, the unit tests, every
# integration suite except the slow layout matrices, the ones the change touches (scripts/gate-parts.py), a Brick and
# Android compile checks, and the shell suites when a script or a path they read changed. The timing tier, the full Brick
# tier, the German/Spanish matrix and the other slow suites run when the change touches them, every night on
# main (tools/nightly-gate.sh) and before a release (scripts/release-check.sh): GATE_FULL=1 runs all of it.
tier=full heavy= skip= nightly_tests= parts_ran=0 brick_full=1 brick_text=1 i18n_matrix=1 android=1 android_skip= text_lane=0 why_text= text_suites= text_tests= nav_android=0 why_nav= nav_test=
if [ "$docs_only" -eq 0 ] && [ "$manual_only" -eq 0 ] && [ "$scripts_only" -eq 0 ] && [ "$comments_only" -eq 0 ] && [ -n "$changed" ] && [ -z "${GATE_FULL:-}" ] && [ -f scripts/gate-parts.py ]; then
    # The English text of the translation lines the change touched: scripts/gate-parts.py sends a translation-only change to
    # the Android page tests only when one of those texts is drawn from a source Android uses. A remote gate gets the file
    # from tools/remote-gate.sh (.gate-i18n-changed); without it, or without git, every translation change counts.
    i18n_keys=
    if printf '%s\n' "$changed" | grep -Eq '^assets/i18n/(de|es|pt|fr|it)\.tsv$'; then
        if [ -f .gate-i18n-changed ]; then i18n_keys=$(pwd)/.gate-i18n-changed
        elif [ -n "${base:-}" ]; then
            i18n_keys=$(mktemp "${TMPDIR:-/tmp}/gate-i18n-keys.XXXXXX") || exit 1
            git diff -U0 "$base" -- assets/i18n/de.tsv assets/i18n/es.tsv assets/i18n/pt.tsv assets/i18n/fr.tsv assets/i18n/it.tsv | sed -n '/^+++/d; /^---/d; s/^[-+]\([^#\t][^\t]*\)\t.*/\1/p' | sort -u >"$i18n_keys"
        fi
    fi
    selection=$(printf '%s\n' "$changed" | GATE_I18N_KEYS="$i18n_keys" python3 scripts/gate-parts.py "$(pwd)") || exit 1
    eval "$selection"
    parts_ran=1
    case $i18n_keys in ''|"$(pwd)"/.gate-i18n-changed) ;; *) rm -f "$i18n_keys" ;; esac
fi
# The layout matrices (text_size, long_titles, the name and search suites, the German/Spanish snapshots) run as their sample in
# the merge gate: a dozen states, one size, the longest language, plus the states the change adds to tests/i18n-states.txt
# (a remote gate: .gate-states from tools/remote-gate.sh). Their whole matrix runs nightly and in the release check (GATE_FULL=1).
unset POCKETUI_TEST_QUICK POCKETUI_TEST_STATES POCKETUI_TEST_ALL_LANGS
if [ -z "${GATE_FULL:-}" ] && [ "$docs_only" -eq 0 ] && [ "$manual_only" -eq 0 ] && [ "$scripts_only" -eq 0 ] && [ "$comments_only" -eq 0 ] && [ -n "$changed" ]; then
    if [ -f .gate-states ]; then new_states=$(cat .gate-states)
    elif [ -n "${base:-}" ] && [ -f scripts/quick-tests.py ]; then new_states=$(python3 scripts/quick-tests.py --states "$base" 2>/dev/null) || new_states=
    else new_states=; fi
    export POCKETUI_TEST_QUICK=1 POCKETUI_TEST_STATES="$new_states"
    echo "gate: layout matrices as their sample (POCKETUI_TEST_QUICK; $(printf '%s' "$new_states" | grep -c .) added states too; the whole matrix runs nightly)"
    # The text lane (gate-parts.py TEXT_LANE): visible text changed, so the Android fit tests walk en/de/es, not German only.
    [ "$text_lane" -ne 1 ] || export POCKETUI_TEST_ALL_LANGS=1
fi
if [ "$tier" = fast ] || [ "$parts_ran" -eq 1 ]; then
    brick_what=check
    [ "$brick_text" -ne 1 ] || brick_what="text-fit cases"
    [ "$brick_full" -ne 1 ] || brick_what=tests
    echo "gate: $tier tier (GATE_FULL=1 runs everything); slow suites run: ${heavy:-none}; Brick $brick_what; Android page tests $([ "$android" -eq 1 ] && echo yes || echo "no (nightly)"); shells $([ "$shell_tests" -eq 1 ] && echo "yes ($why_shell)" || echo no); text lane $([ "$text_lane" -eq 1 ] && echo "yes ($why_text)" || echo no)"
    echo "gate: left to the nightly run: the time budgets, the timing tier, the layout matrices beyond their sample${skip:+; suites $skip}${nightly_tests:+; $(echo $nightly_tests | wc -w) single tests (gate-parts.py NIGHTLY_TESTS)}"
fi
# The Brick stage as one function: the whole gate calls it in parallel (when gate_parallel=1) or after the runner,
# and the brick/fast-brick shards call only it. One body, so every mode runs the exact same Brick commands.
brick_parallel=0
brick_target="${CARGO_TARGET_DIR:-$PWD/target}-brick"
brick_jobs=${CARGO_BUILD_JOBS:-4}
[ "$brick_jobs" -le 2 ] || brick_jobs=2
brick_threads=${RUST_TEST_THREADS:-4}
[ "$brick_threads" -le 2 ] || brick_threads=2
brick_unthrottled_jobs=$gate_cores
[ "$brick_unthrottled_jobs" -le 8 ] || brick_unthrottled_jobs=8
case ${CARGO_BUILD_JOBS:-} in
    ''|*[!0-9]*|0) ;;
    *) [ "$CARGO_BUILD_JOBS" -ge "$brick_unthrottled_jobs" ] || brick_unthrottled_jobs=$CARGO_BUILD_JOBS ;;
esac
brick_unthrottled_threads=$gate_cores
[ "$brick_unthrottled_threads" -le 8 ] || brick_unthrottled_threads=8
case ${GATE_TEST_THREADS:-} in
    ''|*[!0-9]*|0) ;;
    *) [ "$GATE_TEST_THREADS" -ge "$brick_unthrottled_threads" ] || brick_unthrottled_threads=$GATE_TEST_THREADS ;;
esac
run_brick_cmd() {
    _bc=
    if [ -n "${RCD:-}" ]; then
        _bc="$RCD/snapshots-brick"
        mkdir -p "$_bc"
    fi
    if [ "$brick_parallel" -eq 1 ]; then
        _bj=$brick_jobs _bt=$brick_threads
        if [ -n "${RCD:-}" ] && [ -f "$RCD/runner.done" ]; then
            _bj=$brick_unthrottled_jobs
            _bt=$brick_unthrottled_threads
        fi
        if [ -n "$_bc" ]; then
            run_rust env POCKETUI_SNAPSHOT_CACHE_DIR="$_bc" CARGO_TARGET_DIR="$brick_target" CARGO_BUILD_JOBS="$_bj" RUST_TEST_THREADS="$_bt" NEXTEST_TEST_THREADS="$_bt" "$@"
        else
            run_rust env CARGO_TARGET_DIR="$brick_target" CARGO_BUILD_JOBS="$_bj" RUST_TEST_THREADS="$_bt" NEXTEST_TEST_THREADS="$_bt" "$@"
        fi
    else
        if [ -n "$_bc" ]; then
            nice -n "$nice_increment" env POCKETUI_SNAPSHOT_CACHE_DIR="$_bc" "$@"
        else
            nice -n "$nice_increment" "$@"
        fi
    fi
}
brick_passed_count() {
    awk '
        /^test result: ok\./ { n += $4 }
        /tests run: [0-9]+ passed/ {
            s = $0; sub(/.*tests run: /, "", s); sub(/ passed.*/, "", s); n += s + 0
        }
        END { print n + 0 }
    ' "$1" 2>/dev/null
}
# auto: nextest when it is installed (one process per test, all test binaries side by side, one retry), else cargo test.
gate_runner() {
    if [ "${GATE_RUNNER:-auto}" != auto ]; then echo "$GATE_RUNNER"
    elif cargo nextest --version >/dev/null 2>&1 && [ -f .config/nextest.toml ]; then echo nextest
    else echo cargo; fi
}
brick_feature() { grep -Eq '^[[:space:]]*brick[[:space:]]*=' Cargo.toml 2>/dev/null; }
# tests/button_layout.rs carries the captured controllers and the FN slider: two filters, and every test they must find.
brick_corpus_expr='test(/^input_corpus_tests::/)'
brick_slider_test=brick_hw::tests::the_saved_slider_choice_reaches_the_card_watcher
brick_slider_expr="test(=$brick_slider_test)"
brick_corpus_names="rg35xx_plus retroid_mini_native odin_native retroid_mini_inputplumber odin_inputplumber lite2_d lite2_s
    r36s_rk3326 r36s_darkos rk3566_rgb30 rg_cubexx rg_rotate android_pad trimui_brick trimui_smart_pro"
# Each filter alone has to list its tests: a renamed or lost one would otherwise pass unseen (the runners accept a filter
# that finds fewer tests, and one empty half of a joined filter). Nothing runs here.
brick_corpus_listed() {
    _bl_log=$1; shift
    _bl_corpus= _bl_slider= _bl_missing= _bl_rc=0
    if [ "$1" = nextest ]; then
        _bl_corpus=$(run_brick_cmd cargo nextest list --cargo-profile "$profile" --features brick --test button_layout \
            -E "kind(test) & binary(=button_layout) & $brick_corpus_expr" 2>>"$_bl_log") || _bl_rc=1
        _bl_slider=$(run_brick_cmd cargo nextest list --cargo-profile "$profile" --features brick --test button_layout \
            -E "kind(test) & binary(=button_layout) & $brick_slider_expr" 2>>"$_bl_log") || _bl_rc=1
    else
        # shellcheck disable=SC2086  # pflag is words
        _bl_corpus=$(run_brick_cmd cargo test $pflag --features brick --test button_layout -q -- --list input_corpus_tests:: 2>>"$_bl_log") || _bl_rc=1
        # shellcheck disable=SC2086
        _bl_slider=$(run_brick_cmd cargo test $pflag --features brick --test button_layout -q -- --list --exact "$brick_slider_test" 2>>"$_bl_log") || _bl_rc=1
    fi
    for _bl_name in $brick_corpus_names; do
        printf '%s\n' "$_bl_corpus" | grep -Eq "(^|[[:space:]])input_corpus_tests::$_bl_name(: test)?\$" || _bl_missing="$_bl_missing input_corpus_tests::$_bl_name"
    done
    printf '%s\n' "$_bl_slider" | grep -Eq "(^|[[:space:]])$brick_slider_test(: test)?\$" || _bl_missing="$_bl_missing $brick_slider_test"
    [ "$_bl_rc" -ne 0 ] || [ -n "$_bl_missing" ] || return 0
    printf '%s\n' "error: Brick stage: tests/button_layout.rs does not list:${_bl_missing:- (listing its tests failed)}" >>"$_bl_log"
    return 1
}
brick_stage() {
out_log=${1:-$T}
b_rc=0
has_brick=0
if brick_feature; then has_brick=1; fi
if [ "$docs_only" -ne 0 ] || [ "$has_brick" -eq 0 ]; then return 0; fi
if [ "$brick_full" -eq 1 ] && [ ! -f tests/button_layout.rs ]; then
    echo "error: Brick stage: no tests/button_layout.rs (the captured controllers and the FN slider)" >>"$out_log"
    return 1
fi
brick_targets= brick_expr=
# Settings visibility crosses shared Linux and Brick code, so the ordered Brick
# profiles run even when the diff does not mention Brick.
if [ -f src/settings_visibility_snapshot.rs ]; then
    brick_targets="--bin pocket-ui"
    brick_expr="(kind(bin) & binary(=pocket-ui) & test(settings_visibility_by_profile))"
fi
# brick_full=0 with brick_text=1 (only translations or manual text changed): the Brick's text-fit cases run, the
# corpus, slider, navigation and title search wait for the nightly run (gate-parts.py).
if [ "$brick_full" -eq 1 ] || [ "$brick_text" -eq 1 ]; then
    if [ "$brick_full" -eq 1 ]; then
        brick_targets="${brick_targets:+$brick_targets }--test button_layout"
        brick_expr="${brick_expr:+$brick_expr | }(kind(test) & binary(=button_layout) & ($brick_corpus_expr | $brick_slider_expr))"
    fi
    for suite in brick_settings_walk text_size long_titles search_titles nav_explorer data_sources; do
        [ -f "tests/$suite.rs" ] || continue
        [ "$brick_full" -eq 1 ] || case $suite in search_titles|nav_explorer|data_sources|long_titles) continue ;; esac
        brick_targets="${brick_targets:+$brick_targets }--test $suite"
        case $suite in
            nav_explorer) _be="(kind(test) & binary(=nav_explorer) & (test(brick) | test(on_the_smart_pro)))" ;;
            text_size)    _be="(kind(test) & binary(=text_size) & test(textfit_brick_031_))" ;;
            long_titles)  _be="(kind(test) & binary(=long_titles) & test(info_titles_031_))" ;;
            *)            _be="(kind(test) & binary(=$suite))" ;;
        esac
        brick_expr="${brick_expr:+$brick_expr | }$_be"
    done
fi
[ -n "$brick_targets" ] || return 0
if [ "$(gate_runner)" = nextest ]; then
    # One batched compile (respects jobs=2 while parallel with runner, unthrottles after runner.done)
    # followed by one cargo nextest run across all selected Brick binaries and filters.
    # shellcheck disable=SC2086
    run_brick_cmd cargo test --no-run $pflag --features brick $brick_targets >>"$out_log" 2>&1 || b_rc=1
    # When running alongside the main runner, wait for runner.done before executing Brick tests so
    # cargo nextest run launches immediately on unthrottled threads instead of crawling at 2 threads.
    if [ "$b_rc" -eq 0 ] && [ "$brick_parallel" -eq 1 ] && [ -n "${RCD:-}" ]; then
        while [ ! -f "$RCD/runner.done" ] && [ ! -f "$RCD/runner.abort" ] && kill -0 "${gate_main_pid:-$$}" 2>/dev/null; do
            sleep 0.1 2>/dev/null || sleep 1
        done
        if [ -f "$RCD/runner.abort" ] || [ ! -f "$RCD/runner.done" ]; then
            return 143
        fi
    fi
    if [ "$b_rc" -eq 0 ] && [ "$brick_full" -eq 1 ]; then brick_corpus_listed "$out_log" nextest || b_rc=1; fi
    if [ "$b_rc" -eq 0 ]; then
        _bnt_default=$gate_cores; [ "$_bnt_default" -le 8 ] || _bnt_default=8
        _bnt=${GATE_TEST_THREADS:-${NEXTEST_TEST_THREADS:-$_bnt_default}}
        # shellcheck disable=SC2086
        NEXTEST_TEST_THREADS=$_bnt run_brick_cmd cargo nextest run --cargo-profile "$profile" --features brick $brick_targets "$nextest_ff" -E "$brick_expr" \
            --status-level retry --final-status-level flaky >>"$out_log" 2>&1 || b_rc=1
    fi
    return "$b_rc"
fi
# Fallback when GATE_RUNNER=cargo or cargo-nextest is unavailable: sequential cargo test invocations.
if [ -f src/settings_visibility_snapshot.rs ]; then
    run_brick_cmd cargo test $pflag --features brick --bin pocket-ui -q settings_visibility_by_profile >>"$out_log" 2>&1 || b_rc=1
fi
if [ "$b_rc" -eq 0 ] && { [ "$brick_full" -eq 1 ] || [ "$brick_text" -eq 1 ]; }; then
    if [ "$brick_full" -eq 1 ]; then
        brick_corpus_listed "$out_log" cargo || b_rc=1
    fi
    if [ "$b_rc" -eq 0 ] && [ "$brick_full" -eq 1 ]; then
        run_brick_cmd cargo test $pflag --features brick --test button_layout input_corpus_tests:: -q >>"$out_log" 2>&1 || b_rc=1
    fi
    if [ "$b_rc" -eq 0 ] && [ "$brick_full" -eq 1 ]; then
        run_brick_cmd cargo test $pflag --features brick --test button_layout -q -- --exact "$brick_slider_test" >>"$out_log" 2>&1 || b_rc=1
    fi
    for suite in brick_settings_walk text_size long_titles search_titles nav_explorer data_sources; do
        [ "$b_rc" -eq 0 ] || break
        [ -f "tests/$suite.rs" ] || continue
        [ "$brick_full" -eq 1 ] || case $suite in search_titles|nav_explorer|data_sources|long_titles) continue ;; esac
        case $suite in
            nav_explorer)
                run_brick_cmd cargo test $pflag --features brick --test "$suite" -q -- brick on_the_smart_pro >>"$out_log" 2>&1 || b_rc=1
                continue ;;
            text_size) filter=textfit_brick_031_ ;;
            long_titles) filter=info_titles_031_ ;;
            *) filter= ;;
        esac
        run_brick_cmd cargo test $pflag --features brick --test "$suite" $filter -q >>"$out_log" 2>&1 || b_rc=1
    done
fi
return "$b_rc"
}
# GATE_SHARD=brick: this host runs only the Brick stage of a full gate whose other part runs elsewhere (GATE_SHARD=main).
# No compile-first, cheap checks, runner, shells or timing here: the main shard runs them on the same commit.
if [ "$shard" = brick ]; then
    RCD=$(mktemp -d "${TMPDIR:-/tmp}/gate-rc.XXXXXX") || { echo "GATE: cannot create shard result directory"; exit 1; }
    trap 'rc=$?; rm -rf "$RCD"; if command -v run_tmp_end >/dev/null 2>&1; then run_tmp_end "$rc"; fi' EXIT
    trap 'exit 143' HUP INT TERM
    : >"$T"; trc=0
    brick_started=$(date +%s)
    brick_stage "$T" || trc=$?
    brick_done=$(date +%s)
    rm -rf "$RCD"
    [ "$has_brick" -eq 1 ] || { echo "GATE: shard brick: this tree has no Brick feature (Cargo.toml)"; exit 1; }
    echo "gate: tier $tier; shard brick"
    echo "gate: shard brick; profile $profile; brick corpus+UI $((brick_done - brick_started)) s"
    if [ "$trc" -ne 0 ]; then
        echo "GATE: tests FAILED ($T)"; grep -E "FAILED|panicked|^error|^ *(TRY 2 )?FAIL " "$T" | head -10; exit 1
    fi
    b_passed=$(brick_passed_count "$T")
    case $b_passed in ''|*[!0-9]*|0) echo "GATE: Brick tests FAILED (ran 0 tests; $T)"; exit 1 ;; esac
    echo "GATE: ok ($b_passed passed)"
    exit 0
fi
# GATE_SHARD=fast-brick: merge-tier diff-selected Brick stage only (paired with GATE_SHARD=fast1 GATE_SKIP_BRICK=1).
# Keeps Brick failure output in /tmp/gate-brick-<name>.log so non-Brick probes never parse Brick-only test names.
if [ "$shard" = fast-brick ]; then
    if [ "$docs_only" -eq 1 ] || [ "$manual_only" -eq 1 ] || [ "$scripts_only" -eq 1 ] || [ "$comments_only" -eq 1 ]; then
        echo "gate: tier fast; shard fast-brick (skipped: short/medium lane)"
        echo "GATE: ok (0 passed)"
        exit 0
    fi
    has_brick=0
    if brick_feature; then has_brick=1; fi
    fb_needed=0
    if [ "$has_brick" -eq 1 ] && { [ -f src/settings_visibility_snapshot.rs ] || [ "$brick_full" -eq 1 ] || [ "$brick_text" -eq 1 ]; }; then
        fb_needed=1
    fi
    if [ "$fb_needed" -eq 0 ]; then
        echo "gate: tier $tier; shard fast-brick (skipped: no Brick tests selected)"
        echo "GATE: ok (0 passed)"
        exit 0
    fi
    RCD=$(mktemp -d "${TMPDIR:-/tmp}/gate-rc.XXXXXX") || { echo "GATE: cannot create shard result directory"; exit 1; }
    trap 'rc=$?; rm -rf "$RCD"; if command -v run_tmp_end >/dev/null 2>&1; then run_tmp_end "$rc"; fi' EXIT
    trap 'exit 143' HUP INT TERM
    BRICK_LOG=/tmp/gate-brick-$name.log
    : >"$BRICK_LOG"; trc=0
    brick_started=$(date +%s)
    brick_stage "$BRICK_LOG" || trc=$?
    brick_done=$(date +%s)
    rm -rf "$RCD"
    cp "$BRICK_LOG" /tmp/gate-brick.log 2>/dev/null || true
    flaky=$(grep -E '^ *FLAKY ' "$BRICK_LOG" 2>/dev/null | sed 's/^ *FLAKY *[0-9]*\/[0-9]* *\[[^]]*\] *([^)]*) *//' | sort -u)
    if [ -n "$flaky" ]; then
        echo "gate: flaky (failed once, passed on the one retry): $(echo "$flaky" | wc -l)"
        echo "$flaky" | sed 's/^/gate:   flaky: /'
    fi
    echo "gate: tier $tier; shard fast-brick"
    echo "gate: shard fast-brick; profile $profile; brick corpus+UI $((brick_done - brick_started)) s"
    if [ "$trc" -ne 0 ]; then
        echo "GATE: Brick tests FAILED ($BRICK_LOG)"
        grep -E "FAILED|panicked|^error|^ *(TRY 2 )?FAIL " "$BRICK_LOG" | head -10
        exit 1
    fi
    fb_passed=$(brick_passed_count "$BRICK_LOG")
    case $fb_passed in ''|*[!0-9]*|0) echo "GATE: Brick tests FAILED (ran 0 tests; $BRICK_LOG)"; exit 1 ;; esac
    echo "GATE: ok ($fb_passed passed)"
    exit 0
fi
if [ "$scripts_only" -eq 1 ]; then
    scripts_list=${lane_changed:-$changed}
    if ! printf '%s\n' "$scripts_list" | python3 -I scripts/gate-select.py "$(pwd)" --run-scripts >"$T" 2>&1; then
        echo "GATE: script checks FAILED ($(( $(date +%s) - start )) s; $T)"
        tail -30 "$T"
        exit 1
    fi
    cat "$T"
    scripts_passed=$(sed -n 's/^gate-scripts: ok (\([0-9][0-9]*\) passed.*/\1/p' "$T" | tail -1)
    case $scripts_passed in
        ''|*[!0-9]*|0)
            echo "GATE: script checks ran 0 tests ($T)"
            exit 1 ;;
    esac
    echo "gate: scripts-only; script/shell checks $(( $(date +%s) - start )) s; leak scan and fast checks ran before"
    echo "gate: SKIPPED Rust compile, player, Brick, timing, platform and unrelated shell tiers: allowlisted non-critical scripts only"
    echo "GATE: ok ($scripts_passed passed)"
    exit 0
fi
if [ "$manual_only" -eq 1 ]; then
    # Embedded user-guide pages: rebuild --lib and --bin pocket-ui and run doc_checks, document_check, manual, notice
    # and i18n unit tests (plus systems/report unit checks when those pages change) without compiling integration suites.
    manual_list=${lane_changed:-$changed}
    manual_filters="doc_checks:: document_check:: manual:: notice:: i18n::"
    if printf '%s\n' "$manual_list" | grep -qx 'docs/user/systems\.md'; then
        manual_filters="$manual_filters systems::"
    fi
    if printf '%s\n' "$manual_list" | grep -qx 'docs/user/troubleshooting\.md'; then
        manual_filters="$manual_filters report::tests::contact_address_is_the_same_everywhere"
    fi
    : >"$T"
    for filter in $manual_filters; do
        part=$(mktemp "${TMPDIR:-/tmp}/gate-manual-part.XXXXXX") || exit 1
        if [ "$filter" = "doc_checks::" ]; then
            nice -n "$nice_increment" cargo test $pflag --lib "$filter" -q >"$part" 2>&1 &&
                nice -n "$nice_increment" cargo test $pflag --bin pocket-ui "$filter" -q >>"$part" 2>&1
        else
            nice -n "$nice_increment" cargo test $pflag --lib --bin pocket-ui "$filter" -q >"$part" 2>&1
        fi
        if [ "$?" -eq 0 ] &&
            awk '/^test result: ok\./ { passed += $4 } END { exit !(passed > 0) }' "$part"; then
            cat "$part" >>"$T"
            rm -f "$part"
        else
            cat "$part" >>"$T"
            rm -f "$part"
            echo "GATE: manual/documentation/i18n checks FAILED ($filter; $T; empty checks also fail)"
            tail -20 "$T"
            exit 1
        fi
    done
    manual_passed=$(awk '/^test result: ok\./ { passed += $4 } END { print passed + 0 }' "$T") || exit 1
    echo "gate: manual-only; doc/manual/i18n checks $(( $(date +%s) - start )) s; leak scan and fast checks ran before"
    echo "gate: SKIPPED integration, Brick, timing, platform and shell tiers: embedded user-guide text only"
    echo "GATE: ok ($manual_passed passed)"
    exit 0
fi
# Check every Rust configuration before any test or lane can start. In particular,
# examples and Android cfg errors must not wait for codegen or the player suites.
compile_check_started=$(date +%s)
platforms_log=/tmp/gate-platforms-$name.log
: >"$platforms_log"
if [ "$docs_only" -eq 0 ]; then
    # The remote queue already collects this log, including an early compiler failure.
    compile_log=$T
    nice -n "$nice_increment" sh scripts/check-compile.sh >"$compile_log" 2>&1 || {
        echo "GATE: compile-first FAILED ($(( $(date +%s) - start )) s; $compile_log)"
        tail -40 "$compile_log"
        exit 1
    }
    grep -E '^(compile-first:|check-platforms:)' "$compile_log"
fi
compile_check_done=$(date +%s)
# The same condition as rust_targets below and in the worker shard: a tier that names its suites.
if [ -n "$halves" ] && [ "$docs_only" -eq 0 ] && [ "$comments_only" -eq 0 ] && { [ "$tier" = fast ] || [ "$parts_ran" -eq 1 ]; }; then
    halves_start
fi
# Cheap checks first: run the cheap unit test filters (doc_checks::, document_check::, manual::, i18n::)
# right after compile-first. The Python audits already ran in parallel in fast checks above; skip repeating them
# serially here. Independent gate self-tests use isolated temporary folders (no shared target lock) and overlap
# the cheap checks when host memory allows.
gate_selftests=0
if tool_changed "$GATE_TOOLS"; then gate_selftests=1; else echo "gate: the gate's own self-tests skipped (no gate script changed; GATE_FULL=1 runs them)"; fi
cheap_mem_ok=1
if [ -r /proc/meminfo ]; then
    cmem_kb=$(awk '/^MemTotal:/ { print $2; exit }' /proc/meminfo 2>/dev/null)
    case $cmem_kb in ''|*[!0-9]*) ;; *) [ "$cmem_kb" -ge 8388608 ] || cheap_mem_ok=0 ;; esac
fi
cheap_parallel=0
case ${GATE_CHEAP_PARALLEL:-auto} in
    0) cheap_parallel=0 ;;
    1) cheap_parallel=1 ;;
    *) [ "$cheap_mem_ok" -eq 1 ] && cheap_parallel=1 ;;
esac
self_pids= self_keys= self_schedule_log=
start_selftest() {
    st_key=$1 st_log=$2; shift 2
    "$@" >"$st_log" 2>&1 &
    self_pids="$self_pids $!"
    self_keys="$self_keys $st_key"
}
launch_selftests() {
    # Fixture trees omit test-gate-paths.sh, preventing recursion; its cargo and shell commands are stand-ins.
    if [ "$gate_selftests" -eq 1 ] && [ -f scripts/test-gate-paths.sh ]; then
        start_selftest paths "/tmp/gate-paths-$name.log" sh scripts/test-gate-paths.sh
    fi
    if [ "$gate_selftests" -eq 1 ] && [ -f scripts/test-preflight.sh ]; then
        start_selftest preflight "/tmp/gate-preflight-$name.log" sh scripts/test-preflight.sh
    fi
    if [ "$gate_selftests" -eq 1 ] && [ -f scripts/test-run-tmp.sh ]; then
        start_selftest runtmp "/tmp/gate-run-tmp-$name.log" sh scripts/test-run-tmp.sh
    fi
    if [ "$gate_selftests" -eq 1 ] && [ -f scripts/test-gate-schedule.py ]; then
        self_schedule_log=/tmp/gate-schedule-$name.log
        start_selftest schedule "$self_schedule_log" python3 scripts/test-gate-schedule.py
    fi
    if [ -f scripts/test-host-budgets.sh ] && tool_changed '^scripts/(test-)?host-budgets\.(sh|txt)$|^scripts/bookkeeping\.sh$'; then
        start_selftest budgets "/tmp/gate-host-budgets-$name.log" sh scripts/test-host-budgets.sh
    fi
    if [ -f scripts/test-build-scripts-fresh.sh ] && tool_changed '^scripts/(test-)?build-scripts-fresh\.(py|sh)$'; then
        start_selftest bsf "/tmp/gate-build-scripts-fresh-$name.log" sh scripts/test-build-scripts-fresh.sh
    fi
    if [ "$gate_selftests" -eq 1 ] && [ -f scripts/test-gate-comments.py ]; then
        start_selftest comments "/tmp/gate-comments-$name.log" python3 -I scripts/test-gate-comments.py
    fi
    if [ "$gate_selftests" -eq 1 ] && [ -z "${GATE_FULL:-}" ] && [ -f scripts/test-gate-halves.py ]; then
        start_selftest halves "/tmp/gate-halves-$name.log" python3 -I scripts/test-gate-halves.py
    fi
    if [ -f scripts/test-gate-select.py ] && { [ "$gate_selftests" -eq 1 ] || tool_changed '^build(_i18n)?\.rs$|^web/build\.rs$|^android/handheld/build\.rs$|^src/.*\.rs$|^tests/.*\.rs$|^android/.*\.rs$|^examples/.*\.rs$'; }; then
        start_selftest select "/tmp/gate-select-$name.log" python3 -I scripts/test-gate-select.py "$(pwd)"
    fi
    if [ "$gate_selftests" -eq 1 ] && [ -f scripts/test-full-suite-join.sh ]; then
        start_selftest join "/tmp/gate-full-suite-join-$name.log" sh scripts/test-full-suite-join.sh
    fi
}
kill_selftests() {
    for sp in $self_pids; do kill "$sp" 2>/dev/null || true; done
    for sp in $self_pids; do wait "$sp" 2>/dev/null || true; done
    self_pids= self_keys=
}
wait_selftests() {
    self_failed=
    set -- $self_keys
    for sp in $self_pids; do
        wait "$sp" || self_failed="$self_failed $1"
        shift
    done
    self_pids= self_keys=
    if [ -n "$self_failed" ]; then
        for sk in $self_failed; do
            case $sk in
                paths)     echo "GATE: path-selection tests FAILED (/tmp/gate-paths-$name.log)"; tail -10 "/tmp/gate-paths-$name.log" ;;
                preflight) echo "GATE: preflight script tests FAILED (/tmp/gate-preflight-$name.log)"; tail -10 "/tmp/gate-preflight-$name.log" ;;
                runtmp)    echo "GATE: run-folder script tests FAILED (/tmp/gate-run-tmp-$name.log)"; tail -10 "/tmp/gate-run-tmp-$name.log" ;;
                schedule)  echo "GATE: scheduling fixtures FAILED (/tmp/gate-schedule-$name.log)"; tail -20 "/tmp/gate-schedule-$name.log" ;;
                budgets)   echo "GATE: host-budget script tests FAILED (/tmp/gate-host-budgets-$name.log)"; tail -10 "/tmp/gate-host-budgets-$name.log" ;;
                bsf)       echo "GATE: build-scripts-fresh tests FAILED (/tmp/gate-build-scripts-fresh-$name.log)"; tail -10 "/tmp/gate-build-scripts-fresh-$name.log" ;;
                comments)  echo "GATE: comment-only proof tests FAILED (/tmp/gate-comments-$name.log)"; tail -20 "/tmp/gate-comments-$name.log" ;;
                halves)    echo "GATE: divided-tests check FAILED (/tmp/gate-halves-$name.log)"; tail -20 "/tmp/gate-halves-$name.log" ;;
                select)    echo "GATE: gate-select self-tests FAILED (/tmp/gate-select-$name.log)"; tail -20 "/tmp/gate-select-$name.log" ;;
                join)      echo "GATE: full-suite join tests FAILED (/tmp/gate-full-suite-join-$name.log)"; tail -20 "/tmp/gate-full-suite-join-$name.log" ;;
            esac
        done
        exit 1
    fi
    [ -z "$self_schedule_log" ] || [ ! -f "$self_schedule_log" ] || tail -1 "$self_schedule_log"
}
if [ "$cheap_parallel" -eq 1 ]; then launch_selftests; fi
if [ "$docs_only" -eq 0 ] && [ -f scripts/preflight.sh ]; then
    cheap_started=$(date +%s)
    cheap_log=/tmp/gate-cheap-$name.log
    : >"$cheap_log"
    cheap_total=0 cheap_rc=0
    for filter in doc_checks:: document_check:: manual:: i18n::; do
        part=$(mktemp "${TMPDIR:-/tmp}/gate-cheap-part.XXXXXX") || { kill_selftests; exit 1; }
        # Compile and run --lib before --bins on the first filter so Cargo never links both huge test binaries at once.
        if [ "$filter" = "doc_checks::" ]; then
            nice -n "$nice_increment" cargo test $pflag --lib "$filter" -q >"$part" 2>&1 &&
                nice -n "$nice_increment" cargo test $pflag --bins "$filter" -q >>"$part" 2>&1
        else
            nice -n "$nice_increment" cargo test $pflag --lib --bins "$filter" -q >"$part" 2>&1
        fi
        # An empty filter (a renamed module) must not pass silently: at least one test has to run.
        if [ "$?" -eq 0 ] &&
            awk '/^test result: ok\./ { passed += $4 } END { exit !(passed > 0) }' "$part"; then
            cheap_total=$(( cheap_total + $(awk '/^test result: ok\./ { passed += $4 } END { print passed + 0 }' "$part") ))
            cat "$part" >>"$cheap_log"
            rm -f "$part"
        else
            cat "$part" >>"$cheap_log"
            echo "PREFLIGHT: cheap tests ($filter; an empty check also fails) FAILED" >>"$cheap_log"
            rm -f "$part"
            cheap_rc=1
            break
        fi
    done
    if [ "$cheap_rc" -ne 0 ]; then
        kill_selftests
        echo "GATE: cheap checks FAILED ($(( $(date +%s) - start )) s; $cheap_log; the list of scripts/preflight.sh)"
        tail -30 "$cheap_log"
        exit 1
    fi
    echo "preflight: cheap tests ok ($(( $(date +%s) - cheap_started )) s, $cheap_total passed)" >>"$cheap_log"
    echo "gate: cheap checks ok ($(( $(date +%s) - cheap_started )) s)"
fi
if [ "$cheap_parallel" -eq 0 ]; then
    # Serial fallback for low-memory hosts or GATE_CHEAP_PARALLEL=0.
    if [ "$gate_selftests" -eq 1 ] && [ -f scripts/test-gate-paths.sh ]; then
        paths_log=/tmp/gate-paths-$name.log
        sh scripts/test-gate-paths.sh >"$paths_log" 2>&1 || { echo "GATE: path-selection tests FAILED ($paths_log)"; tail -10 "$paths_log"; exit 1; }
    fi
    if [ "$gate_selftests" -eq 1 ] && [ -f scripts/test-preflight.sh ]; then
        preflight_log=/tmp/gate-preflight-$name.log
        sh scripts/test-preflight.sh >"$preflight_log" 2>&1 || { echo "GATE: preflight script tests FAILED ($preflight_log)"; tail -10 "$preflight_log"; exit 1; }
    fi
    if [ "$gate_selftests" -eq 1 ] && [ -f scripts/test-run-tmp.sh ]; then
        runtmp_log=/tmp/gate-run-tmp-$name.log
        sh scripts/test-run-tmp.sh >"$runtmp_log" 2>&1 || { echo "GATE: run-folder script tests FAILED ($runtmp_log)"; tail -10 "$runtmp_log"; exit 1; }
    fi
    if [ "$gate_selftests" -eq 1 ] && [ -f scripts/test-gate-schedule.py ]; then
        schedule_log=/tmp/gate-schedule-$name.log
        python3 scripts/test-gate-schedule.py >"$schedule_log" 2>&1 || { echo "GATE: scheduling fixtures FAILED ($schedule_log)"; tail -20 "$schedule_log"; exit 1; }
        tail -1 "$schedule_log"
    fi
    if [ -f scripts/test-host-budgets.sh ] && tool_changed '^scripts/(test-)?host-budgets\.(sh|txt)$|^scripts/bookkeeping\.sh$'; then
        budgets_log=/tmp/gate-host-budgets-$name.log
        sh scripts/test-host-budgets.sh >"$budgets_log" 2>&1 || { echo "GATE: host-budget script tests FAILED ($budgets_log)"; tail -10 "$budgets_log"; exit 1; }
    fi
    if [ -f scripts/test-build-scripts-fresh.sh ] && tool_changed '^scripts/(test-)?build-scripts-fresh\.(py|sh)$'; then
        bsf_log=/tmp/gate-build-scripts-fresh-$name.log
        sh scripts/test-build-scripts-fresh.sh >"$bsf_log" 2>&1 || { echo "GATE: build-scripts-fresh tests FAILED ($bsf_log)"; tail -10 "$bsf_log"; exit 1; }
    fi
    if [ "$gate_selftests" -eq 1 ] && [ -f scripts/test-gate-comments.py ]; then
        comments_log=/tmp/gate-comments-$name.log
        python3 -I scripts/test-gate-comments.py >"$comments_log" 2>&1 || { echo "GATE: comment-only proof tests FAILED ($comments_log)"; tail -20 "$comments_log"; exit 1; }
    fi
    if [ "$gate_selftests" -eq 1 ] && [ -z "${GATE_FULL:-}" ] && [ -f scripts/test-gate-halves.py ]; then
        halves_log=/tmp/gate-halves-$name.log
        python3 -I scripts/test-gate-halves.py >"$halves_log" 2>&1 || { echo "GATE: divided-tests check FAILED ($halves_log)"; tail -20 "$halves_log"; exit 1; }
    fi
    if [ -f scripts/test-gate-select.py ] && { [ "$gate_selftests" -eq 1 ] || tool_changed '^build(_i18n)?\.rs$|^web/build\.rs$|^android/handheld/build\.rs$|^src/.*\.rs$|^tests/.*\.rs$|^android/.*\.rs$|^examples/.*\.rs$'; }; then
        select_log=/tmp/gate-select-$name.log
        python3 -I scripts/test-gate-select.py "$(pwd)" >"$select_log" 2>&1 || { echo "GATE: gate-select self-tests FAILED ($select_log)"; tail -20 "$select_log"; exit 1; }
    fi
    if [ "$gate_selftests" -eq 1 ] && [ -f scripts/test-full-suite-join.sh ]; then
        join_log=/tmp/gate-full-suite-join-$name.log
        sh scripts/test-full-suite-join.sh >"$join_log" 2>&1 || { echo "GATE: full-suite join tests FAILED ($join_log)"; tail -20 "$join_log"; exit 1; }
    fi
else
    wait_selftests
fi
if [ "$comments_only" -eq 1 ]; then
    cheap_passed=$(sed -n 's/.*cheap tests ok.*, \([0-9][0-9]*\) passed).*/\1/p' "$cheap_log" 2>/dev/null | tail -1)
    echo "gate: comment-only lane ($(( $(date +%s) - start )) s): every changed file differs from main only in comments or unembedded documents (scripts/gate-comments.py)"
    echo "gate: SKIPPED player, Brick, timing, platform and shell tiers; compile stage, cheap checks and the gate self-tests ran"
    echo "GATE: ok (${cheap_passed:-0} passed)"
    exit 0
fi
if [ "$docs_only" -eq 1 ]; then
    # These are the same active document, link/index, community/contact and translation contracts
    # as the full gate. No player test is ignored or moved to another tier.
    : >"$T"
    for filter in doc_checks:: i18n:: app_community:: report::tests::contact_address_is_the_same_everywhere; do
        part=$(mktemp) || exit 1
        if [ "$filter" = "doc_checks::" ]; then
            nice -n "$nice_increment" cargo test $pflag --lib "$filter" -q >"$part" 2>&1 &&
                nice -n "$nice_increment" cargo test $pflag --bin pocket-ui "$filter" -q >>"$part" 2>&1
        else
            nice -n "$nice_increment" cargo test $pflag --lib --bin pocket-ui "$filter" -q >"$part" 2>&1
        fi
        if [ "$?" -eq 0 ] &&
            awk '/^test result: ok\./ { passed += $4 } END { exit !(passed > 0) }' "$part"; then
            cat "$part" >>"$T"
            rm -f "$part"
        else
            cat "$part" >>"$T"
            rm -f "$part"
            echo "GATE: documentation/i18n checks FAILED ($filter; $T; empty checks also fail)"
            tail -20 "$T"
            exit 1
        fi
    done
    echo "gate: docs-only; document/link/index+i18n checks $(( $(date +%s) - start )) s; leak scan checked before compilation"
    echo "gate: SKIPPED player, Brick, timing, platform and shell tiers: strictly unembedded documentation only"
    short_passed=$(awk '/^test result: ok\./ { passed += $4 } END { print passed + 0 }' "$T") || exit 1
    echo "GATE: ok ($short_passed passed)"
    exit 0
fi

# The shell tests: the launcher test and the small ones. Each has its own log and exit-code file in $RCD.
RCD=$(mktemp -d "${TMPDIR:-/tmp}/gate-rc.XXXXXX") || { echo "GATE: cannot create shell test result directory"; exit 1; }
# A fresh scope per gate; no render is reused across runs or different binaries.
export POCKETUI_SNAPSHOT_CACHE_DIR="$RCD/snapshots"
brick_pid= post_pids=
gate_main_pid=$$
freeze_tree() {
    kill -STOP "$1" 2>/dev/null || true
    for _c in $(ps -o pid= --ppid "$1" 2>/dev/null); do freeze_tree "$_c"; done
}
_term_tree() {
    for _c in $(ps -o pid= --ppid "$1" 2>/dev/null); do _term_tree "$_c"; done
    kill -TERM "$1" 2>/dev/null || true
    kill -CONT "$1" 2>/dev/null || true
}
# Freeze top-down before scanning so a fast parent cannot fork a child past ps, then terminate bottom-up.
stop_tree() {
    freeze_tree "$1"
    freeze_tree "$1"
    _term_tree "$1"
}
# The Brick lane with its children: a compiler left alone would build on beside the next gate.
trap 'rc=$?; [ -z "${brick_pid:-}" ] || stop_tree "$brick_pid"; for _pp in ${post_pids:-}; do kill "$_pp" 2>/dev/null || true; done; rm -rf "$RCD"; if command -v run_tmp_end >/dev/null 2>&1; then run_tmp_end "$rc"; fi' EXIT
trap 'exit 143' HUP INT TERM
shell_tests_run() {
    sh scripts/gate-shell.sh launcher "$name" "$RCD"
    sh scripts/gate-shell.sh small "$name" "$RCD"
}
shell_run_rc=0 launcher_pid= small_pid=
shell_wait() {
    [ -z "$launcher_pid" ] || wait "$launcher_pid" || shell_run_rc=$?
    [ -z "$small_pid" ] || wait "$small_pid" || shell_run_rc=$?
}
run_rust() {
    if [ "$gate_parallel" -eq 1 ]; then taskset -c "$gate_normal" nice -n "$nice_increment" "$@"
    else nice -n "$nice_increment" "$@"; fi
}
shell_rc() {
    # A skipped suite has no result by design; a selected suite without a complete result never passed.
    if [ "$shell_tests" -eq 0 ]; then echo 0; return; fi
    result=$(cat "$RCD/$1" 2>/dev/null)
    case $result in ''|*[!0-9]*) echo 125 ;; *) echo "$result" ;; esac
}

# Parallel Brick lane: on an exclusive multi-core host with >= 12 GiB RAM (and GATE_SHARD=all or fast1),
# run the Brick build and tests in an isolated target directory alongside nextest and the shell lanes
# after default test compilation finishes, keeping peak RAM bounded under ~15 GB hosts.
brick_needed=0
if [ "$skip_brick" -eq 0 ] && { [ "$shard" = all ] || [ "$shard" = fast1 ]; } && [ "$docs_only" -eq 0 ] && brick_feature; then
    if [ -f src/settings_visibility_snapshot.rs ] || [ "$brick_full" -eq 1 ] || [ "$brick_text" -eq 1 ]; then
        brick_needed=1
    fi
fi
brick_mem_ok=1
if [ -r /proc/meminfo ]; then
    mem_kb=$(awk '/^MemTotal:/ { print $2; exit }' /proc/meminfo 2>/dev/null)
    case $mem_kb in ''|*[!0-9]*) ;; *) [ "$mem_kb" -ge 12582912 ] || brick_mem_ok=0 ;; esac
fi
# brick_small: only the settings-visibility check is selected (one program, two tests of a fraction of a second). Its build
# overlaps the runner too, its tests wait for runner.done. Only with nextest: the cargo fallback runs its tests at once,
# beside the runner, so there the small check stays after it.
brick_small=0
[ "$brick_full" -eq 1 ] || [ "$brick_text" -eq 1 ] || brick_small=1
if [ "$gate_parallel" -eq 1 ] && [ "$brick_needed" -eq 1 ] && { [ "$brick_small" -eq 0 ] || [ "$(gate_runner)" = nextest ]; }; then
    case ${GATE_BRICK_PARALLEL:-auto} in
        0) brick_parallel=0 ;;
        1) brick_parallel=1 ;;
        *) [ "$brick_mem_ok" -eq 1 ] && brick_parallel=1 ;;
    esac
fi
BRICK_LOG=/tmp/gate-brick-$name.log
brick_rc=0 brick_fail=0 brick_started=0 brick_done=0
brick_wait() {
    [ -n "$brick_pid" ] || return 0
    wait "$brick_pid" || brick_rc=$?
    brick_pid=
    bresult=$(cat "$RCD/brick.rc" 2>/dev/null)
    case $bresult in ''|*[!0-9]*) brick_rc=125 ;; *) [ "$bresult" -eq 0 ] || brick_rc=$bresult ;; esac
    brick_started=$(cat "$RCD/brick.start" 2>/dev/null)
    brick_done=$(cat "$RCD/brick.end" 2>/dev/null)
    case $brick_started in ''|*[!0-9]*) brick_started=0 ;; esac
    case $brick_done in ''|*[!0-9]*) brick_done=0 ;; esac
    # Keep Brick output in $BRICK_LOG (never merged into $T) so non-Brick probes cannot parse Brick-only test names.
    cp "$BRICK_LOG" /tmp/gate-brick.log 2>/dev/null || true
    if [ "$brick_rc" -ne 0 ]; then
        echo "gate: parallel Brick stage FAILED (exit $brick_rc; $BRICK_LOG)"
        brick_fail=1
    fi
}

# Deadline and watchdog scenarios run after cargo, in a separate serial tier.
# A retry would conceal a scheduling assumption; a red verdict stays red.
case ${GATE_RUNNER:-auto} in auto|cargo|nextest) ;; *) echo "GATE: unknown GATE_RUNNER (use auto, cargo or nextest)"; exit 2 ;; esac
cores=$gate_cores
# The merge gate runs only some integration suites (a full-tier change: all but the time budgets), but every test program still
# compiles (compile-first). GATE_FULL=1 builds and runs them all.
rust_targets=
# merge_full: scripts/gate-parts.py said "full" (Cargo, the gate's own scripts, the test harness) in a merge gate.
merge_full=0
[ "$tier" != full ] || [ "$parts_ran" -eq 0 ] || merge_full=1
if [ "$tier" = fast ] || [ "$merge_full" -eq 1 ]; then
    rust_targets="--lib --bins"
    for suite in tests/*.rs; do
        [ -f "$suite" ] || continue
        suite=$(basename "$suite" .rs)
        case " $skip " in *" $suite "*) ;; *) rust_targets="$rust_targets --test $suite" ;; esac
    done
    [ "$halves_on" -eq 0 ] || halves_targets
fi
if [ "$gate_parallel" -eq 1 ] || [ -n "$rust_targets" ]; then
    # Finish compilation before watchdogs, and finish default tests before any
    # Brick build can overwrite the unversioned CARGO_BIN_EXE_pocket-ui.
    # The fast tier builds only the programs it runs: compile-first has already checked every other target (examples,
    # the skipped suites), and the nightly run builds them all.
    nice -n "$nice_increment" cargo test $pflag --no-run $rust_targets >"$T" 2>&1 || {
        echo "GATE: compilation FAILED ($T)"; tail -20 "$T"; exit 1;
    }
fi
compiled=$(date +%s)
if [ "$gate_parallel" -eq 1 ] && [ "$shell_tests" -eq 1 ]; then
    echo "gate: parallel on ${GATE_HOST:-host}; Rust CPUs $gate_normal; launcher $gate_launcher; small shells $gate_small"
    taskset -c "$gate_launcher" nice -n "$nice_increment" sh scripts/gate-shell.sh launcher "$name" "$RCD" & launcher_pid=$!
    taskset -c "$gate_small" nice -n "$nice_increment" sh scripts/gate-shell.sh small "$name" "$RCD" & small_pid=$!
elif [ "$gate_parallel" -eq 1 ]; then
    echo "gate: parallel on ${GATE_HOST:-host}; Rust CPUs $gate_normal; no shell suites selected"
else
    echo "gate: serial schedule (no exclusive host, disabled, or insufficient separate cores)"
fi
if [ "$brick_parallel" -eq 1 ]; then
    : >"$BRICK_LOG"
    (
        export POCKETUI_SNAPSHOT_CACHE_DIR="$RCD/snapshots-brick"
        mkdir -p "$POCKETUI_SNAPSHOT_CACHE_DIR"
        date +%s >"$RCD/brick.start"
        brick_stage "$BRICK_LOG"
        echo "$?" >"$RCD/brick.rc"
        date +%s >"$RCD/brick.end"
    ) &
    brick_pid=$!
    echo "gate: parallel Brick lane started (target $brick_target; jobs $brick_jobs; threads $brick_threads; log $BRICK_LOG)"
fi

# Known flaky tests the merge gate leaves to the nightly run (docs/dev/merge-gate.md, "Flaky tests"): GATE_SKIP_TESTS names
# them as nextest prints them after the binary (`eject::tests::x`, `the_way_back_hands_over_y`); GATE_FULL=1 runs them.
flaky_skip=
[ -n "${GATE_FULL:-}" ] || flaky_skip=${GATE_SKIP_TESTS:-}
[ -z "$flaky_skip" ] || echo "gate: left to the nightly run (flaky): $flaky_skip"
# Single tests scripts/gate-parts.py leaves to the nightly run (NIGHTLY_TESTS), skipped the same way.
[ -n "${GATE_FULL:-}" ] || flaky_skip="$flaky_skip${nightly_tests:+ $nightly_tests}"
# Host timing budgets (scripts/host-budgets.txt, 25.11.2026): a time measured on a shared build host is a warning
# (scripts/host-budgets.sh, nightly), never a red gate or release check, in every tier.
apply_host_budgets
cargo_flaky=
for skipped in $flaky_skip; do cargo_flaky="$cargo_flaky --skip $skipped"; done
# shellcheck disable=SC2086  # pflag is one or two words
runner=$(gate_runner)
if [ -n "$nextest_part" ]; then
    if [ "$runner" != nextest ]; then
        echo "GATE: shard $shard (partition count:$nextest_part) requires cargo nextest (got runner=$runner)"
        exit 2
    fi
    if ! cargo nextest --version >/dev/null 2>&1 || [ ! -f .config/nextest.toml ]; then
        echo "GATE: shard $shard (partition count:$nextest_part) requires cargo nextest and .config/nextest.toml"
        exit 2
    fi
fi
case $runner in
    cargo)
        if [ "$docs_only" -eq 1 ]; then
            # Unit tests only: they hold the doc-drift checks (src/doc_checks.rs); no source changed, so cargo has nothing to build.
            run_rust cargo test $pflag --lib --bins -q ${cargo_flaky:+-- $cargo_flaky} >"$T" 2>&1
        elif [ -n "$rust_targets" ]; then
            cargo_skips=$cargo_flaky
            for skipped in $android_skip; do cargo_skips="$cargo_skips --skip ${skipped}::"; done
            # shellcheck disable=SC2086
            run_rust cargo test $pflag $rust_targets -q -- $cargo_skips >>"$T" 2>&1 && run_rust cargo test $pflag --doc -q >>"$T" 2>&1
        else
            run_rust cargo test $pflag -q ${cargo_flaky:+-- $cargo_flaky} >"$T" 2>&1
        fi
        trc=$?
        ;;
    nextest)
        # .config/nextest.toml: exactly ONE retry. A test that passes on the retry is "flaky": listed below, the gate stays
        # green. A test that fails twice makes the gate red. The test threads come from GATE_TEST_THREADS (default: the cores, at most 8).
        nthreads=$cores; [ "$nthreads" -le 8 ] || nthreads=8   # a shared computer: remote-gate.sh passes GATE_TEST_THREADS
        nt=${GATE_TEST_THREADS:-${NEXTEST_TEST_THREADS:-$nthreads}}
        # Beside the small check, one build and nothing else, the runner keeps all its threads.
        if [ "$brick_parallel" -eq 1 ] && [ "$brick_small" -eq 0 ]; then
            case $nt in ''|*[!0-9]*) ;; *) [ "$nt" -le 4 ] || nt=$((nt - 2)) ;; esac
        fi
        export NEXTEST_TEST_THREADS=$nt
        if [ "$docs_only" -eq 1 ]; then ntargets="--lib --bins"; else ntargets=$rust_targets; fi
        # Library tests this change cannot reach wait for the nightly run (gate-parts.py "android").
        nextest_filter=
        for skipped in $android_skip; do nextest_filter="${nextest_filter:+$nextest_filter | }test(~${skipped}::)"; done
        for skipped in $flaky_skip; do nextest_filter="${nextest_filter:+$nextest_filter | }test(=${skipped})"; done
        set --
        if [ -n "$nextest_part" ] && [ "$halves_on" -eq 0 ]; then set -- --partition "count:$nextest_part"; fi
        if [ -n "$nextest_filter" ]; then set -- "$@" -E "not ($nextest_filter)"; fi
        nextest_junit_ws="$PWD/target/nextest/default/junit.xml"
        nextest_junit_td="${CARGO_TARGET_DIR:-$PWD/target}/nextest/default/junit.xml"
        rm -f "$nextest_junit_ws" "$nextest_junit_td"
        run_rust cargo nextest run --cargo-profile "$profile" $ntargets "$nextest_ff" "$@" \
            --status-level retry --final-status-level flaky >"$T" 2>&1
        trc=$?
        print_nextest_slowest "$nextest_junit_ws" "$nextest_junit_td"
        halves_report "$nextest_junit_ws" "$nextest_junit_td"
        if [ "$trc" -eq 0 ] && [ -n "$nextest_part" ]; then
            part_passed=$(sed -n 's/.*tests run: \([0-9][0-9]*\) passed.*/\1/p' "$T" | tail -1)
            case $part_passed in
                ''|*[!0-9]*|0) echo "GATE: nextest partition count:$nextest_part ran 0 tests ($T)"; trc=1 ;;
            esac
        fi
        # nextest doesn't execute Rust documentation examples. Keep the complete gate's doctest protection.
        if [ "$docs_only" -eq 0 ]; then
            if [ "$trc" -eq 0 ] || [ "$nextest_ff" != --fail-fast ]; then
                run_rust cargo test $pflag --doc -q >>"$T" 2>&1 || trc=1
            fi
        fi
        ;;
    *) echo "GATE: unknown GATE_RUNNER (use auto, cargo or nextest)"; exit 2 ;;
esac
runner_done=$(date +%s)
if [ "$nextest_ff" = --fail-fast ] && [ "$trc" -ne 0 ]; then
    : >"$RCD/runner.abort"
    for _bg in "${brick_pid:-}" "${launcher_pid:-}" "${small_pid:-}"; do
        [ -n "$_bg" ] || continue
        stop_tree "$_bg"
    done
    for _bg in "${brick_pid:-}" "${launcher_pid:-}" "${small_pid:-}"; do
        [ -n "$_bg" ] || continue
        wait "$_bg" 2>/dev/null || true
    done
    brick_pid= launcher_pid= small_pid=
    rm -rf "$RCD"
    cp "$T" /tmp/gate-test.log
    echo "gate: fail-fast: nextest failed, skipping remaining stages ($(( $(date +%s) - start )) s)"
    echo "GATE: tests FAILED ($T)"
    grep -E "FAILED|panicked|^error|^ *(TRY 2 )?FAIL " "$T" | head -10
    exit 1
fi
: >"$RCD/runner.done"
# Join watchdogs before the next feature build too: disjoint CPUs do not
# isolate compilation I/O and memory pressure. Timing remains alone afterward.
if [ "$gate_parallel" -eq 1 ]; then shell_wait; fi
[ "$shell_run_rc" -eq 0 ] || trc=1
# Post-runner non-Brick lanes (JVM file-reader companion, German/Spanish snapshot matrix, text lane,
# Android handheld navigation explorer): all read-only default-feature checks. Run them in parallel
# after the main runner finishes (when host cores and memory allow), then collect logs and exit codes
# in deterministic order before any serial Brick build can touch CARGO_BIN_EXE_pocket-ui.
post_parallel=0
case ${GATE_POST_PARALLEL:-auto} in
    0) post_parallel=0 ;;
    1) post_parallel=1 ;;
    *) [ "$gate_cores" -ge 4 ] && [ "$cheap_mem_ok" -eq 1 ] && post_parallel=1 ;;
esac
run_post_jvm() {
    _log=$1 _msg=$2 _rcf=$3 _jrc=0
    (unset JAVA_READER_ONLY; run_rust bash scripts/android/test/file-reader-rule.sh --if-available) >"$_log" 2>&1 || _jrc=$?
    case $_jrc in
        0)  printf '%s\n' "gate: JVM file-reader companion passed" >"$_msg"; echo 0 >"$_rcf" ;;
        77) printf '%s\n' "gate: JVM file-reader companion SKIPPED: no compatible JVM host; Java platform probes were not run" >"$_msg"; echo 0 >"$_rcf" ;;
        *)  printf '%s\n' "gate: JVM file-reader companion FAILED ($T)" >"$_msg"; echo 1 >"$_rcf" ;;
    esac
}
run_post_i18n() {
    _log=$1 _msg=$2 _rcf=$3 _irc=0
    nice -n "$nice_increment" cargo test $pflag --test i18n_snapshots -q -- --include-ignored \
        every_string_in_the_german_snapshots_is_translated_or_a_name \
        every_string_in_the_spanish_snapshots_is_translated_or_a_name >"$_log" 2>&1 || _irc=$?
    : >"$_msg"
    echo "$_irc" >"$_rcf"
}
run_post_text() {
    _log=$1 _msg=$2 _rcf=$3 _tlrc=0 _t0=$(date +%s)
    : >"$_log"; : >"$_msg"
    # libtest ORs the names and passes a binary without a match: every named check must still exist (a rename would
    # drop it unseen). --list runs nothing.
    # shellcheck disable=SC2086
    _tlist=$(nice -n "$nice_increment" cargo test $pflag $text_targets -q -- --ignored --list $text_tests 2>&1) \
        || { _tlrc=1; printf '%s\n' "$_tlist" >>"$_log"; }
    _tmiss=
    for _t in $text_tests; do printf '%s\n' "$_tlist" | grep -q "^$_t: test\$" || _tmiss="$_tmiss $_t"; done
    if [ "$_tlrc" -eq 0 ] && [ -n "$_tmiss" ]; then
        printf '%s\n' "GATE: text lane: no test named$_tmiss (scripts/gate-parts.py TEXT_LANE_TESTS)" >>"$_msg"
        _tlrc=1
    fi
    # shellcheck disable=SC2086  # pflag, the targets and the test names are words
    [ "$_tlrc" -ne 0 ] || nice -n "$nice_increment" cargo test $pflag $text_targets -q -- --ignored $text_tests >>"$_log" 2>&1 || _tlrc=1
    _ts=$(( $(date +%s) - _t0 ))
    printf '%s\n' "gate: text lane ($why_text): release text checks $_ts s$([ "$_tlrc" -eq 0 ] || echo ", RED")" >>"$_msg"
    echo "$_tlrc" >"$_rcf"
}
run_post_nav() {
    _log=$1 _msg=$2 _rcf=$3 _nvrc=0 _n0=$(date +%s)
    : >"$_log"; : >"$_msg"
    # The name must still exist (an --exact filter that matches nothing passes); --list runs nothing.
    # shellcheck disable=SC2086  # pflag is words
    _nlist=$(nice -n "$nice_increment" cargo test $pflag --test nav_explorer -q -- --ignored --list --exact "$nav_test" 2>&1) \
        || { _nvrc=1; printf '%s\n' "$_nlist" >>"$_log"; }
    if [ "$_nvrc" -eq 0 ] && ! printf '%s\n' "$_nlist" | grep -q "^$nav_test: test\$"; then
        printf '%s\n' "GATE: Android navigation: no test named $nav_test (scripts/gate-parts.py NAV_ANDROID_TEST)" >>"$_msg"
        _nvrc=1
    fi
    # shellcheck disable=SC2086
    [ "$_nvrc" -ne 0 ] || nice -n "$nice_increment" cargo test $pflag --test nav_explorer -q -- --ignored --exact "$nav_test" >>"$_log" 2>&1 || _nvrc=1
    printf '%s\n' "gate: Android navigation ($why_nav): explorer case $(( $(date +%s) - _n0 )) s$([ "$_nvrc" -eq 0 ] || echo ", RED")" >>"$_msg"
    echo "$_nvrc" >"$_rcf"
}
text_lane_s=0
if [ "$trc" -eq 0 ] && [ "$docs_only" -eq 0 ]; then
    post_lanes=
    post_jvm=0 post_i18n=0 post_text=0 post_nav=0
    if [ -f scripts/android/test/file-reader-rule.sh ]; then post_jvm=1; post_lanes="$post_lanes jvm"; fi
    if [ "$i18n_matrix" -eq 1 ] && [ -f tests/i18n_snapshots.rs ]; then post_i18n=1; post_lanes="$post_lanes i18n"; fi
    text_targets=
    if [ "$text_lane" -eq 1 ]; then
        for suite in $text_suites; do text_targets="$text_targets --test $suite"; done
        if [ -n "$text_targets" ] && [ -n "$text_tests" ]; then post_text=1; post_lanes="$post_lanes text"; fi
    fi
    if [ "${nav_android:-0}" -eq 1 ] && [ -n "$nav_test" ]; then post_nav=1; post_lanes="$post_lanes nav"; fi
    if [ -n "$post_lanes" ]; then
        if [ "$post_parallel" -eq 1 ]; then
            post_pids=
            [ "$post_jvm" -ne 1 ]  || { run_post_jvm  "$RCD/post-jvm.log"  "$RCD/post-jvm.msg"  "$RCD/post-jvm.rc"  & post_pids="$post_pids $!"; }
            [ "$post_i18n" -ne 1 ] || { run_post_i18n "$RCD/post-i18n.log" "$RCD/post-i18n.msg" "$RCD/post-i18n.rc" & post_pids="$post_pids $!"; }
            [ "$post_text" -ne 1 ] || { run_post_text "$RCD/post-text.log" "$RCD/post-text.msg" "$RCD/post-text.rc" & post_pids="$post_pids $!"; }
            [ "$post_nav" -ne 1 ]  || { run_post_nav  "$RCD/post-nav.log"  "$RCD/post-nav.msg"  "$RCD/post-nav.rc"  & post_pids="$post_pids $!"; }
            for _pp in $post_pids; do
                wait "$_pp" || trc=1
            done
            post_pids=
        else
            [ "$post_jvm" -ne 1 ]  || run_post_jvm  "$RCD/post-jvm.log"  "$RCD/post-jvm.msg"  "$RCD/post-jvm.rc"
            [ "$post_i18n" -ne 1 ] || run_post_i18n "$RCD/post-i18n.log" "$RCD/post-i18n.msg" "$RCD/post-i18n.rc"
            [ "$post_text" -ne 1 ] || run_post_text "$RCD/post-text.log" "$RCD/post-text.msg" "$RCD/post-text.rc"
            [ "$post_nav" -ne 1 ]  || run_post_nav  "$RCD/post-nav.log"  "$RCD/post-nav.msg"  "$RCD/post-nav.rc"
        fi
        for _pl in $post_lanes; do
            [ ! -s "$RCD/post-$_pl.log" ] || cat "$RCD/post-$_pl.log" >>"$T"
            [ ! -s "$RCD/post-$_pl.msg" ] || cat "$RCD/post-$_pl.msg"
            _prc=$(cat "$RCD/post-$_pl.rc" 2>/dev/null)
            case $_prc in 0) ;; *) trc=1 ;; esac
        done
    fi
fi
brick_serial_started=$(date +%s)
# The ordinary library tier covers every captured public controller. The private
# Brick feature must run the SAME corpus too: otherwise a default gate can miss an
# ID collision that only changes the built-in Brick's F keys. Fixture gate trees and
# public exports without this feature keep their ordinary integration tier.
if [ "$shard" = main ] || [ "$shard" = main1 ]; then
    echo "gate: shard $shard: the Brick corpus and UI walk run in the brick shard (GATE_SHARD=brick, same commit)"
elif [ "$skip_brick" -eq 1 ]; then
    echo "gate: shard $shard: the Brick corpus and UI walk run in the fast-brick shard (GATE_SHARD=fast-brick, same commit)"
elif [ "$brick_parallel" -eq 0 ] && [ "$trc" -eq 0 ]; then
    : >"$BRICK_LOG"
    brick_stage "$BRICK_LOG" || brick_fail=1
    cp "$BRICK_LOG" /tmp/gate-brick.log 2>/dev/null || true
fi
if [ "$brick_parallel" -eq 1 ]; then
    brick_wait
else
    brick_started=$brick_serial_started
    brick_done=$(date +%s)
fi
# No timing assertion runs while a lane or its compiler may still be active.
timing_started=$(date +%s)
# Timing cases must measure a real renderer, not a stored static layout probe.
unset POCKETUI_SNAPSHOT_CACHE_DIR
# The ignored timing tier is mandatory for both cargo and nextest. It gets one
# attempt, one test thread, and runs after compilation; failure stays red.
if [ -z "${GATE_FULL:-}" ] && { [ "$tier" = fast ] || [ "$merge_full" -eq 1 ]; }; then
    :   # the timing tier runs nightly and before a release (GATE_FULL=1)
elif [ "$trc" -eq 0 ] && [ "$brick_fail" -eq 0 ] && [ "$shell_run_rc" -eq 0 ]; then
    if [ "$docs_only" -eq 1 ]; then timing_targets="--lib --bins"; else timing_targets=; fi
    nice -n "$nice_increment" sh scripts/test-timing.sh "$profile" $timing_targets >>"$T" 2>&1 || trc=1
elif [ "$shell_run_rc" -ne 0 ]; then
    echo "gate: timing not started: shell coordinator did not finish cleanly"
    trc=1
fi
timing_done=$(date +%s)
# Platform checks already passed in the compile-first stage.
prc_platforms=0
tdone=$(date +%s)
sdone=$tdone
if [ "$shell_tests" -eq 1 ] && [ "$gate_parallel" -eq 0 ]; then
    # Supervise a child even in the serial tier: an interrupted coordinator must
    # not turn missing exit-code files into success.
    shell_tests_run & shell_pid=$!
    wait "$shell_pid" || shell_run_rc=$?
    sdone=$(date +%s)
fi
shell_bounds=$(python3 - "$RCD" <<'BOUNDS'
from pathlib import Path
import sys
root=Path(sys.argv[1])
try:
    starts=[int((root/f"{lane}.start").read_text()) for lane in ("launcher","small")]
    ends=[int((root/f"{lane}.end").read_text()) for lane in ("launcher","small")]
    if any(end < start for start,end in zip(starts,ends)): raise ValueError("negative interval")
    print(f"shell_started={min(starts)} shell_finished={max(ends)} shell_bounds_ok=1")
except (OSError,ValueError):
    # Missing result files are reported below; no fabricated positive duration.
    print("shell_started=0 shell_finished=0 shell_bounds_ok=0")
BOUNDS
) || exit 1
eval "$shell_bounds"
if [ "$shell_bounds_ok" -ne 1 ] && [ "$shell_run_rc" -eq 0 ] && [ "$shell_tests" -eq 1 ]; then shell_run_rc=125; fi
lrc=$(shell_rc l) vrc=$(shell_rc v) crc=$(shell_rc c) prc=$(shell_rc p) qrc=$(shell_rc q) grc=$(shell_rc g) frc=$(shell_rc f) brc=$(shell_rc b) pprc=$(shell_rc pp)
cache_rc=0
if [ -f "$RCD/snapshots/stats.jsonl" ]; then
    cp "$RCD/snapshots/stats.jsonl" "/tmp/gate-snapshots-$name.jsonl" || cache_rc=1
    python3 - "$RCD/snapshots/stats.jsonl" <<'CACHE' || cache_rc=1
import json, sys
rows = [json.loads(line) for line in open(sys.argv[1])]
hits = sum(bool(row.get("hit")) for row in rows)
print(f"gate: shared snapshots {len(rows)} requests, {hits} reused, {len(rows)-hits} renderer starts")
CACHE
fi
rm -rf "$RCD"
end=$(date +%s)
cp "$T" /tmp/gate-test.log
if [ "$shell_tests" -eq 1 ]; then
    cp "$L" /tmp/gate-launcher.log
    cp "$V" /tmp/gate-verify.log
fi
if [ "$shell_tests" -eq 1 ]; then
    echo "gate: profile $profile; tests $((tdone - start)) s, shell tests (launcher etc.) $((shell_finished - shell_started)) s$([ -n "$why_shell" ] && echo "; run because of $why_shell"), total $((end - start)) s"
else
    echo "gate: profile $profile; tests $((tdone - start)) s, total $((end - start)) s"
fi
echo "gate: tier $tier; compile $((compiled - start)) s; compile-first $((compile_check_done - compile_check_started)) s"
if [ -n "$nextest_part" ]; then
    echo "gate: shard $shard; nextest partition count:$nextest_part"
fi
if [ "$brick_parallel" -eq 1 ]; then
    echo "gate: stages runner+doc $((runner_done - start)) s, brick corpus+UI $((brick_done - brick_started)) s, serial timing $((timing_done - timing_started)) s, platforms $((tdone - timing_done)) s, shells $((shell_finished - shell_started)) s, join before timing $((timing_started - runner_done)) s (brick parallel)"
else
    echo "gate: stages runner+doc $((runner_done - start)) s, brick corpus+UI $((brick_done - brick_started)) s, serial timing $((timing_done - timing_started)) s, platforms $((tdone - timing_done)) s, shells $((shell_finished - shell_started)) s, join before Brick $((brick_started - runner_done)) s"
fi
python3 - "$gate_parallel" "$gate_normal" "$gate_launcher" "$gate_small" "$start" "$runner_done" "$brick_started" "$brick_done" "$shell_started" "$shell_finished" "$timing_started" "$timing_done" "$tdone" <<'WINDOWS' || exit 1
import json, os, sys
parallel, normal, launcher, small = sys.argv[1:5]
start, runner, brick_start, brick, shell_start, shell_end, timing_start, timing_end, platforms = map(int, sys.argv[5:])
print("gate: schedule " + json.dumps({"mode": "parallel" if parallel == "1" else "serial", "host": os.environ.get("GATE_HOST", "host"), "cpus": {"rust": normal, "launcher": launcher, "small": small}, "windows": {"runner": [start, runner], "brick": [brick_start, brick], "shells": [shell_start, shell_end], "timing": [timing_start, timing_end], "platforms": [timing_end, platforms]}}))
WINDOWS
if [ "$docs_only" -eq 1 ]; then
    echo "gate: SKIPPED integration tests: only documents changed ($(echo "$changed" | wc -l) files, none read by the Rust build or the manual); unit tests with the doc checks ran"
fi
if [ "$shell_tests" -eq 0 ]; then
    echo "gate: SKIPPED launcher and other shell tests: nothing under deploy/ or scripts/ and no licence text changed (GATE_FULL=1 runs everything)"
fi

fail=0
if [ "$cache_rc" -ne 0 ]; then
  echo "GATE: snapshot cache accounting FAILED"
  fail=1
fi
if [ "$shell_run_rc" -ne 0 ]; then
  echo "GATE: shell test coordinator FAILED (exit $shell_run_rc; incomplete run)"
  fail=1
fi
if [ $trc -ne 0 ]; then
  echo "GATE: tests FAILED ($T)"
  grep -E "FAILED|panicked|^error|^ *(TRY 2 )?FAIL " "$T" | head -10
  fail=1
fi
if [ "$brick_fail" -ne 0 ]; then
  echo "GATE: Brick tests FAILED ($BRICK_LOG)"
  grep -E "FAILED|panicked|^error|^ *(TRY 2 )?FAIL " "$BRICK_LOG" | head -10
  fail=1
fi
if [ $prc_platforms -ne 0 ]; then
  echo "GATE: platform check FAILED ($platforms_log)"
  head -20 "$platforms_log"
  fail=1
elif [ -s "$platforms_log" ] && [ "$docs_only" -eq 0 ]; then
  sed 's/^check-platforms:/gate:/' "$platforms_log"
fi
if [ $lrc -ne 0 ]; then
  echo "GATE: launcher tests FAILED ($L)"
  tail -5 "$L"
  fail=1
fi
if [ $vrc -ne 0 ]; then
  echo "GATE: verify-device tests FAILED ($V)"
  tail -5 "$V"
  fail=1
fi
if [ $crc -ne 0 ]; then
  echo "GATE: core-licence check tests FAILED ($C)"
  tail -5 "$C"
  fail=1
fi
if [ $prc -ne 0 ]; then
  echo "GATE: package tests FAILED ($P)"
  grep FAIL "$P" | head -5
  fail=1
fi
if [ $qrc -ne 0 ]; then
  echo "GATE: grub-quiet tests FAILED ($Q)"
  grep FAIL "$Q" | head -5
  fail=1
fi
if [ $grc -ne 0 ]; then
  echo "GATE: image grub.cfg check tests FAILED ($G)"
  grep FAIL "$G" | head -5
  fail=1
fi
if [ $frc -ne 0 ]; then
  echo "GATE: FAT install / SD image boot hook tests FAILED ($F)"
  grep FAIL "$F" | head -5
  fail=1
fi
if [ $brc -ne 0 ]; then
  echo "GATE: Brick card tests FAILED (/tmp/gate-brick-card-$name.log)"
  grep -E "^FAIL|stopped early" "/tmp/gate-brick-card-$name.log" | head -5
  fail=1
fi
if [ $pprc -ne 0 ]; then
  echo "GATE: PaperPlane tests FAILED (/tmp/gate-paperplane-$name.log)"
  tail -15 "/tmp/gate-paperplane-$name.log"
  fail=1
fi
# Tests that failed once and passed on the retry (nextest runner): green, but listed, so they get fixed.
flaky=$(grep -hE '^ *FLAKY ' "$T" "$BRICK_LOG" 2>/dev/null | sed 's/^ *FLAKY *[0-9]*\/[0-9]* *\[[^]]*\] *([^)]*) *//' | sort -u)
if [ -n "$flaky" ]; then
  echo "gate: flaky (failed once, passed on the one retry): $(echo "$flaky" | wc -l)"
  echo "$flaky" | sed 's/^/gate:   flaky: /'
fi
[ $fail -eq 0 ] || exit 1
if [ "$runner" = nextest ]; then
    summary=$(sed -n 's/.*tests run: \([0-9][0-9]*\) passed.*/\1 passed/p' "$T" | tail -1)
else
    summary=$(awk '/^test result: ok\./ { n += $4 } END { print n " passed" }' "$T" $([ -f "$BRICK_LOG" ] && printf '%s' "$BRICK_LOG"))
fi
echo "GATE: ok (${summary:-tests passed})"
