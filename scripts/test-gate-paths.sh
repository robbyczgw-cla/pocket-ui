#!/bin/sh
# Exercise the real gate's path selection in an isolated tree, with stand-in cargo and shell suites. No builds.
set -eu
# The fixtures decide every selection themselves: a caller's GATE_* settings (GATE_FULL=1, GATE_BASE, a runner or profile
# choice, a train's CPU plan) must not change what they prove.
for gate_variable in $(env | sed -n 's/^\(GATE_[A-Za-z0-9_]*\)=.*/\1/p'); do unset "$gate_variable"; done
export GATE_EXCLUSIVE=0
ROOT=$(cd "$(dirname "$0")/.." && pwd)
T=$(mktemp -d "${TMPDIR:-/tmp}/gate-paths.XXXXXX")
trap 'rm -rf "$T"' EXIT HUP INT TERM
mkdir -p "$T/tree/scripts/nested/helpers" "$T/bin" "$T/logs"
# Relocate logs and isolate executable lookup; the gate's selection and execution otherwise run unchanged.
sed -e "s|/tmp/gate-|$T/logs/gate-|g" \
    -e 's|^export PATH=.*|export PATH="$GATE_FIXTURE_BIN:$PATH"|' \
    "$ROOT/scripts/gate.sh" >"$T/tree/scripts/gate.sh"
cp "$ROOT/scripts/check-compile.sh" "$T/tree/scripts/check-compile.sh"
printf "[features]\n" >"$T/tree/Cargo.toml"
cp "$ROOT/scripts/test-timing.sh" "$T/tree/scripts/test-timing.sh"
cp "$ROOT/scripts/gate-select.py" "$T/tree/scripts/gate-select.py"
cp "$ROOT/scripts/gate-parts.py" "$T/tree/scripts/gate-parts.py"
cp "$ROOT/scripts/gate-cpus.py" "$T/tree/scripts/gate-cpus.py"
sed "s|/tmp/gate-|$T/logs/gate-|g" "$ROOT/scripts/gate-shell.sh" >"$T/tree/scripts/gate-shell.sh"
# What a listing of tests/button_layout.rs answers: the tests of the copy in the tree this runs in (the real file), by module.
cat >"$T/bin/list-button-layout" <<'LISTING'
#!/bin/sh
all=$(awk '/^mod [a-z_]+ [{]/ { a = $2 "::"; b = "" } /^    mod [a-z_]+ [{]/ { b = $2 "::" } /^}/ { a = b = "" }
    /#\[test\]/ { t = 1 } t && match($0, /fn [a-z0-9_]+\(/) { print a b substr($0, RSTART + 3, RLENGTH - 4); t = 0 }' tests/button_layout.rs)
case $* in
    *the_saved_slider_choice*) printf '%s\n' "$all" | grep '^brick_hw::tests::the_saved_slider_choice_reaches_the_card_watcher$' ;;
    *input_corpus_tests::*) printf '%s\n' "$all" | grep '^input_corpus_tests::' ;;
esac | case $* in *nextest*) sed 's/^/pocket-ui::button_layout /' ;; *) sed 's/$/: test/' ;; esac
LISTING
chmod +x "$T/bin/list-button-layout"
cat >"$T/bin/cargo" <<'CARGO'
#!/bin/sh
printf '%s\n' "$*" >>"$GATE_FIXTURE_CARGO"
case " $* " in *" --features brick --test button_layout -q -- --list "*) exec list-button-layout "$@" ;; esac
[ -z "${POCKETUI_TEST_QUICK:-}" ] || printf '%s\n' "$*" >>"$GATE_FIXTURE_CARGO.quick"
[ -z "${POCKETUI_TEST_ALL_LANGS:-}" ] || printf '%s\n' "$*" >>"$GATE_FIXTURE_CARGO.alllangs"
case " $* " in *" -- --ignored --list every_snapshot_state_names_the_page_it_painted "*)
    for t in every_snapshot_state_names_the_page_it_painted every_state_renders_at_960x544_without_panicking every_page_on_a_handheld_without_wifi \
        every_language_in_large_text_on_every_panel_size_nothing_overlaps_or_runs_off_the_picture; do
        [ "$t" = "${GATE_FIXTURE_TEXT_LANE_MISSING:-}" ] || echo "$t: test"; done; exit 0 ;;
esac
case " $* " in *" -- --ignored every_snapshot_state_names_the_page_it_painted "*) [ "${GATE_FIXTURE_TEXT_LANE_FAIL:-0}" = 0 ] || exit 1 ;; esac
case " $* " in *" --test nav_explorer -q -- --ignored --list --exact "*)
    [ -n "${GATE_FIXTURE_NAV_MISSING:-}" ] || echo "quick_settings_power_menu_pause_menu_and_update_card_in_android_s_handheld_view: test"; exit 0 ;;
esac
case " $* " in *" --test nav_explorer -q -- --ignored --exact "*) [ "${GATE_FIXTURE_NAV_FAIL:-0}" = 0 ] || exit 1 ;; esac
case " $* " in *"check "*) [ "${GATE_FIXTURE_COMPILE_FAIL:-0}" = 0 ] || exit 1 ;; esac
case " $* " in *" doc_checks:: "*) [ "${GATE_FIXTURE_DOC_FAIL:-0}" = 0 ] || exit 1 ;; esac
case " $* " in *" manual:: "*) [ "${GATE_FIXTURE_MANUAL_FAIL:-0}" = 0 ] || exit 1 ;; esac
case " $* " in *" notice:: "*) [ "${GATE_FIXTURE_NOTICE_FAIL:-0}" = 0 ] || exit 1 ;; esac
case " $* " in *" i18n:: "*) [ "${GATE_FIXTURE_I18N_FAIL:-0}" = 0 ] || exit 1 ;; esac
case " $* " in *" app_community:: "*) [ "${GATE_FIXTURE_COMMUNITY_FAIL:-0}" = 0 ] || exit 1 ;; esac
case " $* " in *" report::tests::contact_address_is_the_same_everywhere "*) [ "${GATE_FIXTURE_REPORT_FAIL:-0}" = 0 ] || exit 1 ;; esac
case " $* " in *" timing_ "*) [ "${GATE_FIXTURE_TIMING_FAIL:-0}" = 0 ] || exit 1 ;; esac
case " $* " in *" doc_checks:: "*) if [ "${GATE_FIXTURE_DOC_EMPTY:-0}" = 1 ]; then echo 'test result: ok. 0 passed'; exit 0; fi ;; esac
case " $* " in *" manual:: "*) if [ "${GATE_FIXTURE_MANUAL_EMPTY:-0}" = 1 ]; then echo 'test result: ok. 0 passed'; exit 0; fi ;; esac
case " $* " in *" notice:: "*) if [ "${GATE_FIXTURE_NOTICE_EMPTY:-0}" = 1 ]; then echo 'test result: ok. 0 passed'; exit 0; fi ;; esac
case " $* " in *" i18n:: "*) if [ "${GATE_FIXTURE_I18N_EMPTY:-0}" = 1 ]; then echo 'test result: ok. 0 passed'; exit 0; fi ;; esac
case " $* " in *" app_community:: "*) if [ "${GATE_FIXTURE_COMMUNITY_EMPTY:-0}" = 1 ]; then echo 'test result: ok. 0 passed'; exit 0; fi ;; esac
case " $* " in *" report::tests::contact_address_is_the_same_everywhere "*) if [ "${GATE_FIXTURE_REPORT_EMPTY:-0}" = 1 ]; then echo 'test result: ok. 0 passed'; exit 0; fi ;; esac
case " $* " in *" --features brick "*) if [ "${GATE_FIXTURE_BRICK_EMPTY:-0}" = 1 ]; then echo 'test result: ok. 0 passed'; exit 0; fi ;; esac
case " $* " in *" --features brick --test brick_settings_walk "*) [ "${GATE_FIXTURE_BRICK_FAIL:-0}" = 0 ] || exit 1 ;; esac
case " $* " in *" --test text_size textfit_brick_031_ "*) [ "${GATE_FIXTURE_BRICK_TEXT_FAIL:-0}" = 0 ] || exit 1 ;; esac
case " $* " in *" --test nav_explorer -q -- brick "*) [ "${GATE_FIXTURE_BRICK_NAV_FAIL:-0}" = 0 ] || exit 1 ;; esac
case " $* " in *" --test long_titles info_titles_031_ "*) [ "${GATE_FIXTURE_INFO_TITLE_FAIL:-0}" = 0 ] || exit 1 ;; esac
if [ "${GATE_FIXTURE_TIMING_EMPTY:-0}" = 1 ]; then
    case " $* " in *" timing_ "*) echo 'test result: ok. 0 passed'; exit 0 ;; esac
fi
echo 'test result: ok. 1 passed'
CARGO
chmod +x "$T/bin/cargo"
# Prevent core count or caller settings from changing the scheduling of this selection test.
printf '#!/bin/sh\necho 1\n' >"$T/bin/nproc"
chmod +x "$T/bin/nproc"
for suite in deploy/test-run-pocket-ui.sh scripts/test-verify-device.sh scripts/test-check-core-licences.sh \
    deploy/package/test-package.sh deploy/test-grub-quiet.sh scripts/image/test-grub-checks.sh scripts/image/test-bios-checks.sh scripts/test-check-release-tree.sh scripts/image/test-rocknix-source.sh scripts/image/test-h700-pins.sh scripts/image/test-storage-budget.sh deploy/fat/test-hook.sh \
    deploy/image/test-mount-storage.sh scripts/image/test-first-boot-sim.sh deploy/darkos/test-make-port.sh; do
    mkdir -p "$T/tree/$(dirname "$suite")"
    cat >"$T/tree/$suite" <<'SUITE'
#!/bin/sh
printf '%s\n' "$0" >>"$GATE_FIXTURE_CALLS"
case $0 in */test-package.sh) [ "${GATE_FIXTURE_FAIL:-0}" = 0 ] || exit 1 ;; esac
SUITE
done
for suite in scripts/image/test-receipts.py scripts/test-device-portability.py scripts/test-device-transfer.py scripts/android/test-release-check.py scripts/test-package-complete.py; do
    mkdir -p "$T/tree/$(dirname "$suite")"
    cat >"$T/tree/$suite" <<'PYTEST'
import os, sys
with open(os.environ['GATE_FIXTURE_CALLS'], 'a') as calls:
    calls.write(sys.argv[0] + '\n')
if os.environ.get('GATE_FIXTURE_DEVICE_FAIL') == os.path.basename(sys.argv[0]):
    sys.exit(1)
PYTEST
done
cat >"$T/tree/scripts/test-paperplane.py" <<'PPINIT'
import sys
cls = sys.argv[1] if len(sys.argv) > 1 else "all"
print(f"test_game_saves_before_the_session_ends (__main__.{cls}) ... ok\nRan 1 test in 0.001s\n\nOK")
PPINIT
# A transitive shell helper must keep the Rust source it names in the shell test set.
printf '# helper reads src/hostsys.rs\n' >"$T/tree/scripts/nested/helpers/check.sh"
printf '# helper reads tests/shell_input.rs\n' >>"$T/tree/scripts/nested/helpers/check.sh"
export GATE_FIXTURE_BIN="$T/bin" TMPDIR="$T"
export GATE_FIXTURE_CARGO="$T/cargo" GATE_FIXTURE_CALLS="$T/calls"
pass=0
# check LABEL SHELL_CALLS TIER PATHS [GATE_FULL] [BAD_PACKAGE]; TIER: docs (short path), fast (merge gate) or full.
check() {
    label=$1 want_shell=$2 want_tier=$3 paths=$4 full=${5:-} bad_package=${6:-0}
    : >"$T/cargo"; : >"$T/calls"
    printf '%s\n' "$paths" >"$T/tree/.gate-changed"
    rc=0
    GATE_FULL="$full" GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate GATE_FIXTURE_FAIL="$bad_package" \
        sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
    actual_shell=$(wc -l <"$T/calls" | tr -d ' ')
    if grep -q -- ' manual:: ' "$T/cargo" && ! grep -q -- '--no-run' "$T/cargo"; then actual_tier=manual
    elif grep -q -- 'doc_checks::' "$T/cargo"; then actual_tier=docs
    elif grep -q -- '--no-run' "$T/cargo"; then actual_tier=fast
    else actual_tier=full; fi
    expected_rc=0
    [ "$want_shell" = 0 ] || [ "$bad_package" = 0 ] || expected_rc=1
    if [ "$actual_shell" != "$want_shell" ] || [ "$actual_tier" != "$want_tier" ] || [ "$rc" != "$expected_rc" ]; then
        echo "FAIL $label: shell=$actual_shell tier=$actual_tier exit=$rc (wanted $want_shell $want_tier $expected_rc)"
        cat "$T/out"
        exit 1
    fi
    case $want_tier in
    docs)
        for filter in doc_checks:: i18n:: app_community:: report::tests::contact_address_is_the_same_everywhere; do
            grep -q -- " $filter " "$T/cargo" || { echo "FAIL short path lost $filter"; cat "$T/cargo"; exit 1; }
        done
        if grep -q timing_ "$T/cargo"; then echo 'FAIL short path ran player timing tests'; exit 1; fi
        calls=5 ;;
    manual)
        for filter in doc_checks:: document_check:: manual:: notice:: i18n::; do
            grep -q -- " $filter " "$T/cargo" || { echo "FAIL manual lane lost $filter"; cat "$T/cargo"; exit 1; }
        done
        if grep -qE -- 'timing_|check |--no-run' "$T/cargo"; then echo 'FAIL manual lane ran compile-first, integration build or timing tests'; cat "$T/cargo"; exit 1; fi
        calls=6 ;;
    fast)
        # Compile everything, then unit + selected integration tests and doctests; the timing tier is nightly.
        if grep -q timing_ "$T/cargo"; then echo "FAIL $label: fast tier ran the timing tier"; exit 1; fi
        grep -q -- '--lib --bins' "$T/cargo" && grep -q -- '--doc' "$T/cargo" || { echo "FAIL $label: fast tier lost unit tests or doctests"; exit 1; }
        # Plus the Android navigation case where the paths pick it (gate-parts.py NAV_ANDROID; a gate script change does).
        nav=$(grep -c -- '--test nav_explorer -q -- --ignored' "$T/cargo" || true)
        [ "$nav" = 0 ] || [ "$nav" = 2 ] || { echo "FAIL $label: the Android navigation case ran $nav times"; cat "$T/cargo"; exit 1; }
        calls=$((4 + nav)) ;;
    full)
        grep -q 'timing_ -- --ignored --test-threads=1' "$T/cargo" || { echo 'FAIL timing tier missing'; exit 1; }
        # A complete gate chosen by its paths also runs the Android navigation case (05.12.2026: its name check and its run);
        # GATE_FULL=1 (nightly, release check) leaves it to the release extras, which run it with the whole explorer.
        nav=$(grep -c -- '--test nav_explorer -q -- --ignored' "$T/cargo" || true)
        [ "$nav" = 0 ] || [ "$nav" = 2 ] || { echo "FAIL $label: the Android navigation case ran $nav times"; cat "$T/cargo"; exit 1; }
        calls=$((3 + nav)) ;;
    esac
    [ "$(wc -l <"$T/cargo")" -eq "$calls" ] || { echo "FAIL $label: timing tier retried or regular tests skipped"; cat "$T/cargo"; exit 1; }
    pass=$((pass + 1))
    echo "ok $label"
}
# A broken example must stop before codegen, tests or shell workers.
: >"$T/cargo"; : >"$T/calls"
printf '%s\n' src/main.rs >"$T/tree/.gate-changed"
GATE_FIXTURE_COMPILE_FAIL=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 && { echo 'FAIL broken compilation passed'; exit 1; }
grep -q 'GATE: compile-first FAILED' "$T/out" && [ "$(wc -l <"$T/cargo")" -eq 1 ] && [ ! -s "$T/calls" ] || { cat "$T/out"; exit 1; }
pass=$((pass + 1))
echo 'ok compile error stops before tests or shell lanes'
# The cheap checks of scripts/preflight.sh run right after the compile stage and before the long test build; a red one stops there.
sed 's|^export PATH=.*|export PATH="$GATE_FIXTURE_BIN:$PATH"|' "$ROOT/scripts/preflight.sh" >"$T/tree/scripts/preflight.sh"
printf 'import sys\nsys.exit(0)\n' >"$T/tree/scripts/i18n-extract.py"
: >"$T/cargo"; : >"$T/calls"
printf '%s\n' src/main.rs >"$T/tree/.gate-changed"
GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo 'FAIL gate with the cheap checks'; cat "$T/out"; exit 1; }
cheap_at=$(grep -n -- 'doc_checks::' "$T/cargo" | head -1 | cut -d: -f1)
build_at=$(grep -n -- '--no-run' "$T/cargo" | head -1 | cut -d: -f1)
[ -n "$cheap_at" ] && [ -n "$build_at" ] && [ "$cheap_at" -lt "$build_at" ] || { echo 'FAIL cheap checks do not run before the test build'; cat "$T/cargo"; exit 1; }
grep -q 'gate: cheap checks ok' "$T/out" || { echo 'FAIL cheap checks not reported'; cat "$T/out"; exit 1; }
for filter in doc_checks:: document_check:: manual:: i18n::; do grep -q -- " $filter " "$T/cargo" || { echo "FAIL the gate lost the cheap check $filter"; exit 1; }; done
pass=$((pass + 1))
echo 'ok cheap checks run right after the compile stage'
: >"$T/cargo"; : >"$T/calls"
GATE_FIXTURE_DOC_FAIL=1 GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 && { echo 'FAIL a red cheap check passed the gate'; exit 1; }
grep -q 'GATE: cheap checks FAILED' "$T/out" && ! grep -q -- '--no-run' "$T/cargo" && [ ! -s "$T/calls" ] || { echo 'FAIL a red cheap check must stop before the test build and the shell lanes'; cat "$T/out"; cat "$T/cargo"; exit 1; }
pass=$((pass + 1))
echo 'ok a red cheap check stops the gate before the long build'
# The fast checks (19.11.2026): a red translation audit or reader inventory stops the gate before the first cargo call.
printf 'import sys\nprint("Reader changed: x")\nsys.exit(1)\n' >"$T/tree/scripts/reader-inventory.py"
: >"$T/cargo"; : >"$T/calls"
GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 && { echo 'FAIL a red reader inventory passed the gate'; exit 1; }
grep -q 'GATE: fast checks FAILED: scripts/reader-inventory.py' "$T/out" && grep -q 'Reader changed: x' "$T/out" && [ ! -s "$T/cargo" ] && [ ! -s "$T/calls" ] \
    || { echo 'FAIL a red fast check must stop before any build'; cat "$T/out"; cat "$T/cargo"; exit 1; }
printf 'import sys\nsys.exit(0)\n' >"$T/tree/scripts/reader-inventory.py"
: >"$T/cargo"; : >"$T/calls"
GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo 'FAIL gate with green fast checks'; cat "$T/out"; exit 1; }
grep -q 'gate: fast checks ok: i18n-extract.py reader-inventory.py' "$T/out" || { echo 'FAIL fast checks not reported'; cat "$T/out"; exit 1; }
rm -f "$T/tree/scripts/reader-inventory.py"
pass=$((pass + 1))
echo 'ok a red fast check (reader inventory, translation audit) stops the gate before any build'
# The device tables guard is a fast check with --check: a stale src/devices.rs stops the gate before the first cargo call.
printf 'import sys\nprint("args", *sys.argv[1:])\nprint("src/devices.rs differs from assets/data/devices.toml")\nsys.exit(1)\n' >"$T/tree/scripts/devices-gen.py"
: >"$T/cargo"; : >"$T/calls"
GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 && { echo 'FAIL a stale device table passed the gate'; exit 1; }
grep -q 'GATE: fast checks FAILED: scripts/devices-gen.py' "$T/out" && grep -q 'args --check' "$T/out" && grep -q 'src/devices.rs differs' "$T/out" \
    && [ ! -s "$T/cargo" ] && [ ! -s "$T/calls" ] || { echo 'FAIL a red device tables guard must stop before any build'; cat "$T/out"; cat "$T/cargo"; exit 1; }
rm -f "$T/tree/scripts/devices-gen.py"
pass=$((pass + 1))
echo 'ok a stale device table (scripts/devices-gen.py --check) stops the gate before any build'
# A tool's self-test runs only when the change touches the tool (25.11.2026, gate false reds): a red test-check-changelog.py
# is skipped for a source change and stops the gate for a change to the guard; the gate's own fixtures follow the same rule.
printf 'import sys\nprint("selftest red")\nsys.exit(1)\n' >"$T/tree/scripts/test-check-changelog.py"
printf 'printf "%%s\\n" "$0" >>"$GATE_FIXTURE_CALLS.self"\n' >"$T/tree/scripts/test-run-tmp.sh"
: >"$T/cargo"; : >"$T/calls"; : >"$T/calls.self"
printf '%s\n' src/main.rs >"$T/tree/.gate-changed"
GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo 'FAIL a self-test of an unchanged tool stopped the gate'; cat "$T/out"; exit 1; }
! grep -q 'fast checks ok:.*test-check-changelog' "$T/out" && [ ! -s "$T/calls.self" ] && grep -q "gate's own self-tests skipped" "$T/out" \
    || { echo 'FAIL self-tests ran for a change that does not touch their tool'; cat "$T/out"; exit 1; }
printf '%s\n' scripts/check-changelog.py >"$T/tree/.gate-changed"
: >"$T/cargo"; : >"$T/calls"
GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 && { echo 'FAIL a red self-test of a changed guard passed'; exit 1; }
grep -q 'GATE: fast checks FAILED: scripts/test-check-changelog.py' "$T/out" && grep -q 'selftest red' "$T/out" || { echo 'FAIL the changed guard did not run its self-test'; cat "$T/out"; exit 1; }
printf 'import sys\nsys.exit(0)\n' >"$T/tree/scripts/test-check-changelog.py"
printf '%s\n' scripts/run-tmp.sh >"$T/tree/.gate-changed"
: >"$T/cargo"; : >"$T/calls"; : >"$T/calls.self"
GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo 'FAIL gate with a changed run-tmp.sh'; cat "$T/out"; exit 1; }
grep -q 'test-run-tmp.sh' "$T/calls.self" || { echo "FAIL a changed gate script did not run the gate's own self-tests"; cat "$T/out"; exit 1; }
rm -f "$T/tree/scripts/test-check-changelog.py" "$T/tree/scripts/test-run-tmp.sh" "$T/calls.self"
pass=$((pass + 1))
echo 'ok self-tests run only when their tool changed'
# Host timing budgets (25.11.2026): left out of every tier, GATE_FULL=1 too, by name and by suite; other tests still run.
printf 'test lib glow::tests::the_glow_is_cheap\nsuite budget_suite\n' >"$T/tree/scripts/host-budgets.txt"
mkdir -p "$T/tree/tests"; : >"$T/tree/tests/budget_suite.rs"; : >"$T/tree/tests/player_suite.rs"
printf '%s\n' src/main.rs >"$T/tree/.gate-changed"
for full in "" 1; do
    : >"$T/cargo"; : >"$T/calls"
    GATE_FULL="$full" GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo "FAIL gate with host budgets (GATE_FULL=$full)"; cat "$T/out"; exit 1; }
    run_line=$(grep -- ' -q -- ' "$T/cargo" | grep -v -- '--no-run' | head -1)
    case $run_line in *"--skip glow::tests::the_glow_is_cheap"*) ;; *) echo "FAIL GATE_FULL=$full ran the budget test: $run_line"; exit 1 ;; esac
    case $run_line in *"--test budget_suite"*) echo "FAIL GATE_FULL=$full ran the budget suite: $run_line"; exit 1 ;; esac
    case $run_line in *"--test player_suite"*) ;; *) echo "FAIL GATE_FULL=$full lost an ordinary suite: $run_line"; exit 1 ;; esac
    grep -q 'host timing budgets are warnings' "$T/out" || { echo 'FAIL the gate does not say it left the budgets out'; exit 1; }
done
rm -rf "$T/tree/scripts/host-budgets.txt" "$T/tree/tests"
pass=$((pass + 1))
echo 'ok host timing budgets are left out of every tier, the ordinary suites still run'
# The CHANGELOG guard (20.11.2026): the queue's union merge put copies of [Unreleased] lines back under the published [0.5.1]
# and the gate was green. The real scripts/check-changelog.py on a train-like tree: a published section changed = red, before
# any build; the same tree with the section as recorded passes.
cp "$ROOT/scripts/check-changelog.py" "$T/tree/scripts/check-changelog.py"
printf '# Changelog\n\n## [Unreleased]\n\n- New line.\n\n## [0.5.1] - 2026-11-18\n\n- Old line.\n' >"$T/tree/CHANGELOG.md"
python3 -I "$T/tree/scripts/check-changelog.py" --record v0.5.1 --from-file "$T/tree/CHANGELOG.md" >/dev/null
printf '# Changelog\n\n## [Unreleased]\n\n- New line.\n\n## [0.5.1] - 2026-11-18\n\n- New line.\n- Old line.\n' >"$T/tree/CHANGELOG.md"
: >"$T/cargo"; : >"$T/calls"
GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 && { echo 'FAIL a union copy under a published CHANGELOG section passed the gate'; exit 1; }
grep -q 'GATE: fast checks FAILED: scripts/check-changelog.py' "$T/out" && grep -q 'FINDING.published.CHANGELOG.md:7' "$T/out" \
    && [ ! -s "$T/cargo" ] && [ ! -s "$T/calls" ] || { echo 'FAIL a red CHANGELOG guard must stop the gate before any build'; cat "$T/out"; exit 1; }
printf '# Changelog\n\n## [Unreleased]\n\n- New line.\n\n## [0.5.1] - 2026-11-18\n\n- Old line.\n' >"$T/tree/CHANGELOG.md"
: >"$T/cargo"; : >"$T/calls"
GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo 'FAIL gate with a clean CHANGELOG'; cat "$T/out"; exit 1; }
grep -q 'gate: fast checks ok: .*check-changelog.py' "$T/out" || { echo 'FAIL the CHANGELOG guard not reported'; cat "$T/out"; exit 1; }
rm -f "$T/tree/scripts/check-changelog.py" "$T/tree/scripts/changelog-published.txt" "$T/tree/CHANGELOG.md"
pass=$((pass + 1))
echo 'ok a CHANGELOG with a changed published section stops the gate before any build'
# The comment-only lane: a remote gate has no .git, so .gate-lane (written by tools/remote-gate.sh from scripts/gate-comments.py)
# carries the proof. With "comments" the gate is compile stage + cheap checks + self-tests; anything else keeps the normal tiers.
cp "$ROOT/scripts/gate-comments.py" "$T/tree/scripts/gate-comments.py"
lane_gate() {  # LANE [GATE_FULL]  -> rc in $rc, output in $T/out, cargo calls in $T/cargo
    : >"$T/cargo"; : >"$T/calls"
    printf '%s\n' scripts/some-script.sh >"$T/tree/.gate-changed"
    if [ -n "$1" ]; then printf '%s\n' "$1" >"$T/tree/.gate-lane"; else rm -f "$T/tree/.gate-lane"; fi
    rc=0
    GATE_FULL="${2:-}" GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
}
lane_gate comments
[ "$rc" = 0 ] && grep -q 'gate: comment-only lane' "$T/out" && grep -q '^GATE: ok (5 passed)' "$T/out" || { echo 'FAIL comment-only lane did not finish the gate'; cat "$T/out"; exit 1; }
! grep -q -- '--no-run' "$T/cargo" && [ ! -s "$T/calls" ] || { echo 'FAIL comment-only lane built the tests or ran shell suites'; cat "$T/cargo"; exit 1; }
grep -q 'check ' "$T/cargo" && for filter in doc_checks:: document_check:: manual:: i18n::; do grep -q -- " $filter " "$T/cargo" || { echo "FAIL the lane lost $filter"; exit 1; }; done
lib_doc=$(grep -n -- '--lib doc_checks::' "$T/cargo" | head -1 | cut -d: -f1)
bins_doc=$(grep -n -- '--bins doc_checks::' "$T/cargo" | head -1 | cut -d: -f1)
[ -n "$lib_doc" ] && [ -n "$bins_doc" ] && [ "$lib_doc" -lt "$bins_doc" ] || { echo 'FAIL cheap checks compiled --lib and --bins together'; cat "$T/cargo"; exit 1; }
pass=$((pass + 1))
echo 'ok a comment-only change runs the compile stage and the cheap checks only'
for variant in "no" ""; do
    lane_gate "$variant"
    [ "$rc" = 0 ] && grep -q -- '--no-run' "$T/cargo" && ! grep -q 'comment-only lane' "$T/out" || { echo "FAIL lane '$variant' must keep the normal tiers"; cat "$T/out"; exit 1; }
done
lane_gate comments 1
[ "$rc" = 0 ] && ! grep -q 'comment-only lane' "$T/out" || { echo 'FAIL GATE_FULL=1 must ignore the lane'; cat "$T/out"; exit 1; }
pass=$((pass + 1))
echo 'ok without the proof, or with GATE_FULL=1, the normal tiers run'
: >"$T/cargo"; printf 'comments\n' >"$T/tree/.gate-lane"
GATE_FIXTURE_I18N_FAIL=1 GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 && { echo 'FAIL the lane passed a red cheap check'; exit 1; }
grep -q 'GATE: cheap checks FAILED' "$T/out" || { echo 'FAIL the lane lost its cheap checks'; cat "$T/out"; exit 1; }
pass=$((pass + 1))
echo 'ok a red cheap check fails the comment-only lane'
# A local gate (git available, no .gate-changed) proves the lane itself, against GATE_LANE_BASE when the train has one: the commit
# before holds a code change of an earlier train, only the last commit is a comment.
rm -f "$T/tree/.gate-lane" "$T/tree/.gate-changed"
(
    cd "$T/tree" && export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.invalid GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.invalid
    git init -q -b main && printf '#!/bin/sh\necho a\n' >scripts/some.sh && printf '#!/bin/sh\necho b\n' >scripts/other.sh
    printf '.gate-*\n' >.git/info/exclude
    git add -A && git commit -qm base && git tag lane-main
    printf '#!/bin/sh\necho b changed\n' >scripts/other.sh && git commit -qam "earlier train: code" && git tag lane-earlier
    printf '#!/bin/sh\n# only a comment\necho a\n' >scripts/some.sh && git commit -qam "this train: comment"
)
local_gate() {  # extra env as arguments
    : >"$T/cargo"; : >"$T/calls"; rc=0
    env "$@" GATE_BASE=lane-main GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
}
local_gate GATE_LANE_BASE=lane-earlier
[ "$rc" = 0 ] && grep -q 'gate: comment-only lane' "$T/out" && ! grep -q -- '--no-run' "$T/cargo" || { echo 'FAIL local comment-only lane against the train base'; cat "$T/out"; exit 1; }
local_gate GATE_UNUSED=1
[ "$rc" = 0 ] && ! grep -q 'comment-only lane' "$T/out" && grep -q -- '--no-run' "$T/cargo" || { echo 'FAIL the earlier code change must keep the normal tiers without GATE_LANE_BASE'; cat "$T/out"; exit 1; }
pass=$((pass + 1))
echo 'ok a local gate proves the lane against the train base'
rm -rf "$T/tree/.git" "$T/tree/scripts/gate-comments.py" "$T/tree/scripts/some.sh" "$T/tree/scripts/other.sh"
# The quick gate's own choice of suites (scripts/quick-tests.py), in a small git tree. tests/library_files.rs holds unit tests of
# the library, so every quick run has it once, however narrow the change is.
mkdir -p "$T/quick/tests" "$T/quick/src" "$T/quick/docs"
for s in first_day user_journeys library_files text_size; do echo '// a suite' >"$T/quick/tests/$s.rs"; done
echo '// a module' >"$T/quick/src/sleep.rs"; echo 'text' >"$T/quick/docs/notes.md"
quick_git() {
    GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.invalid \
        GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.invalid git -C "$T/quick" "$@"
}
quick_git init -q -b main; quick_git add -A; quick_git commit -qm base
quick_suites() {  # LABEL PATH ('' for no change) WANTED_SUITES
    quick_git checkout -q --detach main
    if [ -n "$2" ]; then echo '// changed' >>"$T/quick/$2"; quick_git commit -qam "$1"; fi
    chosen=$(cd "$T/quick" && python3 "$ROOT/scripts/quick-tests.py" main) || { echo "FAIL quick suites with $1"; exit 1; }
    chosen=$(printf '%s\n' "$chosen" | tr '\n' ' ' | sed 's/--test //g; s/ *$//')
    [ "$chosen" = "$3" ] || { echo "FAIL quick suites with $1: '$chosen' (wanted '$3')"; exit 1; }
}
quick_suites 'no change' '' 'first_day library_files user_journeys'
quick_suites 'a document' docs/notes.md 'first_day library_files user_journeys'
quick_suites 'one library module' src/sleep.rs 'first_day library_files text_size user_journeys'
quick_suites 'the suite itself' tests/library_files.rs 'first_day library_files user_journeys'
rm -rf "$T/quick"
pass=$((pass + 1))
echo 'ok every quick run has library_files once'
rm -f "$T/tree/scripts/preflight.sh" "$T/tree/scripts/i18n-extract.py"
: >"$T/cargo"
check 'LICENSE still runs package tests' 20 fast LICENSE
check 'NOTICE still runs package tests' 20 fast NOTICE.md
check 'font licence runs package tests' 20 fast assets/fonts/OFL.txt
check 'deleted or empty licence is rejected by required package suite' 20 fast LICENSE '' 1
check 'ordinary docs use only doc and i18n checks' 0 docs docs/DEVELOPING.md
check 'root Markdown skips shell and integration tests' 0 docs README.md
check 'manual page uses medium manual lane' 0 manual docs/user/settings.md
check 'manual index leaves the short and manual paths' 0 fast docs/user/index.md
check 'manual android-mvp leaves the short and manual paths' 0 fast docs/user/android-mvp.md
check 'Markdown outside docs runs the merge gate without shell tests' 0 fast assets/new-input.md
check 'unknown doc configuration runs the merge gate without shell tests' 0 fast docs/new-input.conf
check 'one Rust source runs the merge gate without shell tests' 0 fast src/unreferenced_feature.rs
check 'a Rust source a script names runs no shell tests (they use stand-ins)' 0 fast src/hostsys.rs
check 'one Rust test runs the merge gate' 0 fast tests/layout_contract.rs
check 'Brick text regression changes run the merge gate' 0 fast tests/text_size.rs
check 'a Rust test a script names runs no shell tests' 0 fast tests/shell_input.rs
check 'unknown test data runs the merge gate without shell tests' 0 fast tests/new-input.txt
check 'Rust test path with spaces runs the merge gate without shell tests' 0 fast 'tests/new input.rs'
check 'Rust test changes cannot cancel deploy tests' 20 fast 'tests/layout_contract.rs
deploy/run-pocket-ui.sh'
check 'full override retains shell tests after Rust test changes' 20 full tests/layout_contract.rs 1
check 'non-Rust source input runs the merge gate without shell tests' 0 fast src/new-input.c
check 'assets run the merge gate without shell tests' 0 fast assets/new-input.txt
check 'unknown root files run the merge gate without shell tests' 0 fast new-input
check 'deploy changes run shell tests' 20 fast deploy/run-pocket-ui.sh
check 'gate script changes run every suite but the time budgets, with the shell tests' 20 fast scripts/test-gate-paths.sh
check 'other script changes run shell tests' 20 fast scripts/device-check.sh
check 'Cargo metadata changes run every suite but the time budgets' 0 fast Cargo.toml
check 'test harness changes run every suite but the time budgets' 0 fast tests/common/mod.rs
check 'docs cannot cancel licence tests' 20 fast 'LICENSE
README.md'
check 'docs and an asset run the merge gate without shell tests' 0 fast 'assets/new-input
README.md'
check 'path with spaces remains one path' 0 fast 'assets/new input.md'
check 'Markdown path with spaces remains one document' 0 docs 'docs/new document.md'
check 'unembedded translation audit notes use short path' 0 docs assets/i18n/skip.txt
check 'runtime translation tables leave the short path' 0 fast assets/i18n/de.tsv
check 'mixed docs and Rust leave the short path' 0 fast 'docs/DEVELOPING.md
src/main.rs'
check 'no change list runs everything' 20 full ''
check 'full override runs everything' 20 full docs/DEVELOPING.md 1
# Firmware and transfer failures must fail the real shell tier.
printf '%s\n' scripts/device-check.sh >"$T/tree/.gate-changed"
for suite in test-device-portability.py test-device-transfer.py test-package-complete.py; do
    rc=0
    GATE_FIXTURE_DEVICE_FAIL="$suite" GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
    [ "$rc" = 1 ] && grep -q 'verify-device tests FAILED' "$T/out" || { echo "FAIL $suite failure hidden"; exit 1; }
    pass=$((pass + 1))
    echo "ok $suite failure stays red"
done
# Short-path failures must stay red, including a link/index or translation failure.
printf '%s\n' docs/DEVELOPING.md >"$T/tree/.gate-changed"
for which in DOC_FAIL I18N_FAIL DOC_EMPTY I18N_EMPTY; do
    rc=0
    env "GATE_FIXTURE_${which}=1" GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
    [ "$rc" = 1 ] && grep -q 'documentation/i18n checks FAILED' "$T/out" || { echo "FAIL short-path $which failure hidden"; exit 1; }
    pass=$((pass + 1))
    echo "ok short-path $which failure stays red"
done
mkdir -p "$T/tree/src"
printf 'std::fs::read_to_string("docs/player-contract.md");\n' >"$T/tree/src/runtime.rs"
check 'on-disk player contract outside doc tier leaves the short path' 0 fast docs/player-contract.md
rm "$T/tree/src/runtime.rs"
printf 'include_str!("../docs/embedded.md");\n' >"$T/tree/src/embedded.rs"
check 'compiled document leaves the short path' 0 fast docs/embedded.md
printf 'include_str! { "../docs/embedded.md" };\n' >"$T/tree/src/embedded.rs"
check 'alternate embed delimiter leaves the short path' 0 fast docs/embedded.md
printf 'include_str!(concat!("../docs/", env!("NAME")));\n' >"$T/tree/src/embedded.rs"
check 'unknown dynamic embed leaves the short path' 0 fast docs/DEVELOPING.md
printf 'include_str!("docs/embedded.md");\n' >"$T/tree/build.rs"
rm "$T/tree/src/embedded.rs"
check 'build script embedded document leaves the short path' 0 fast docs/embedded.md
rm "$T/tree/build.rs"
mkdir -p "$T/tree/tests"
printf 'include_str!("../docs/embedded.md");\n' >"$T/tree/tests/embed.rs"
check 'integration fixture embedded document leaves the short path' 0 fast docs/embedded.md
rm "$T/tree/tests/embed.rs"
mkdir -p "$T/tree/docs"
ln -s ../README.md "$T/tree/docs/link.md"
check 'document symlink leaves the short path' 0 fast docs/link.md
rm "$T/tree/docs/link.md"
printf '%s\n' src/main.rs >"$T/tree/.gate-changed"
# The German/Spanish snapshot matrix runs when an integration-tested manual index or translations change, and in every full gate
# (nightly, release); not for other merge-gate changes, not in docs-only, and not in the manual unit-test lane.
mkdir -p "$T/tree/tests"; : >"$T/tree/tests/i18n_snapshots.rs"
for changed_path in docs/user/index.md docs/user/options.md assets/i18n/keep.txt src/main.rs docs/DEVELOPING.md full:src/main.rs; do
    full=
    case $changed_path in full:*) full=1; changed_path=${changed_path#full:} ;; esac
    printf '%s\n' "$changed_path" >"$T/tree/.gate-changed"
    : >"$T/cargo"
    GATE_FULL="$full" GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo "FAIL gate with $changed_path"; cat "$T/out"; exit 1; }
    if grep -q -- '--test i18n_snapshots -q -- --include-ignored' "$T/cargo"; then ran=1; else ran=0; fi
    case $full:$changed_path in :docs/DEVELOPING.md|:docs/user/options.md|:src/main.rs) want=0 ;; *) want=1 ;; esac
    [ "$ran" = "$want" ] || { echo "FAIL German/Spanish snapshot matrix ran=$ran for $changed_path"; exit 1; }
    pass=$((pass + 1))
    echo "ok German/Spanish snapshot matrix ran=$ran for $changed_path"
done
printf '%s\n' src/main.rs >"$T/tree/.gate-changed"
# A red timing result cannot be retried into green.
rc=0
GATE_FULL=1 GATE_FIXTURE_TIMING_FAIL=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
[ "$rc" = 1 ] && grep -q 'GATE: tests FAILED' "$T/out" || { echo 'FAIL red timing tier'; exit 1; }
pass=$((pass + 1))
echo 'ok red timing tier fails the gate'
rc=0
GATE_FULL=1 GATE_FIXTURE_TIMING_EMPTY=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
[ "$rc" = 1 ] && grep -q 'GATE: tests FAILED' "$T/out" || { echo 'FAIL empty timing tier'; exit 1; }
pass=$((pass + 1))
echo 'ok empty timing tier fails the gate'
# The Brick's UI walk has cfg(feature = "brick"): the ordinary run sees zero
# tests. A broken real walk must fail the private gate, not silently disappear.
mkdir -p "$T/tree/src" "$T/tree/tests"
printf '[features]\nbrick = []\n' >"$T/tree/Cargo.toml"
cp "$ROOT/tests/button_layout.rs" "$T/tree/tests/button_layout.rs"
for suite in brick_settings_walk text_size long_titles search_titles nav_explorer; do : >"$T/tree/tests/$suite.rs"; done
printf '%s\n' src/sleep.rs >"$T/tree/.gate-changed"
for broken in 1 0; do
    : >"$T/cargo"
    rc=0
    GATE_FULL=1 GATE_FIXTURE_BRICK_FAIL=$broken GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
    [ "$rc" = "$broken" ] || { echo 'FAIL red Brick UI walk did not fail the gate'; exit 1; }
    grep -q -- '--features brick --test button_layout input_corpus_tests:: ' "$T/cargo" &&
        grep -q -- '--features brick --test button_layout -q -- --exact brick_hw::tests::the_saved_slider_choice_reaches_the_card_watcher' "$T/cargo" &&
        grep -q -- '--features brick --test brick_settings_walk' "$T/cargo" || {
        echo 'FAIL private gate omitted the Brick controllers, the slider or the UI walk'; exit 1;
    }
    if grep -q -- '--features brick.* --lib' "$T/cargo"; then echo 'FAIL the Brick stage built the library tests'; cat "$T/cargo"; exit 1; fi
    pass=$((pass + 1))
    echo "ok private Brick UI walk verdict $broken"
done
# The captured controllers and the slider must really be there. The gate asks for each by name, with each of its two
# filters alone: no file, no corpus module, one lost controller or a renamed slider test is red.
python3 -I - "$ROOT/scripts/gate.sh" "$ROOT/tests/button_layout.rs" <<'CORPUS_NAMES'
from pathlib import Path
import re, sys
gate, suite = (Path(p).read_text() for p in sys.argv[1:])
wanted = re.search(r'^brick_corpus_names="([^"]*)"', gate, re.M).group(1).split()
module = re.search(r"^mod input_corpus_tests \{\n(.*?)^\}", suite, re.M | re.S).group(1)
real = re.findall(r"#\[test\]\s*(?:#\[cfg\([^\]]*\)\]\s*)?fn (\w+)\(", module)
assert len(real) == module.count("#[test]") and sorted(real) == sorted(wanted), f"gate.sh asks for {sorted(wanted)}, the suite has {sorted(real)}"
CORPUS_NAMES
break_layout() { # break_layout TREE HOW: TREE's copy of the suite, broken
    case $2 in
        file) rm -f "$1/tests/button_layout.rs" ;;
        corpus) sed 's/^mod input_corpus_tests /mod other_tests /' "$ROOT/tests/button_layout.rs" >"$1/tests/button_layout.rs" ;;
        controller) sed 's/fn trimui_smart_pro(/fn trimui_smart(/' "$ROOT/tests/button_layout.rs" >"$1/tests/button_layout.rs" ;;
        slider) sed 's/fn the_saved_slider_choice_/fn the_slider_choice_/' "$ROOT/tests/button_layout.rs" >"$1/tests/button_layout.rs" ;;
    esac
}
for how in file corpus controller slider; do
    break_layout "$T/tree" "$how"
    for shard_run in all brick; do
        : >"$T/cargo"; rm -f "$T"/logs/gate-*
        rc=0; GATE_SHARD=$shard_run GATE_FULL=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
        [ "$rc" = 1 ] && grep -hq 'error: Brick stage: ' "$T"/logs/gate-* && ! grep -q -- '--features brick --test button_layout input_corpus_tests::' "$T/cargo" \
            || { echo "FAIL GATE_SHARD=$shard_run: a Brick stage without its $how passed (exit $rc)"; cat "$T/out"; exit 1; }
    done
done
cp "$ROOT/tests/button_layout.rs" "$T/tree/tests/button_layout.rs"
pass=$((pass + 1))
echo 'ok the Brick stage is red without tests/button_layout.rs, its corpus, one controller or the slider'
# GATE_SHARD (release lanes on two hosts): main and brick are disjoint and together run exactly the whole gate's commands,
# so a release that joins two green shards of one commit has lost no test. A red Brick case fails its shard.
for shard_run in all main brick; do
    : >"$T/cargo"; : >"$T/calls"
    rc=0
    GATE_SHARD=$shard_run GATE_FULL=1 GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out.$shard_run" 2>&1 || rc=$?
    [ "$rc" = 0 ] || { echo "FAIL GATE_SHARD=$shard_run exit $rc"; cat "$T/out.$shard_run"; exit 1; }
    sort "$T/cargo" >"$T/cargo.$shard_run"; cp "$T/calls" "$T/calls.$shard_run"
done
if grep -q -- '--features brick --\(lib\|test\|bin\)' "$T/cargo.main"; then echo 'FAIL shard main ran a Brick test'; cat "$T/cargo.main"; exit 1; fi
grep -q 'gate: shard main: the Brick corpus' "$T/out.main" || { echo 'FAIL shard main did not say where the Brick stage went'; exit 1; }
grep -q 'timing_ -- --ignored --test-threads=1' "$T/cargo.main" || { echo 'FAIL shard main lost the timing tier'; exit 1; }
if grep -v -- '--features brick' "$T/cargo.brick" | grep -q .; then echo 'FAIL shard brick ran more than the Brick stage'; cat "$T/cargo.brick"; exit 1; fi
[ ! -s "$T/calls.brick" ] || { echo 'FAIL shard brick ran shell suites'; exit 1; }
grep -q -- '--features brick --test button_layout input_corpus_tests::' "$T/cargo.brick" && grep -q -- '--features brick --test brick_settings_walk' "$T/cargo.brick" \
    || { echo 'FAIL shard brick lost the corpus or the UI walk'; exit 1; }
sort "$T/cargo.main" "$T/cargo.brick" >"$T/cargo.union"
cmp -s "$T/cargo.union" "$T/cargo.all" || { echo 'FAIL main + brick shards differ from the whole gate'; diff "$T/cargo.all" "$T/cargo.union"; exit 1; }
cmp -s "$T/calls.main" "$T/calls.all" || { echo 'FAIL shard main lost or added shell suites'; exit 1; }
rc=0; GATE_SHARD=brick GATE_FULL=1 GATE_FIXTURE_BRICK_FAIL=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
[ "$rc" = 1 ] && grep -q 'GATE: tests FAILED' "$T/out" || { echo 'FAIL a red Brick walk passed its shard'; cat "$T/out"; exit 1; }
for bad in "GATE_SHARD=brick" "GATE_SHARD=main" "GATE_SHARD=half GATE_FULL=1"; do
    rc=0; env $bad GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
    [ "$rc" = 2 ] || { echo "FAIL $bad was not refused (exit $rc)"; cat "$T/out"; exit 1; }
done
printf '[features]\n' >"$T/tree/Cargo.toml"
rc=0; GATE_SHARD=brick GATE_FULL=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
[ "$rc" = 1 ] || { echo 'FAIL a brick shard of a tree without the Brick feature passed'; cat "$T/out"; exit 1; }
printf '[features]\nbrick = []\n' >"$T/tree/Cargo.toml"
pass=$((pass + 1))
echo 'ok GATE_SHARD main + brick together run exactly the whole gate; red Brick, bad shard names and a Brick-less brick shard fail'
# Every Brick-named navigation case needs a feature-enabled stage, including future names.
# Check actual gate invocations against the real suite, rather than trusting a comment or a fixed list of today's cases.
python3 -I - "$ROOT/tests/nav_explorer.rs" "$T/cargo" <<'NAV_COVERAGE'
from pathlib import Path
import re, shlex, sys
names = re.findall(r"fn\s+(\w*brick\w*)\s*\(", Path(sys.argv[1]).read_text())
names += ["future_brick_navigation_regression", "brick_future_shortcut"]
filters = []
for line in Path(sys.argv[2]).read_text().splitlines():
    args = shlex.split(line)
    if "--features" not in args or "brick" not in args[args.index("--features")+1].split(","):
        continue
    if "--test" not in args or args[args.index("--test")+1] != "nav_explorer":
        continue
    tail = args[args.index("--test")+2:]
    filters.extend(a for a in tail if not a.startswith("-") and a != "--")
missing = [name for name in names if not any(f in name for f in filters)]
assert not missing, "Brick navigation omitted from every feature-enabled stage: " + ", ".join(missing)
print(f"ok {len(names)} current/future Brick navigation names have a feature-enabled stage")
NAV_COVERAGE
pass=$((pass + 1))
: >"$T/cargo"
rc=0
GATE_FULL=1 GATE_FIXTURE_BRICK_NAV_FAIL=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
[ "$rc" = 1 ] || { echo 'FAIL red Brick navigation did not fail the gate'; exit 1; }
pass=$((pass + 1))
echo 'ok red Brick navigation fails the gate'
: >"$T/cargo"
rc=0
GATE_FULL=1 GATE_FIXTURE_BRICK_TEXT_FAIL=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
[ "$rc" = 1 ] && grep -q -- '--features brick --test text_size textfit_brick_031_' "$T/cargo" || {
    echo 'FAIL red Brick text regressions did not fail the gate'; exit 1;
}
pass=$((pass + 1))
echo 'ok red Brick text regressions fail the gate'
: >"$T/cargo"
rc=0
GATE_FULL=1 GATE_FIXTURE_INFO_TITLE_FAIL=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
[ "$rc" = 1 ] && grep -q -- '--features brick --test long_titles info_titles_031_' "$T/cargo" || {
    echo 'FAIL red Brick info title regression did not fail the gate'; exit 1;
}
pass=$((pass + 1))
echo 'ok red Brick info title regression fails the gate'

# Merge gate: an ordinary source change only compiles the Brick build; a Brick path runs its corpus and UI walk.
printf '%s\n' src/sleep.rs >"$T/tree/.gate-changed"
: >"$T/cargo"
GATE_FIXTURE_BRICK_FAIL=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || {
    echo 'FAIL merge gate ran the Brick UI walk for an ordinary source change'; cat "$T/out"; exit 1;
}
grep -q -- '^check --profile gate --locked --all-targets --features brick' "$T/cargo" || { echo 'FAIL merge gate lost the Brick compile check'; exit 1; }
if grep -q -- '--features brick --test' "$T/cargo"; then echo 'FAIL merge gate ran Brick suites'; exit 1; fi
pass=$((pass + 1))
echo 'ok merge gate compiles the Brick build for ordinary changes'
printf '%s\n' src/brick_hw.rs >"$T/tree/.gate-changed"
: >"$T/cargo"
rc=0
GATE_FIXTURE_BRICK_FAIL=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
[ "$rc" = 1 ] && grep -q -- '--features brick --test brick_settings_walk' "$T/cargo" || {
    echo 'FAIL a Brick change in the merge gate did not run the red Brick UI walk'; exit 1;
}
pass=$((pass + 1))
echo 'ok a Brick change runs the Brick UI walk in the merge gate'
# Merge gate: slow layout suites wait for the nightly run unless the change touches them; all programs still compile.
: >"$T/tree/tests/user_journeys.rs"; : >"$T/tree/tests/library_files.rs"
for changed_path in src/sleep.rs tests/text_size.rs assets/fonts/new.ttf; do
    printf '%s\n' "$changed_path" >"$T/tree/.gate-changed"
    : >"$T/cargo"
    GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo "FAIL gate with $changed_path"; cat "$T/out"; exit 1; }
    # Compile-first (cargo check --all-targets) covers every program; the build before the tests makes only the programs it runs.
    grep -q -- '^check --profile gate --locked --all-targets' "$T/cargo" || { echo "FAIL $changed_path: compile-first lost"; exit 1; }
    grep -q -- '^test --profile gate --no-run.* --test user_journeys' "$T/cargo" || { echo "FAIL $changed_path: journeys not built"; exit 1; }
    grep -q -- '--test user_journeys' "$T/cargo" || { echo "FAIL $changed_path: journeys skipped"; exit 1; }
    # The library's file tests are built once and run once, whatever changed.
    [ "$(grep -c -- '^test --profile gate --no-run.* --test library_files' "$T/cargo")" = 1 ] \
        && [ "$(grep -o -- '--test library_files' "$T/cargo" | wc -l)" = 2 ] \
        || { echo "FAIL $changed_path: library_files not built and run exactly once"; cat "$T/cargo"; exit 1; }
    case $changed_path in
    src/sleep.rs) if grep -q -- '^test --profile gate --no-run.* --test text_size' "$T/cargo"; then echo "FAIL $changed_path: the fast tier built a suite it leaves to the nightly run"; exit 1; fi ;;
    *) grep -q -- '^test --profile gate --no-run.* --test text_size' "$T/cargo" || { echo "FAIL $changed_path: text_size not built"; exit 1; } ;;
    esac
    if grep -q -- '--lib --bins.* --test text_size' "$T/cargo"; then ran=1; else ran=0; fi
    case $changed_path in src/sleep.rs) want=0 ;; *) want=1 ;; esac
    [ "$ran" = "$want" ] || { echo "FAIL slow suite text_size ran=$ran for $changed_path"; cat "$T/cargo"; exit 1; }
    pass=$((pass + 1))
    echo "ok slow suite text_size ran=$ran for $changed_path"
done
rm "$T/tree/tests/user_journeys.rs" "$T/tree/tests/library_files.rs"
# The Brick stage follows Brick paths only (14.11., test audit): a text suite or the manual's reader leave every Brick test to the
# nightly run and the release check. The compile check of the Brick build stays. Translations, the manual, fonts and the shared
# text and layout sources take the text lane (below) since 30.11.2026.
for changed_path in tests/text_size.rs tests/search_titles.rs src/manual.rs; do
    printf '%s\n' "$changed_path" >"$T/tree/.gate-changed"
    : >"$T/cargo"
    GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo "FAIL $changed_path gate"; cat "$T/out"; exit 1; }
    grep -q -- '^check --profile gate --locked --all-targets --features brick' "$T/cargo" || { echo "FAIL $changed_path: the Brick compile check is gone"; exit 1; }
    if grep -q -- '--features brick --\(lib\|test\)' "$T/cargo"; then echo "FAIL $changed_path: ran a Brick test without a Brick path"; cat "$T/cargo"; exit 1; fi
    grep -q 'Brick check' "$T/out" || { echo "FAIL $changed_path: the gate does not say the Brick tests wait"; cat "$T/out"; exit 1; }
    pass=$((pass + 1))
    echo "ok $changed_path leaves the Brick tests to the nightly run"
done
# The text lane (30.11.2026): a translation table, the manual, an Android page, a Settings painter or the state lists run the Brick's
# text-fit cases (Smart Pro Large text), the Android fit tests in en/de/es (POCKETUI_TEST_ALL_LANGS) and the cheap release text
# checks, and a red one turns the gate red. A non-text change pays none of it.
for suite in where_states small_screen no_wifi_walk text_size; do [ -f "$T/tree/tests/$suite.rs" ] || { : >"$T/tree/tests/$suite.rs"; echo "$suite" >>"$T/lane-made"; }; done
for changed_path in assets/i18n/de.tsv assets/i18n/es.tsv assets/i18n/pt.tsv assets/i18n/fr.tsv assets/i18n/it.tsv assets/i18n/zh.tsv \
        docs/user/index.md docs/user/settings.md android/player/src/play_cards.rs src/android_handheld.rs src/app_settings_groups.rs src/update_page.rs \
        tests/i18n-states.txt src/app_where.rs src/text.rs assets/fonts/new.ttf src/font_style.rs src/kit.rs src/layouts.rs src/i18n.rs \
        src/main.rs src/android_core_run.rs src/android_player_tests.rs assets/i18n/skip.txt docs/user/pictures/new.png \
        src/settings_visibility_snapshot.rs; do
    printf '%s\n' "$changed_path" >"$T/tree/.gate-changed"
    : >"$T/cargo"; : >"$T/cargo.alllangs"
    GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo "FAIL $changed_path gate"; cat "$T/out"; exit 1; }
    case $changed_path in docs/user/settings.md|src/main.rs|src/android_core_run.rs|src/android_player_tests.rs|assets/i18n/skip.txt|docs/user/pictures/*|src/settings_visibility_snapshot.rs) want=0 ;; *) want=1 ;; esac
    if grep -q -- '-- --ignored every_snapshot_state_names_the_page_it_painted every_state_renders_at_960x544_without_panicking' "$T/cargo"; then ran=1; else ran=0; fi
    [ "$ran" = "$want" ] || { echo "FAIL $changed_path: text lane ran=$ran (wanted $want)"; cat "$T/cargo"; exit 1; }
    if [ "$want" = 1 ]; then
        for suite in where_states small_screen no_wifi_walk text_size; do
            grep -q -- "--test $suite .*-- --ignored" "$T/cargo" || { echo "FAIL $changed_path: the text lane lost $suite"; cat "$T/cargo"; exit 1; }
        done
        case $changed_path in
            android/*|src/android*)
                if grep -q -- '--features brick --test' "$T/cargo"; then echo "FAIL $changed_path: Android-only text ran Brick tests"; cat "$T/cargo"; exit 1; fi ;;
            *)
                grep -q -- '--features brick --test brick_settings_walk' "$T/cargo" && grep -q -- '--features brick --test text_size textfit_brick_031_' "$T/cargo" \
                    || { echo "FAIL $changed_path: the text lane lost the Brick text-fit cases"; cat "$T/cargo"; exit 1; } ;;
        esac
        if grep -q -- '--features brick --\(test button_layout\|test search_titles\|test nav_explorer\|test long_titles\)' "$T/cargo"; then
            echo "FAIL $changed_path: the text lane ran the whole Brick stage"; cat "$T/cargo"; exit 1; fi
        grep -v -- '--no-run' "$T/cargo.alllangs" | grep -q -- '--lib --bins' || { echo "FAIL $changed_path: the Android fit tests stayed German only"; cat "$T/cargo.alllangs"; exit 1; }
        grep -q "text lane yes ($changed_path)" "$T/out" || { echo "FAIL $changed_path: the gate does not name the text lane"; cat "$T/out"; exit 1; }
    else
        [ ! -s "$T/cargo.alllangs" ] || { echo "FAIL $changed_path: a non-text change walked every language"; exit 1; }
        if grep -q -- '--features brick --test' "$T/cargo"; then echo "FAIL $changed_path: a non-text change ran Brick tests"; cat "$T/cargo"; exit 1; fi
    fi
    pass=$((pass + 1))
    echo "ok text lane ran=$ran for $changed_path"
done
printf '%s\n' assets/i18n/de.tsv >"$T/tree/.gate-changed"; : >"$T/cargo"
rc=0; GATE_FIXTURE_TEXT_LANE_FAIL=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
[ "$rc" != 0 ] && grep -q 'text lane (assets/i18n/de.tsv): release text checks .* RED' "$T/out" || { echo "FAIL a red text lane passed (rc=$rc)"; cat "$T/out"; exit 1; }
pass=$((pass + 1))
echo 'ok a red text lane turns the gate red'
# A renamed check that no longer matches a test: libtest passes an empty filter, the gate does not (each name on its own).
: >"$T/cargo"; rc=0; GATE_FIXTURE_TEXT_LANE_MISSING=every_page_on_a_handheld_without_wifi GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
[ "$rc" != 0 ] && grep -q 'GATE: text lane: no test named every_page_on_a_handheld_without_wifi' "$T/out" \
    || { echo "FAIL a text lane check that matched nothing passed (rc=$rc)"; cat "$T/out"; exit 1; }
pass=$((pass + 1))
echo 'ok a text lane check that matches no test turns the gate red'
# The Android handheld view's explorer case (05.12.2026): a change to the hint bar runs it, red is red, a renamed case too.
[ -f "$T/tree/tests/nav_explorer.rs" ] || : >"$T/tree/tests/nav_explorer.rs"
printf '%s\n' src/kit.rs >"$T/tree/.gate-changed"; : >"$T/cargo"
rc=0; GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
[ "$rc" = 0 ] && grep -q -- '--test nav_explorer -q -- --ignored --exact quick_settings_power_menu_pause_menu_and_update_card_in_android_s_handheld_view' "$T/cargo" \
    && grep -q 'gate: Android navigation (src/kit.rs): explorer case' "$T/out" \
    || { echo "FAIL src/kit.rs did not run the Android navigation case (rc=$rc)"; cat "$T/out"; exit 1; }
: >"$T/cargo"; rc=0; GATE_FIXTURE_NAV_FAIL=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
[ "$rc" != 0 ] || { echo 'FAIL a red Android navigation case left the gate green'; cat "$T/out"; exit 1; }
: >"$T/cargo"; rc=0; GATE_FIXTURE_NAV_MISSING=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
[ "$rc" != 0 ] && grep -q 'GATE: Android navigation: no test named' "$T/out" || { echo "FAIL a renamed Android navigation case passed (rc=$rc)"; cat "$T/out"; exit 1; }
printf '%s\n' src/app_sync.rs >"$T/tree/.gate-changed"; : >"$T/cargo"
rc=0; GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
! grep -q -- '--test nav_explorer -q -- --ignored --exact' "$T/cargo" || { echo 'FAIL another page ran the Android navigation case'; exit 1; }
pass=$((pass + 1))
echo 'ok the hint bar runs the Android navigation case, red or renamed is red, another page leaves it to the nightly run'
# GATE_FULL=1 (nightly, release check) leaves these #[ignore] checks to scripts/pre-release.sh and runs every language anyway.
: >"$T/cargo"; : >"$T/cargo.alllangs"
GATE_FULL=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo "FAIL GATE_FULL text gate"; cat "$T/out"; exit 1; }
if grep -q -- '-- --ignored every_snapshot_state_names' "$T/cargo" || [ -s "$T/cargo.alllangs" ]; then echo 'FAIL GATE_FULL=1 ran the text lane'; exit 1; fi
pass=$((pass + 1))
echo 'ok GATE_FULL=1 leaves the text lane to the release pre stage'
while read -r suite; do rm -f "$T/tree/tests/$suite.rs"; done <"$T/lane-made"; rm -f "$T/lane-made"
# A Brick path runs the whole Brick stage: corpus, slider, UI walk, text-fit cases, navigation, title search.
for changed_path in src/brick_hw.rs deploy/brick/start.sh scripts/brick-card.sh src/input_corpus.rs src/fn_keys.rs tests/button_layout.rs \
        'assets/i18n/de.tsv
src/brick_settings.rs'; do
    printf '%s\n' "$changed_path" >"$T/tree/.gate-changed"
    : >"$T/cargo"
    GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo "FAIL $changed_path gate"; cat "$T/out"; exit 1; }
    for wanted in '--features brick --test button_layout input_corpus_tests::' '--features brick --test button_layout -q -- --exact brick_hw::tests::' '--features brick --test brick_settings_walk' \
                  '--features brick --test text_size textfit_brick_031_' '--features brick --test nav_explorer' '--features brick --test search_titles'; do
        grep -q -- "$wanted" "$T/cargo" || { echo "FAIL $changed_path: the Brick stage lost '$wanted'"; cat "$T/cargo"; exit 1; }
    done
    pass=$((pass + 1))
    echo "ok $(echo "$changed_path" | tail -1) runs the whole Brick stage"
done
# Time budgets never run in the merge gate, not even when their own file changes; the layout matrices run as their sample there
# (POCKETUI_TEST_QUICK), whole under GATE_FULL=1. The single nightly-only tests are skipped in the merge gate only.
: >"$T/tree/tests/shelf_moves.rs"; : >"$T/tree/tests/launch_frames.rs"; : >"$T/tree/tests/user_journeys.rs"
: >"$T/tree/tests/settings_open.rs"
for changed_path in tests/shelf_moves.rs tests/launch_frames.rs src/sleep.rs scripts/gate.sh Cargo.toml; do
    printf '%s\n' "$changed_path" >"$T/tree/.gate-changed"
    : >"$T/cargo"; : >"$T/cargo.quick"
    GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo "FAIL $changed_path gate"; cat "$T/out"; exit 1; }
    for budget in shelf_moves launch_frames; do
        if grep -q -- "--test $budget\b" "$T/cargo"; then echo "FAIL $changed_path: the merge gate ran the time budget $budget"; cat "$T/cargo"; exit 1; fi
    done
    grep -q -- '--test user_journeys' "$T/cargo" || { echo "FAIL $changed_path: journeys skipped"; cat "$T/cargo"; exit 1; }
    grep -q -- '--test settings_open' "$T/cargo" || { echo "FAIL $changed_path: deterministic Settings check skipped"; cat "$T/cargo"; exit 1; }
    grep -q -- '--skip settings_first_frame_is_not_much_slower_than_the_next' "$T/cargo" || { echo "FAIL $changed_path: Settings time budget ran in merge gate"; cat "$T/cargo"; exit 1; }
    if grep -q timing_ "$T/cargo"; then echo "FAIL $changed_path: the merge gate ran the timing tier"; exit 1; fi
    grep -q -- '--lib --bins' "$T/cargo.quick" || { echo "FAIL $changed_path: the merge gate ran the matrices whole (no POCKETUI_TEST_QUICK)"; exit 1; }
    grep -q -- '--skip search::tests::five_thousand_games_index_and_search_in_time' "$T/cargo" || { echo "FAIL $changed_path: a nightly-only test ran"; cat "$T/cargo"; exit 1; }
    pass=$((pass + 1))
    echo "ok $changed_path: no time budget, no timing tier, matrices as their sample"
done
printf '%s\n' tests/shelf_moves.rs >"$T/tree/.gate-changed"; : >"$T/cargo"; : >"$T/cargo.quick"
GATE_FULL=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo "FAIL GATE_FULL gate"; cat "$T/out"; exit 1; }
[ ! -s "$T/cargo.quick" ] || { echo 'FAIL GATE_FULL=1 ran a matrix as its sample'; cat "$T/cargo.quick"; exit 1; }
grep -q 'timing_ -- --ignored --test-threads=1' "$T/cargo" || { echo 'FAIL GATE_FULL=1 lost the timing tier'; exit 1; }
if grep -q -- '--skip search::tests::five_thousand_games' "$T/cargo"; then echo 'FAIL GATE_FULL=1 skipped a nightly-only test'; exit 1; fi
if grep -q -- '--skip settings_first_frame_is_not_much_slower_than_the_next' "$T/cargo"; then echo 'FAIL GATE_FULL=1 skipped Settings time budget'; exit 1; fi
grep -q -- '^test --profile gate -q$' "$T/cargo" || { echo 'FAIL GATE_FULL=1 picked suites instead of running all'; cat "$T/cargo"; exit 1; }
rm "$T/tree/tests/shelf_moves.rs" "$T/tree/tests/launch_frames.rs" "$T/tree/tests/user_journeys.rs" "$T/tree/tests/settings_open.rs"
pass=$((pass + 1))
echo 'ok GATE_FULL=1 runs the budgets, the timing tier, the whole matrices and the nightly-only tests'
# The Android player tests (android_player_tests) run when the change can reach them: Android sources, text,
# translations, fonts, assets, or a library module they use. Otherwise they wait for the nightly run; the filter names them.
mkdir -p "$T/tree/android/player/src"
printf 'use pocket_ui::eject::Case;\n' >"$T/tree/src/android_player_tests.rs"
: >"$T/tree/src/eject.rs"; : >"$T/tree/src/sleep.rs"; : >"$T/tree/src/hostsys.rs"; : >"$T/tree/android/player/src/play_cards.rs"
for changed_path in src/sleep.rs src/eject.rs src/hostsys.rs android/player/src/play_cards.rs src/android_core_run.rs src/text.rs assets/i18n/de.tsv assets/consoles/new.png docs/DEVELOPING.md+src/sleep.rs; do
    case $changed_path in docs/DEVELOPING.md+src/sleep.rs) printf 'docs/DEVELOPING.md\nsrc/sleep.rs\n' >"$T/tree/.gate-changed" ;; *) printf '%s\n' "$changed_path" >"$T/tree/.gate-changed" ;; esac
    : >"$T/cargo"
    GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo "FAIL $changed_path gate"; cat "$T/out"; exit 1; }
    if grep -q -- '--skip android_player_tests::' "$T/cargo"; then skipped=1; else skipped=0; fi
    case $changed_path in src/sleep.rs|src/hostsys.rs|docs/DEVELOPING.md+src/sleep.rs) want=1 ;; *) want=0 ;; esac
    [ "$skipped" = "$want" ] || { echo "FAIL Android page tests skipped=$skipped for $changed_path (wanted $want)"; cat "$T/cargo"; exit 1; }
    pass=$((pass + 1))
    echo "ok Android page tests skipped=$skipped for $changed_path"
done
# A translation line reaches the Android pages only when its English text is drawn from a source they use (placeholders are
# cut out; anything unclear counts). Without the list of lines (a gate without git, an old caller) every translation counts.
printf 'tr("Help")\n' >"$T/tree/android/player/src/play_cards.rs"; printf 'tr("Deploying {} saves")\n' >"$T/tree/src/eject.rs"; printf 'tr("Only on the Linux shelf")\n' >"$T/tree/src/sleep.rs"
printf 'assets/i18n/de.tsv\n' >"$T/tree/.gate-changed"
for case_keys in 'Help:1' 'Deploying {n} saves:1' 'Only on the Linux shelf:0' 'Only on the Linux shelf|Help:1' 'Ab:1' '-:1' 'none:unknown'; do
    keys=${case_keys%:*}; want=${case_keys##*:}
    rm -f "$T/tree/.gate-i18n-changed"
    [ "$keys" = none ] || printf '%s\n' "$keys" | tr '|' '\n' >"$T/tree/.gate-i18n-changed"
    : >"$T/cargo"
    GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo "FAIL translation gate"; cat "$T/out"; exit 1; }
    if grep -q -- '--skip android_player_tests::' "$T/cargo"; then skipped=1; else skipped=0; fi
    [ "$want" = unknown ] && want=1 skipped_expect=0 || skipped_expect=$((1 - want))
    [ "$want" = 1 ] && skipped_expect=0
    [ "$skipped" = "$skipped_expect" ] || { echo "FAIL translation line '$keys': Android skipped=$skipped (wanted $skipped_expect)"; cat "$T/cargo"; exit 1; }
    pass=$((pass + 1))
    echo "ok translation line '$keys': Android page tests skipped=$skipped"
done
rm -f "$T/tree/.gate-i18n-changed"
printf 'pub fn s() -> u8 { 1 }\n' >"$T/tree/src/sleep.rs"
# The nightly run and the release check (GATE_FULL=1) skip nothing.
printf '%s\n' src/sleep.rs >"$T/tree/.gate-changed"
: >"$T/cargo"
GATE_FULL=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo 'FAIL full gate'; cat "$T/out"; exit 1; }
if grep -q -- '--skip' "$T/cargo"; then echo 'FAIL the full gate skipped tests'; exit 1; fi
pass=$((pass + 1))
echo 'ok the full gate skips no Android page test'
# GATE_SKIP_TESTS: known flaky tests wait for the nightly run in the merge gate; GATE_FULL=1 runs them.
: >"$T/cargo"
GATE_SKIP_TESTS='eject::tests::flaky_one the_way_back_x' GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo 'FAIL flaky skip gate'; cat "$T/out"; exit 1; }
grep -q -- '--skip eject::tests::flaky_one --skip the_way_back_x' "$T/cargo" && grep -q 'gate: left to the nightly run (flaky): eject::tests::flaky_one the_way_back_x' "$T/out" \
    || { echo 'FAIL GATE_SKIP_TESTS was not skipped'; cat "$T/cargo"; exit 1; }
: >"$T/cargo"
GATE_FULL=1 GATE_SKIP_TESTS='the_way_back_x' GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo 'FAIL flaky full gate'; cat "$T/out"; exit 1; }
if grep -q -- '--skip' "$T/cargo" || grep -q 'left to the nightly' "$T/out"; then echo 'FAIL the full gate skipped a flaky test'; exit 1; fi
pass=$((pass + 1))
echo 'ok GATE_SKIP_TESTS leaves flaky tests to the nightly run, GATE_FULL=1 runs them'
# Sources stamped by the caller (tools/remote-gate.sh: rsync --checksum --no-times) are not touched again; without the
# flag every source is (a local run, where file times say nothing about a shared target).
printf 'x\n' >"$T/tree/src/stamped.rs"; touch -d 2020-01-01 "$T/tree/src/stamped.rs"
printf '%s\n' docs/DEVELOPING.md >"$T/tree/.gate-changed"
GATE_SOURCES_STAMPED=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { cat "$T/out"; exit 1; }
[ "$(stat -c %Y "$T/tree/src/stamped.rs")" = "$(date -d 2020-01-01 +%s)" ] || { echo 'FAIL stamped sources were touched'; exit 1; }
GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { cat "$T/out"; exit 1; }
[ "$(stat -c %Y "$T/tree/src/stamped.rs")" != "$(date -d 2020-01-01 +%s)" ] || { echo 'FAIL unstamped sources were not touched'; exit 1; }
rm "$T/tree/src/stamped.rs"
pass=$((pass + 1))
echo 'ok sources the caller stamped are not touched again, others are'

printf '%s\n' docs/DEVELOPING.md >"$T/tree/.gate-changed"
: >"$T/cargo"
GATE_FIXTURE_BRICK_FAIL=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || {
    echo 'FAIL docs-only gate ran the Brick UI walk'; exit 1;
}
if grep -q -- '--features brick' "$T/cargo"; then echo 'FAIL docs-only gate built the Brick'; exit 1; fi
pass=$((pass + 1))
echo 'ok docs-only gate skips the private Brick tiers'
printf '[features]\n' >"$T/tree/Cargo.toml"
printf '%s\n' src/sleep.rs >"$T/tree/.gate-changed"
: >"$T/cargo"
GATE_FIXTURE_BRICK_FAIL=1 GATE_RUNNER=cargo sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || {
    echo 'FAIL public gate required the private Brick feature'; exit 1;
}
if grep -q -- '--features brick' "$T/cargo"; then echo 'FAIL public gate built the Brick'; exit 1; fi
pass=$((pass + 1))
echo 'ok public gate needs no private Brick feature'
# A killed parallel coordinator used to leave missing result files which the gate read as success. Only fixture
# processes are signalled here; no cargo build or real suite runs.
printf '#!/bin/sh\necho 8\n' >"$T/bin/nproc"
cat >"$T/tree/scripts/test-verify-device.sh" <<'INTERRUPT'
#!/bin/sh
kill -KILL "$PPID"
INTERRUPT
rc=0
GATE_FULL=1 GATE_PARALLEL=1 GATE_RUNNER=cargo GATE_PROFILE=gate \
    sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
if [ "$rc" != 1 ] || ! grep -q 'shell test coordinator FAILED' "$T/out" || grep -q '^GATE: ok' "$T/out"; then
    echo "FAIL interrupted shell test coordinator: exit=$rc"
    cat "$T/out"
    exit 1
fi
pass=$((pass + 1))
echo 'ok interrupted shell test coordinator cannot pass the gate'
# The name suites run when a change touches where a console's name comes from (13.11.: the nightly run found "8-bit family").
mkdir -p "$T/names/tests"
for suite in home_panel_labels spine_names text_size; do : >"$T/names/tests/$suite.rs"; done
for changed_path in src/system_names.rs src/systems.rs assets/data/systems.toml src/app_home_panel.rs assets/data/consoles.json src/library.rs; do
    picked=$(printf '%s\n' "$changed_path" | python3 "$ROOT/scripts/gate-parts.py" "$T/names" | sed -n "s/^heavy='\(.*\)'$/\1/p")
    for suite in home_panel_labels spine_names; do
        case " $picked " in *" $suite "*) ;; *) echo "FAIL $changed_path picked '$picked'"; exit 1 ;; esac
    done
    pass=$((pass + 1))
    echo "ok $changed_path runs the console-name suites"
done
# Each slow suite runs when its own layout inputs change (LAYOUT_INPUTS). 21b457727 (the Shelf look's box 1.4 times as large)
# changed only these paths; the nightly run's connections found "gespielt" alone on a line (18.11.): its gate must run the
# shelf suites.
picked=$(printf 'CHANGELOG.md\ndocs/DESIGN.md\nsrc/app_cabinet.rs\n' | python3 "$ROOT/scripts/gate-parts.py" "$T/names" | sed -n "s/^heavy='\(.*\)'$/\1/p")
for suite in connections home_panel_labels info_page; do
    case " $picked " in *" $suite "*) ;; *) echo "FAIL 21b457727's paths picked '$picked', not $suite"; exit 1 ;; esac
done
pass=$((pass + 1))
echo 'ok a change to the Shelf look (21b457727) runs the shelf suites'
# The list pages' painters run list_space (a slow suite since 18.11.2026, sample in the merge gate); another page doesn't.
: >"$T/names/tests/list_space.rs"
picked=$(printf 'src/pause_page.rs\n' | python3 "$ROOT/scripts/gate-parts.py" "$T/names" | sed -n 's/^heavy=//p' | tr -d "'")
case " $picked " in *" list_space "*) ;; *) echo "FAIL src/pause_page.rs picked '$picked', not list_space"; exit 1 ;; esac
skipped=$(printf 'src/app_sync.rs\n' | python3 "$ROOT/scripts/gate-parts.py" "$T/names" | sed -n 's/^skip=//p' | tr -d "'")
case " $skipped " in *" list_space "*) ;; *) echo "FAIL src/app_sync.rs did not leave list_space to the nightly run: skip='$skipped'"; exit 1 ;; esac
pass=$((pass + 1))
echo 'ok the list pages run list_space, other pages leave it to the nightly run'
# The reader inventory (scripts/reader-inventory.py and its TSVs) is checked by tests/data_sources.rs alone: no shell lane and
# no slow layout suite for it (19.11., the queue's most touched file); another fixture still runs every slow suite.
out=$(printf 'scripts/reader-inventory.py\ntests/fixtures/reader-inventory.tsv\ntests/fixtures/reader-coverage.tsv\ntests/fixtures/reader-audit.tsv\n' | python3 "$ROOT/scripts/gate-parts.py" "$T/names")
case $out in *"shell_tests=1"*|*"heavy='"[a-z]*) echo "FAIL the reader inventory picked shells or slow suites: $out"; exit 1 ;; esac
out=$(printf 'tests/fixtures/reader.jpg\n' | python3 "$ROOT/scripts/gate-parts.py" "$T/names")
case $out in *"heavy='"*list_space*) ;; *) echo "FAIL another fixture no longer runs the slow suites: $out"; exit 1 ;; esac
out=$(printf 'scripts/i18n-extract.py\n' | python3 "$ROOT/scripts/gate-parts.py" "$T/names")
case $out in *"shell_tests=1"*) ;; *) echo "FAIL a script the shell suites run no longer starts them: $out"; exit 1 ;; esac
pass=$((pass + 1))
echo 'ok the reader inventory runs neither the shell lanes nor the slow suites; other fixtures and scripts still do'
out=$(printf 'scripts/check-changelog.py\nscripts/test-check-changelog.py\nscripts/changelog-published.txt\nCHANGELOG.md\n' | python3 "$ROOT/scripts/gate-parts.py" "$T/names")
case $out in *"shell_tests=1"*|*"heavy='"[a-z]*) echo "FAIL the CHANGELOG guard picked shells or slow suites: $out"; exit 1 ;; esac
pass=$((pass + 1))
echo 'ok the CHANGELOG guard and its record run neither the shell lanes nor the slow suites'
# The device tables: the TOML and the generated table are read by the release routes' and the image pins' shell tests, so
# they start the shell lanes; the generator itself runs only in the fast checks and its own Rust test.
for changed_path in assets/data/devices.toml src/devices.rs; do
    out=$(printf '%s\n' "$changed_path" | python3 "$ROOT/scripts/gate-parts.py" "$T/names")
    case $out in *"shell_tests=1"*) ;; *) echo "FAIL $changed_path no longer starts the shell lanes: $out"; exit 1 ;; esac
done
out=$(printf 'scripts/devices-gen.py\n' | python3 "$ROOT/scripts/gate-parts.py" "$T/names")
case $out in *"shell_tests=1"*|*"heavy='"[a-z]*) echo "FAIL the device tables' generator picked shells or slow suites: $out"; exit 1 ;; esac
pass=$((pass + 1))
echo 'ok the device TOML and table start the shell lanes, their generator neither shells nor slow suites'
# The Android handheld view's explorer case (05.12.2026): the hint bar, the card and the notices run it; another page doesn't.
for changed_path in src/kit.rs src/game_card.rs src/app_card.rs src/main.rs src/game_box.rs src/app_nav_probe.rs tests/nav_explorer.rs; do
    out=$(printf '%s\n' "$changed_path" | python3 "$ROOT/scripts/gate-parts.py" "$T/names")
    case $out in *"nav_android=1"*) ;; *) echo "FAIL $changed_path did not pick the Android navigation case: $out"; exit 1 ;; esac
done
out=$(printf 'src/app_sync.rs\n' | python3 "$ROOT/scripts/gate-parts.py" "$T/names")
case $out in *"nav_android=0"*) ;; *) echo "FAIL src/app_sync.rs picked the Android navigation case: $out"; exit 1 ;; esac
pass=$((pass + 1))
echo 'ok the hint bar, the card and the notices run the Android navigation case; other pages leave it to the nightly run'
# Every source the input lists name is a real file (a misspelt or renamed one would quietly pick nothing), and every suite
# they name is a HEAVY one.
python3 - "$ROOT" <<'PY' || exit 1
import importlib.util, re, sys
from pathlib import Path
root = Path(sys.argv[1])
spec = importlib.util.spec_from_file_location("gate_parts", root / "scripts/gate-parts.py")
gp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gp)
text = (root / "scripts/gate-parts.py").read_text()
names = {n for v in re.findall(r'^_[A-Z_]+ = r"([^"]+)"', text, re.M) for n in v.split("|")}
missing = sorted(n for n in names if not (root / "src" / f"{n}.rs").exists())
unknown = sorted(set(gp.LAYOUT_INPUTS) - set(gp.HEAVY))
if missing or unknown:
    print(f"FAIL layout inputs: no src/<name>.rs for {missing}; not HEAVY: {unknown}")
    sys.exit(1)
PY
pass=$((pass + 1))
echo 'ok every layout input names a real source and a slow suite'
# The proof behind GATE_SOURCES_STAMPED: a copy by rsync --checksum --no-times is rebuilt by cargo wherever a source changed.
sh "$ROOT/scripts/test-gate-stamp.sh" >"$T/stamp.out" 2>&1 || { echo 'FAIL source stamping'; cat "$T/stamp.out"; exit 1; }
pass=$((pass + 1))
echo 'ok a changed source is always rebuilt after the caller stamped it (scripts/test-gate-stamp.sh)'
python3 -I "$ROOT/scripts/test-gate-select.py" "$ROOT" >"$T/select.out" 2>&1 || { echo 'FAIL gate-select real-tree self-test'; cat "$T/select.out"; exit 1; }
pass=$((pass + 1))
echo 'ok gate-select real-tree and fail-closed self-test passed (scripts/test-gate-select.py)'
# GATE_FAIL_FAST and fast1/fast2 merge-gate nextest partitioning (isolated fixture with nextest stand-in).
mkdir -p "$T/ff/scripts" "$T/ff/src" "$T/ff/tests" "$T/ff/.config" "$T/ffbin" "$T/fflogs"
cp -R "$T/tree/deploy" "$T/ff/deploy"
for s in scripts/test-verify-device.sh scripts/test-check-core-licences.sh scripts/image/test-grub-checks.sh scripts/image/test-bios-checks.sh scripts/test-check-release-tree.sh scripts/image/test-rocknix-source.sh scripts/image/test-h700-pins.sh scripts/image/test-storage-budget.sh scripts/image/test-first-boot-sim.sh; do
    mkdir -p "$T/ff/$(dirname "$s")"; printf '#!/bin/sh\nexit 0\n' >"$T/ff/$s"
done
for s in scripts/image/test-receipts.py scripts/test-device-portability.py scripts/test-device-transfer.py scripts/android/test-release-check.py scripts/test-package-complete.py; do
    mkdir -p "$T/ff/$(dirname "$s")"; printf 'import sys\nsys.exit(0)\n' >"$T/ff/$s"
done
cat >"$T/ff/scripts/test-paperplane.py" <<'FFPP'
import sys
cls = sys.argv[1] if len(sys.argv) > 1 else "all"
print(f"test_game_saves_before_the_session_ends (__main__.{cls}) ... ok\nRan 1 test in 0.001s\n\nOK")
FFPP
sed -e "s|/tmp/gate-|$T/fflogs/gate-|g" -e 's|^export PATH=.*|export PATH="$GATE_FIXTURE_BIN:$PATH"|' "$ROOT/scripts/gate.sh" >"$T/ff/scripts/gate.sh"
sed "s|/tmp/gate-|$T/fflogs/gate-|g" "$ROOT/scripts/gate-shell.sh" >"$T/ff/scripts/gate-shell.sh"
for f in check-compile.sh test-timing.sh gate-select.py gate-parts.py gate-cpus.py gate-comments.py; do
    cp "$ROOT/scripts/$f" "$T/ff/scripts/$f"
done
printf '[profile.default]\ntest-threads = 4\n' >"$T/ff/.config/nextest.toml"
printf '[features]\nbrick = []\n' >"$T/ff/Cargo.toml"
cp "$ROOT/tests/button_layout.rs" "$T/ff/tests/button_layout.rs"; cp "$T/bin/list-button-layout" "$T/ffbin/list-button-layout"
: >"$T/ff/src/sleep.rs"; : >"$T/ff/src/brick_hw.rs"
for s in user_journeys library_files text_size brick_settings_walk; do : >"$T/ff/tests/$s.rs"; done
cat >"$T/ffbin/cargo" <<'FFCARGO'
#!/bin/sh
printf '%s\n' "$*" >>"$FF_CARGO_LOG"
case " $* " in
    *" nextest --version "*) echo "cargo-nextest 0.9.150"; exit 0 ;;
    *" nextest list "*) exec list-button-layout "$@" ;;
    *" nextest run "*)
        printf 'QUICK=%s ALL=%s %s\n' "${POCKETUI_TEST_QUICK:-}" "${POCKETUI_TEST_ALL_LANGS:-}" "$*" >>"$FF_NEXTEST_LOG"
        [ -z "${FF_THREADS_LOG:-}" ] || printf '%s %s\n' "${NEXTEST_TEST_THREADS:-}" "$*" >>"$FF_THREADS_LOG"
        if [ -n "${FF_EVENTS:-}" ]; then
            case " $* " in
                *" --features brick "*)
                    printf 'brick-tests target=%s\n' "${CARGO_TARGET_DIR:-}" >>"$FF_EVENTS"
                    if [ "${FF_BRICK_TEST_FAIL:-0}" = 1 ]; then
                        echo '        FAIL [   0.010s] (1/2) pocket-ui::bin/pocket-ui settings_visibility_by_profile_stand_in'
                        exit 1
                    fi ;;
                *)
                    printf 'runner-start target=%s\n' "${CARGO_TARGET_DIR:-}" >>"$FF_EVENTS"
                    # The runner goes on until the Brick build ended beside it (or gives up after 3 s: none runs), and a while
                    # longer: tests of the Brick lane that don't wait for it would come before its end.
                    n=0; while ! grep -q '^brick-build-end' "$FF_EVENTS" && [ "$n" -lt 30 ]; do sleep 0.1; n=$((n + 1)); done
                    sleep 0.5
                    printf 'runner-end\n' >>"$FF_EVENTS" ;;
            esac
        fi
        if [ "${FF_NEXTEST_FAIL:-0}" = 1 ]; then
            echo '        FAIL [   0.010s] (1/2) pocket-ui::user_journeys simulated_red_test'
            echo '     Summary [   0.020s] 1 tests run: 0 passed, 1 failed'
            exit 1
        fi
        echo '     Summary [   0.100s] 12 tests run: 12 passed, 0 skipped'
        exit 0 ;;
    *"test "*" --features brick "*)
        if [ -n "${FF_EVENTS:-}" ]; then
            printf 'brick-build-start target=%s jobs=%s\n' "${CARGO_TARGET_DIR:-}" "${CARGO_BUILD_JOBS:-}" >>"$FF_EVENTS"
            # The build ends only once the runner has been seen beside it (or never, after 10 s: it stood alone).
            n=0; while ! grep -q '^runner-start' "$FF_EVENTS" && [ "$n" -lt 100 ]; do sleep 0.1; n=$((n + 1)); done
            printf 'brick-build-end\n' >>"$FF_EVENTS"
            [ "${FF_BRICK_BUILD_FAIL:-0}" = 0 ] || { echo 'error: could not compile (stand-in)'; exit 101; }
        fi
        if [ "${FF_SLOW_BRICK:-0}" = 1 ]; then
            [ -z "${FF_SLOW_PID:-}" ] || echo "$$" >"$FF_SLOW_PID"
            sleep "${FF_SLOW_SECONDS:-20}"
        fi
        case " $* " in *" --no-run "*) exit 0 ;; esac ;;
    *" --no-run "*) exit 0 ;;
esac
echo 'test result: ok. 1 passed'
FFCARGO
printf '#!/bin/sh\necho 8\n' >"$T/ffbin/nproc"
chmod +x "$T/ffbin/cargo" "$T/ffbin/nproc"
printf 'src/sleep.rs\n' >"$T/ff/.gate-changed"
# 1. Default nextest uses --no-fail-fast; GATE_FAIL_FAST=1 uses --fail-fast; GATE_FULL=1 ignores GATE_FAIL_FAST=1.
: >"$T/ff.cargo"; : >"$T/ff.nextest"
GATE_FIXTURE_BIN="$T/ffbin" FF_CARGO_LOG="$T/ff.cargo" FF_NEXTEST_LOG="$T/ff.nextest" \
    GATE_PARALLEL=0 GATE_RUNNER=nextest sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.out" 2>&1 || { cat "$T/ff.out"; exit 1; }
grep -q -- '--no-fail-fast' "$T/ff.nextest" && ! grep -q -- '--fail-fast' "$T/ff.nextest" \
    || { echo 'FAIL default nextest did not keep --no-fail-fast'; cat "$T/ff.nextest"; exit 1; }
: >"$T/ff.cargo"; : >"$T/ff.nextest"
GATE_FIXTURE_BIN="$T/ffbin" FF_CARGO_LOG="$T/ff.cargo" FF_NEXTEST_LOG="$T/ff.nextest" \
    GATE_FAIL_FAST=1 GATE_PARALLEL=0 GATE_RUNNER=nextest sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.out" 2>&1 || { cat "$T/ff.out"; exit 1; }
grep -q -- '--fail-fast' "$T/ff.nextest" && ! grep -q -- '--no-fail-fast' "$T/ff.nextest" \
    || { echo 'FAIL GATE_FAIL_FAST=1 did not pass --fail-fast'; cat "$T/ff.nextest"; exit 1; }
: >"$T/ff.cargo"; : >"$T/ff.nextest"
GATE_FIXTURE_BIN="$T/ffbin" FF_CARGO_LOG="$T/ff.cargo" FF_NEXTEST_LOG="$T/ff.nextest" \
    GATE_FULL=1 GATE_FAIL_FAST=1 GATE_PARALLEL=0 GATE_RUNNER=nextest sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.out" 2>&1 || { cat "$T/ff.out"; exit 1; }
grep -q -- '--no-fail-fast' "$T/ff.nextest" && ! grep -q -- '--fail-fast' "$T/ff.nextest" \
    || { echo 'FAIL GATE_FULL=1 did not override GATE_FAIL_FAST=1 back to --no-fail-fast'; cat "$T/ff.nextest"; exit 1; }
pass=$((pass + 1))
echo 'ok GATE_FAIL_FAST=1 switches merge-gate nextest to --fail-fast while default and GATE_FULL=1 keep --no-fail-fast'
# 2. GATE_FAIL_FAST=1 red nextest stops early: skips doctests and cancels a slow parallel Brick lane in < 5 s.
printf 'src/brick_hw.rs\n' >"$T/ff/.gate-changed"
: >"$T/ff.cargo"; : >"$T/ff.nextest"
ff_t0=$(date +%s); rc=0
GATE_FIXTURE_BIN="$T/ffbin" FF_CARGO_LOG="$T/ff.cargo" FF_NEXTEST_LOG="$T/ff.nextest" FF_NEXTEST_FAIL=1 FF_SLOW_BRICK=1 \
    GATE_EXCLUSIVE=1 GATE_PARALLEL=1 GATE_BRICK_PARALLEL=1 GATE_FAIL_FAST=1 GATE_RUNNER=nextest \
    sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.out" 2>&1 || rc=$?
ff_took=$(( $(date +%s) - ff_t0 ))
[ "$rc" = 1 ] && [ "$ff_took" -lt 8 ] && grep -q 'gate: fail-fast: nextest failed' "$T/ff.out" \
    && grep -q 'GATE: tests FAILED' "$T/ff.out" && grep -q 'simulated_red_test' "$T/ff.out" \
    && ! grep -q -- '--doc' "$T/ff.cargo" \
    || { echo "FAIL GATE_FAIL_FAST=1 early stop (rc=$rc took=${ff_took}s)"; cat "$T/ff.out"; cat "$T/ff.cargo"; exit 1; }
pass=$((pass + 1))
echo "ok GATE_FAIL_FAST=1 red nextest cancels slow parallel Brick lane and skips doctests (${ff_took} s)"
# 3. fast1 + fast2 merge-gate nextest partitioning: identical targets/filters/quick env, disjoint 1/2 vs 2/2.
printf 'src/sleep.rs\n' >"$T/ff/.gate-changed"
: >"$T/ff.cargo1"; : >"$T/ff.nt1"
GATE_FIXTURE_BIN="$T/ffbin" FF_CARGO_LOG="$T/ff.cargo1" FF_NEXTEST_LOG="$T/ff.nt1" \
    GATE_SHARD=fast1 GATE_NEXTEST_PART=1/2 GATE_FAIL_FAST=1 GATE_SKIP_TESTS='flaky_case_a' GATE_PARALLEL=0 GATE_RUNNER=nextest \
    sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.out1" 2>&1 || { echo 'FAIL fast1'; cat "$T/ff.out1"; exit 1; }
: >"$T/ff.cargo2"; : >"$T/ff.nt2"
GATE_FIXTURE_BIN="$T/ffbin" FF_CARGO_LOG="$T/ff.cargo2" FF_NEXTEST_LOG="$T/ff.nt2" \
    GATE_SHARD=fast2 GATE_NEXTEST_PART=2/2 GATE_FAIL_FAST=1 GATE_SKIP_TESTS='flaky_case_a' GATE_PARALLEL=0 GATE_RUNNER=nextest \
    sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.out2" 2>&1 || { echo 'FAIL fast2'; cat "$T/ff.out2"; exit 1; }
nt1_norm=$(sed 's/count:1\/2/count:X\/2/' "$T/ff.nt1")
nt2_norm=$(sed 's/count:2\/2/count:X\/2/' "$T/ff.nt2")
[ -n "$nt1_norm" ] && [ "$nt1_norm" = "$nt2_norm" ] \
    || { echo 'FAIL fast1 and fast2 nextest invocations differed beyond partition index'; echo "fast1: $nt1_norm"; echo "fast2: $nt2_norm"; exit 1; }
grep -q -- 'count:1/2' "$T/ff.nt1" && grep -q -- 'count:2/2' "$T/ff.nt2" \
    && grep -q 'QUICK=1' "$T/ff.nt2" && grep -q 'flaky_case_a' "$T/ff.nt2" && grep -q 'android_player_tests' "$T/ff.nt2" \
    && ! grep -q -- '^check ' "$T/ff.cargo2" && ! grep -q -- '--doc' "$T/ff.cargo2" \
    || { echo 'FAIL fast2 ran wrong commands or missed filters'; cat "$T/ff.cargo2"; cat "$T/ff.nt2"; exit 1; }
[ "$(grep -o -- '--test library_files' "$T/ff.nt1" | wc -l)" = 1 ] \
    || { echo 'FAIL the merge gate lost library_files or ran it twice'; cat "$T/ff.nt1"; exit 1; }
# fast1/fast2 must be refused with GATE_FULL=1 (never pollute full-suite receipts).
for bad_fast in "GATE_SHARD=fast1 GATE_FULL=1" "GATE_SHARD=fast2 GATE_FULL=1" "GATE_FAIL_FAST=2"; do
    rc=0; env GATE_FIXTURE_BIN="$T/ffbin" $bad_fast GATE_RUNNER=nextest sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.bad" 2>&1 || rc=$?
    [ "$rc" = 2 ] || { echo "FAIL $bad_fast not refused (exit $rc)"; cat "$T/ff.bad"; exit 1; }
done
# fast2 skips cleanly on docs-only trees when .gate-select=docs, and fails closed (runs tests) when .gate-select is missing/full.
printf 'docs/DEVELOPING.md\n' >"$T/ff/.gate-changed"
printf 'docs\n' >"$T/ff/.gate-select"
: >"$T/ff.cargo2"; : >"$T/ff.nt2"
GATE_FIXTURE_BIN="$T/ffbin" FF_CARGO_LOG="$T/ff.cargo2" FF_NEXTEST_LOG="$T/ff.nt2" \
    GATE_SHARD=fast2 GATE_NEXTEST_PART=2/2 GATE_PARALLEL=0 GATE_RUNNER=nextest \
    sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.out2" 2>&1 || { echo 'FAIL fast2 docs-only'; cat "$T/ff.out2"; exit 1; }
[ ! -s "$T/ff.nt2" ] && grep -q '^GATE: ok (0 passed)' "$T/ff.out2" \
    || { echo 'FAIL fast2 did not skip docs-only cleanly'; cat "$T/ff.out2"; cat "$T/ff.nt2"; exit 1; }
mkdir -p "$T/ff/docs/user"
printf '# New page\n' >"$T/ff/docs/user/new-page.md"
printf 'docs/user/new-page.md\n' >"$T/ff/.gate-changed"
rm -f "$T/ff/.gate-select"
: >"$T/ff.cargo2"; : >"$T/ff.nt2"
GATE_FIXTURE_BIN="$T/ffbin" FF_CARGO_LOG="$T/ff.cargo2" FF_NEXTEST_LOG="$T/ff.nt2" \
    GATE_SHARD=fast2 GATE_NEXTEST_PART=2/2 GATE_PARALLEL=0 GATE_RUNNER=nextest \
    sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.out2" 2>&1 || { echo 'FAIL fast2 missing .gate-select'; cat "$T/ff.out2"; exit 1; }
[ -s "$T/ff.nt2" ] && grep -q '^GATE: ok (12 passed)' "$T/ff.out2" \
    || { echo 'FAIL fast2 skipped when .gate-select was missing'; cat "$T/ff.out2"; exit 1; }
rm -f "$T/ff/docs/user/new-page.md"
pass=$((pass + 1))
echo 'ok GATE_SHARD fast1/fast2 split merge-gate nextest identically, refuse GATE_FULL=1, skip docs-only with .gate-select, and fail closed without it'
# 4. GATE_SHARD=fast-brick and GATE_SKIP_BRICK=1 guards (B-026).
for bad_brick in \
    "GATE_SHARD=fast-brick GATE_FULL=1" \
    "GATE_SHARD=fast-brick GATE_NEXTEST_PART=1/2" \
    "GATE_SKIP_BRICK=1 GATE_SHARD=all" \
    "GATE_SKIP_BRICK=1 GATE_SHARD=main GATE_FULL=1" \
    "GATE_SKIP_BRICK=1 GATE_SHARD=fast1 GATE_FULL=1" \
    "GATE_SKIP_BRICK=2 GATE_SHARD=fast1"; do
    rc=0; env GATE_FIXTURE_BIN="$T/ffbin" $bad_brick GATE_RUNNER=nextest sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.bad" 2>&1 || rc=$?
    [ "$rc" = 2 ] || { echo "FAIL $bad_brick not refused (exit $rc)"; cat "$T/ff.bad"; exit 1; }
done
# fast-brick skips docs-only (with .gate-select=docs) and non-Brick changes cleanly with 0 passed.
printf 'docs/DEVELOPING.md\n' >"$T/ff/.gate-changed"
printf 'docs\n' >"$T/ff/.gate-select"
: >"$T/ff.cargo"; : >"$T/ff.nextest"
GATE_FIXTURE_BIN="$T/ffbin" FF_CARGO_LOG="$T/ff.cargo" FF_NEXTEST_LOG="$T/ff.nextest" \
    GATE_SHARD=fast-brick GATE_PARALLEL=0 GATE_RUNNER=nextest sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.out" 2>&1 \
    || { echo 'FAIL fast-brick docs-only'; cat "$T/ff.out"; exit 1; }
[ ! -s "$T/ff.cargo" ] && grep -q '^GATE: ok (0 passed)' "$T/ff.out" \
    || { echo 'FAIL fast-brick did not skip docs-only cleanly'; cat "$T/ff.out"; cat "$T/ff.cargo"; exit 1; }
rm -f "$T/ff/.gate-select"
printf 'src/sleep.rs\n' >"$T/ff/.gate-changed"
: >"$T/ff.cargo"; : >"$T/ff.nextest"
GATE_FIXTURE_BIN="$T/ffbin" FF_CARGO_LOG="$T/ff.cargo" FF_NEXTEST_LOG="$T/ff.nextest" \
    GATE_SHARD=fast-brick GATE_PARALLEL=0 GATE_RUNNER=nextest sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.out" 2>&1 \
    || { echo 'FAIL fast-brick non-brick'; cat "$T/ff.out"; exit 1; }
[ ! -s "$T/ff.cargo" ] && grep -q '^GATE: ok (0 passed)' "$T/ff.out" \
    || { echo 'FAIL fast-brick did not skip non-brick cleanly'; cat "$T/ff.out"; cat "$T/ff.cargo"; exit 1; }
# On a Brick change, fast1 with GATE_SKIP_BRICK=1 skips Brick while fast-brick runs the exact same Brick selection via --no-run + nextest.
printf 'src/brick_hw.rs\n' >"$T/ff/.gate-changed"
: >"$T/ff.cargo1"; : >"$T/ff.nt1"
GATE_FIXTURE_BIN="$T/ffbin" FF_CARGO_LOG="$T/ff.cargo1" FF_NEXTEST_LOG="$T/ff.nt1" \
    GATE_SHARD=fast1 GATE_NEXTEST_PART=1/2 GATE_SKIP_BRICK=1 GATE_PARALLEL=0 GATE_RUNNER=nextest \
    sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.out1" 2>&1 || { echo 'FAIL fast1 skip-brick'; cat "$T/ff.out1"; exit 1; }
! grep -q 'test .*--features brick' "$T/ff.cargo1" && grep -q 'run in the fast-brick shard' "$T/ff.out1" \
    || { echo 'FAIL fast1 GATE_SKIP_BRICK=1 still ran Brick tests'; cat "$T/ff.cargo1"; cat "$T/ff.out1"; exit 1; }
: >"$T/ff.cargob"; : >"$T/ff.ntb"
GATE_FIXTURE_BIN="$T/ffbin" FF_CARGO_LOG="$T/ff.cargob" FF_NEXTEST_LOG="$T/ff.ntb" \
    GATE_SHARD=fast-brick GATE_PARALLEL=0 GATE_RUNNER=nextest \
    sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.outb" 2>&1 || { echo 'FAIL fast-brick brick change'; cat "$T/ff.outb"; exit 1; }
grep -q -- '--no-run .*--features brick' "$T/ff.cargob" \
    && grep -q -- '--features brick .*--test button_layout --test brick_settings_walk --test text_size' "$T/ff.ntb" \
    && grep -q '^GATE: ok (12 passed)' "$T/ff.outb" \
    || { echo 'FAIL fast-brick did not run batched compile + nextest'; cat "$T/ff.cargob"; cat "$T/ff.ntb"; cat "$T/ff.outb"; exit 1; }
# Revert-proof: a failing Brick test fails GATE_SHARD=fast-brick with exit 1 and GATE: Brick tests FAILED.
rc=0
GATE_FIXTURE_BIN="$T/ffbin" FF_CARGO_LOG="$T/ff.cargob" FF_NEXTEST_LOG="$T/ff.ntb" FF_NEXTEST_FAIL=1 \
    GATE_SHARD=fast-brick GATE_PARALLEL=0 GATE_RUNNER=nextest \
    sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.outb" 2>&1 || rc=$?
[ "$rc" = 1 ] && grep -q '^GATE: Brick tests FAILED' "$T/ff.outb" \
    || { echo "FAIL red fast-brick must exit 1 with GATE: Brick tests FAILED (rc=$rc)"; cat "$T/ff.outb"; exit 1; }
pass=$((pass + 1))
echo 'ok GATE_SHARD=fast-brick and GATE_SKIP_BRICK=1 guard rails, batched nextest and red verdict work'
# The same with nextest: a missing file, an empty filter or one lost test is red before anything runs.
for how in file corpus controller slider; do
    break_layout "$T/ff" "$how"
    : >"$T/ff.cargob"; : >"$T/ff.ntb"; rc=0
    GATE_FIXTURE_BIN="$T/ffbin" FF_CARGO_LOG="$T/ff.cargob" FF_NEXTEST_LOG="$T/ff.ntb" \
        GATE_SHARD=fast-brick GATE_PARALLEL=0 GATE_RUNNER=nextest \
        sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.outb" 2>&1 || rc=$?
    [ "$rc" = 1 ] && grep -q '^error: Brick stage: ' "$T/ff.outb" && [ ! -s "$T/ff.ntb" ] \
        || { echo "FAIL fast-brick without its $how passed (exit $rc)"; cat "$T/ff.outb"; cat "$T/ff.ntb"; exit 1; }
done
cp "$ROOT/tests/button_layout.rs" "$T/ff/tests/button_layout.rs"
pass=$((pass + 1))
echo 'ok nextest fast-brick is red without tests/button_layout.rs, its corpus, one controller or the slider'
# 5. The Brick stage never builds the library's tests (a second build of 5 to 10 minutes), whatever changed: one batched build,
#    then the selected tests. GATE_BRICK_SERIAL_LIB_PREBUILD=1 of an older queue helper changes nothing.
: >"$T/ff/src/settings_visibility_snapshot.rs"
mkdir -p "$T/ff/assets/i18n"
printf 'Hello\tHallo\n' >"$T/ff/assets/i18n/de.tsv"
for changed_path in src/brick_hw.rs assets/i18n/de.tsv src/sleep.rs; do
    case $changed_path in
        src/brick_hw.rs) wanted='--features brick --bin pocket-ui --test button_layout --test brick_settings_walk --test text_size' ;;
        assets/*)        wanted='--features brick --bin pocket-ui --test brick_settings_walk --test text_size' ;;
        *)               wanted='--features brick --bin pocket-ui --no-fail-fast' ;;
    esac
    printf '%s\n' "$changed_path" >"$T/ff/.gate-changed"
    : >"$T/ff.cargob"; : >"$T/ff.ntb"
    GATE_FIXTURE_BIN="$T/ffbin" FF_CARGO_LOG="$T/ff.cargob" FF_NEXTEST_LOG="$T/ff.ntb" \
        GATE_SHARD=fast-brick GATE_BRICK_SERIAL_LIB_PREBUILD=1 GATE_PARALLEL=0 GATE_RUNNER=nextest \
        sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.outb" 2>&1 || { echo "FAIL fast-brick for $changed_path"; cat "$T/ff.outb"; exit 1; }
    ! grep -q -- '--lib' "$T/ff.cargob" && [ "$(grep -c -- '--no-run' "$T/ff.cargob")" = 1 ] \
        && grep -q -- "$wanted" "$T/ff.ntb" && grep -q -- 'settings_visibility_by_profile' "$T/ff.ntb" \
        || { echo "FAIL fast-brick for $changed_path built the library tests, built twice or lost '$wanted'"; cat "$T/ff.cargob"; cat "$T/ff.ntb"; exit 1; }
    if [ "$changed_path" = src/brick_hw.rs ]; then
        grep -qF -- '(kind(test) & binary(=button_layout) & (test(/^input_corpus_tests::/) | test(=brick_hw::tests::the_saved_slider_choice_reaches_the_card_watcher)))' "$T/ff.ntb" \
            || { echo 'FAIL fast-brick lost the corpus or slider filter'; cat "$T/ff.ntb"; exit 1; }
    elif grep -q button_layout "$T/ff.ntb"; then echo "FAIL $changed_path ran the corpus"; exit 1; fi
done
pass=$((pass + 1))
echo 'ok the Brick stage builds once and never the library tests: Brick path, translation, any other change'
# 6. Brick check only (brick_full=0 && brick_text=0): its one build overlaps the runner, which keeps all its threads; its two
#    tests wait for the runner. Without the parallel lane (GATE_BRICK_PARALLEL=0, or the cargo fallback, whose tests don't
#    wait) the check runs after the runner, as before.
printf 'src/sleep.rs\n' >"$T/ff/.gate-changed"
# small_gate LABEL [VAR=value...]: one gate of that change; its exit code in $rc.
small_gate() {
    small_label=$1; shift
    : >"$T/ff.cargo"; : >"$T/ff.nextest"; : >"$T/ff.threads"; : >"$T/ff.events"; rm -f "$T"/fflogs/gate-brick-*
    rc=0
    env GATE_FIXTURE_BIN="$T/ffbin" FF_CARGO_LOG="$T/ff.cargo" FF_NEXTEST_LOG="$T/ff.nextest" FF_THREADS_LOG="$T/ff.threads" \
        FF_EVENTS="$T/ff.events" GATE_EXCLUSIVE=1 GATE_PARALLEL=1 GATE_TEST_THREADS=8 "$@" \
        sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.out" 2>&1 || rc=$?
}
small_bad() { echo "FAIL $small_label: $1 (exit $rc)"; cat "$T/ff.out" "$T/ff.events" "$T/ff.threads" "$T/ff.nextest"; exit 1; }
events() { sed 's/ .*//' "$T/ff.events" | tr '\n' ' '; }
small_filter='(kind(bin) & binary(=pocket-ui) & test(settings_visibility_by_profile))'
small_gate 'small Brick check beside the runner' GATE_BRICK_PARALLEL=1 GATE_RUNNER=nextest
[ "$rc" = 0 ] && grep -q '^GATE: ok (' "$T/ff.out" || small_bad 'not green'
case $(events) in
    'brick-build-start runner-start brick-build-end runner-end brick-tests '|'runner-start brick-build-start brick-build-end runner-end brick-tests ') ;;
    *) small_bad "wrong order: $(events)" ;;
esac
runner_target=$(sed -n 's/^runner-start target=//p' "$T/ff.events")
build_target=$(sed -n 's/^brick-build-start target=\(.*\) jobs=.*/\1/p' "$T/ff.events")
[ -n "$build_target" ] && [ "$build_target" != "$runner_target" ] && grep -qxF "brick-tests target=$build_target" "$T/ff.events" \
    || small_bad "the Brick build shares the runner's target '$runner_target'"
grep -q '^brick-build-start .* jobs=[12]$' "$T/ff.events" || small_bad 'more than two build jobs beside the runner'
[ "$(grep -c -- '--features brick' "$T/ff.nextest")" = 1 ] && grep -qF -- "--features brick --bin pocket-ui --no-fail-fast -E $small_filter" "$T/ff.nextest" \
    && [ "$(grep -c '^test --no-run .*--features brick --bin pocket-ui$' "$T/ff.cargo")" = 1 ] && ! grep -q -- '--features brick.*--lib' "$T/ff.cargo" \
    || small_bad 'other than one build of the program and its settings_visibility_by_profile tests'
grep -q '^8 nextest run --cargo-profile gate --lib --bins' "$T/ff.threads" || small_bad 'the runner lost threads'
[ -s "$T/fflogs/gate-brick-ff.log" ] && ! grep -q 'features brick' "$T/fflogs/gate-test-ff.log" || small_bad "no Brick log of its own"
for red in FF_BRICK_BUILD_FAIL FF_BRICK_TEST_FAIL; do
    small_gate "small Brick check with $red" GATE_BRICK_PARALLEL=1 GATE_RUNNER=nextest "$red=1"
    [ "$rc" = 1 ] && grep -q '^GATE: Brick tests FAILED' "$T/ff.out" && ! grep -q '^GATE: ok' "$T/ff.out" || small_bad 'a red Brick lane passed'
    case $red:$(events) in *BUILD*brick-tests*) small_bad 'tests ran after a failed build' ;; esac
done
small_gate 'small Brick check, lane off' GATE_BRICK_PARALLEL=0 GATE_RUNNER=nextest
[ "$rc" = 0 ] && [ "$(events)" = 'runner-start runner-end brick-build-start brick-build-end brick-tests ' ] \
    && ! grep -q 'parallel Brick lane started' "$T/ff.out" && grep -qF -- "$small_filter" "$T/ff.nextest" \
    && grep -q '^8 nextest run --cargo-profile gate --lib --bins' "$T/ff.threads" || small_bad "not serial with every thread: $(events)"
small_gate 'small Brick check with cargo' GATE_BRICK_PARALLEL=1 GATE_RUNNER=cargo FF_EVENTS=
[ "$rc" = 0 ] && ! grep -q 'parallel Brick lane started' "$T/ff.out" \
    && [ "$(grep -n -- '--doc' "$T/ff.cargo" | cut -d: -f1)" -lt "$(grep -n -- '--features brick --bin pocket-ui -q settings_visibility_by_profile' "$T/ff.cargo" | cut -d: -f1)" ] \
    || small_bad 'the cargo fallback did not stay after the runner'
# A gate that ends early takes the small lane's build with it: --fail-fast, and a signal while the gate waits for the lane.
small_gate 'small Brick build after fail-fast' GATE_BRICK_PARALLEL=1 GATE_RUNNER=nextest GATE_FAIL_FAST=1 FF_NEXTEST_FAIL=1 FF_EVENTS= \
    FF_SLOW_BRICK=1 FF_SLOW_SECONDS=61 FF_SLOW_PID="$T/ff.slow"
[ "$rc" = 1 ] && grep -q 'gate: fail-fast: nextest failed' "$T/ff.out" || small_bad 'fail-fast did not stop the gate'
# The stand-in build's own process, and the sleep it waits in.
build_left() { [ -s "$T/ff.slow" ] && { kill -0 "$(cat "$T/ff.slow")" 2>/dev/null || [ -n "$(ps -o pid= --ppid "$(cat "$T/ff.slow")" 2>/dev/null)" ]; }; }
build_gone() { n=0; while build_left && [ "$n" -lt 50 ]; do sleep 0.1; n=$((n + 1)); done; ! build_left; }
build_gone || small_bad 'the Brick build outlived the gate'
rm -f "$T/ff.slow"; : >"$T/ff.cargo"; small_label='small Brick build after a signal'
env GATE_FIXTURE_BIN="$T/ffbin" FF_CARGO_LOG="$T/ff.cargo" FF_NEXTEST_LOG="$T/ff.nextest" GATE_EXCLUSIVE=1 GATE_PARALLEL=1 GATE_BRICK_PARALLEL=1 \
    GATE_RUNNER=nextest FF_SLOW_BRICK=1 FF_SLOW_SECONDS=61 FF_SLOW_PID="$T/ff.slow" sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.out" 2>&1 &
gate_pid=$!
n=0; while { [ ! -s "$T/ff.slow" ] || ! grep -q -- '--doc' "$T/ff.cargo"; } && [ "$n" -lt 300 ]; do sleep 0.1; n=$((n + 1)); done
sleep 1
rc=0; build_left || small_bad 'the slow build was not running before the signal'
kill -TERM "$gate_pid"; wait "$gate_pid" || rc=$?
[ "$rc" = 143 ] && build_gone || small_bad 'the Brick build outlived the gate'
# Contrast: brick_full=1 enables parallel Brick lane and reserves 2 threads from main nextest (8 -> 6).
printf 'src/brick_hw.rs\n' >"$T/ff/.gate-changed"
: >"$T/ff.cargo"; : >"$T/ff.nextest"; : >"$T/ff.threads"
GATE_FIXTURE_BIN="$T/ffbin" FF_CARGO_LOG="$T/ff.cargo" FF_NEXTEST_LOG="$T/ff.nextest" FF_THREADS_LOG="$T/ff.threads" \
    GATE_EXCLUSIVE=1 GATE_PARALLEL=1 GATE_BRICK_PARALLEL=auto GATE_TEST_THREADS=8 GATE_RUNNER=nextest \
    sh "$T/ff/scripts/gate.sh" "$T/ff" >"$T/ff.out" 2>&1 || { echo 'FAIL brick full parallel path'; cat "$T/ff.out"; exit 1; }
grep -q 'parallel Brick lane started' "$T/ff.out" \
    && grep -q '^6 nextest run --cargo-profile gate --lib --bins' "$T/ff.threads" \
    || { echo 'FAIL brick_full=1 did not activate parallel Brick lane with 6 main threads'; cat "$T/ff.out"; cat "$T/ff.threads"; exit 1; }
pass=$((pass + 1))
echo 'ok the small Brick check builds beside the runner with every thread and tests after it; off, with cargo, red and stopped too; brick_full=1 keeps its lane'
# Manual medium lane extra checks (systems.md, troubleshooting.md, red/empty manual::, GATE_FULL=1) and
# scripts short lane (allowlisted PaperPlane helper, critical start.sh in main gate, remote .gate-select fail-closed).
cat >"$T/tree/scripts/test-verify-device.sh" <<'SUITE'
#!/bin/sh
printf '%s\n' "$0" >>"$GATE_FIXTURE_CALLS"
SUITE
printf '#!/bin/sh\necho 1\n' >"$T/bin/nproc"
mkdir -p "$T/tree/deploy/paperplane/frontend/overlay/frontend/pocket-ui/app/hwroot/usr/bin"
printf '#!/bin/sh\necho 50\n' >"$T/tree/deploy/paperplane/frontend/overlay/frontend/pocket-ui/app/hwroot/usr/bin/brightness"
printf '#!/bin/sh\necho start\n' >"$T/tree/deploy/paperplane/frontend/overlay/frontend/pocket-ui/start.sh"
cat >"$T/tree/scripts/test-paperplane.py" <<'PPSTUB'
import os, sys
cls = sys.argv[1] if len(sys.argv) > 1 else "all"
with open(os.environ["GATE_FIXTURE_CALLS"] + ".pp", "a") as f:
    f.write(cls + "\n")
if os.environ.get("GATE_FIXTURE_PP_FAIL") == "1":
    print("FAIL test_game_saves_before_the_session_ends")
    sys.exit(1)
if os.environ.get("GATE_FIXTURE_PP_NO_GUARD") == "1":
    print(f"test_other (__main__.{cls}) ... ok\nRan 1 test in 0.001s\n\nOK")
    sys.exit(0)
print(f"test_game_saves_before_the_session_ends (__main__.{cls}) ... ok\nRan 2 tests in 0.001s\n\nOK")
PPSTUB
# 1. Manual lane runs systems:: for docs/user/systems.md and contact_address for troubleshooting.md; fails on red/empty manual::.
printf 'docs/user/systems.md\n' >"$T/tree/.gate-changed"
: >"$T/cargo"; : >"$T/calls"
GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo 'FAIL manual lane for systems.md'; cat "$T/out"; exit 1; }
grep -q 'gate: manual-only;' "$T/out" && grep -q -- ' systems:: ' "$T/cargo" && ! grep -q -- '--no-run' "$T/cargo" || { echo 'FAIL manual lane missed systems::'; cat "$T/cargo"; exit 1; }
printf 'docs/user/troubleshooting.md\n' >"$T/tree/.gate-changed"
: >"$T/cargo"
GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo 'FAIL manual lane for troubleshooting.md'; cat "$T/out"; exit 1; }
grep -q -- ' report::tests::contact_address_is_the_same_everywhere ' "$T/cargo" || { echo 'FAIL manual lane missed report contact test'; cat "$T/cargo"; exit 1; }
for which in MANUAL_FAIL MANUAL_EMPTY NOTICE_FAIL NOTICE_EMPTY; do
    rc=0
    env "GATE_FIXTURE_${which}=1" GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
    [ "$rc" = 1 ] && grep -q 'manual/documentation/i18n checks FAILED' "$T/out" || { echo "FAIL manual lane $which hidden"; cat "$T/out"; exit 1; }
done
printf 'README.md\n' >"$T/tree/.gate-changed"
for which in COMMUNITY_FAIL COMMUNITY_EMPTY REPORT_FAIL REPORT_EMPTY; do
    rc=0
    env "GATE_FIXTURE_${which}=1" GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
    [ "$rc" = 1 ] && grep -q 'documentation/i18n checks FAILED' "$T/out" || { echo "FAIL docs lane $which hidden"; cat "$T/out"; exit 1; }
done
pass=$((pass + 1))
echo 'ok manual lane runs notice:: and docs lane runs app_community:: + report contact check (red/empty fail)'

# 2. Scripts short lane: allowlisted brightness skips Cargo completely and runs Frontend + BusyBox with save-guard.
pp_bright='deploy/paperplane/frontend/overlay/frontend/pocket-ui/app/hwroot/usr/bin/brightness'
printf '%s\n' "$pp_bright" >"$T/tree/.gate-changed"
: >"$T/cargo"; : >"$T/calls"; : >"$T/calls.pp"
GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo 'FAIL scripts lane for brightness'; cat "$T/out"; exit 1; }
[ ! -s "$T/cargo" ] && grep -q 'gate: scripts-only;' "$T/out" && grep -q '^GATE: ok (4 passed)' "$T/out" \
    && grep -qx 'Frontend' "$T/calls.pp" && grep -qx 'BusyBox' "$T/calls.pp" \
    || { echo 'FAIL scripts lane built cargo or missed Frontend/BusyBox'; cat "$T/out"; cat "$T/cargo"; exit 1; }
for bad_pp in GATE_FIXTURE_PP_FAIL=1 GATE_FIXTURE_PP_NO_GUARD=1; do
    rc=0
    env "$bad_pp" GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
    [ "$rc" = 1 ] && grep -q 'GATE: script checks FAILED' "$T/out" || { echo "FAIL scripts lane $bad_pp passed"; cat "$T/out"; exit 1; }
done
# GATE_FULL=1 bypasses scripts lane and runs the complete gate + PaperPlane in main gate.
: >"$T/cargo"; : >"$T/calls.pp"
GATE_FULL=1 GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo 'FAIL GATE_FULL=1 on brightness'; cat "$T/out"; exit 1; }
grep -q 'timing_ -- --ignored' "$T/cargo" && grep -qx 'Frontend' "$T/calls.pp" && grep -qx 'BusyBox' "$T/calls.pp" \
    || { echo 'FAIL GATE_FULL=1 did not run full gate + PaperPlane'; cat "$T/out"; exit 1; }
pass=$((pass + 1))
echo 'ok scripts lane skips Cargo, verifies Frontend+BusyBox+save-guard, and GATE_FULL=1 bypasses it'

# 3. Critical PaperPlane start.sh stays on the main gate AND runs PaperPlane tests in gate-shell.sh.
printf 'deploy/paperplane/frontend/overlay/frontend/pocket-ui/start.sh\n' >"$T/tree/.gate-changed"
: >"$T/cargo"; : >"$T/calls.pp"
GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo 'FAIL main gate on start.sh'; cat "$T/out"; exit 1; }
grep -q -- '--no-run' "$T/cargo" && ! grep -q 'scripts-only' "$T/out" && grep -qx 'Frontend' "$T/calls.pp" && grep -qx 'BusyBox' "$T/calls.pp" \
    || { echo 'FAIL critical start.sh did not stay full or missed main-gate PaperPlane tests'; cat "$T/out"; exit 1; }
rc=0
GATE_FIXTURE_PP_FAIL=1 GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
[ "$rc" = 1 ] && grep -q 'GATE: PaperPlane tests FAILED' "$T/out" || { echo 'FAIL red PaperPlane in main gate passed'; cat "$T/out"; exit 1; }
pass=$((pass + 1))
echo 'ok critical PaperPlane start.sh stays on full gate and runs mandatory PaperPlane tests there'

# 4. Remote .gate-select + .gate-lane-changed: speculative scripts train works, while .gate-select=full forces full.
printf 'src/main.rs\n%s\n' "$pp_bright" >"$T/tree/.gate-changed"
printf '%s\n' "$pp_bright" >"$T/tree/.gate-lane-changed"
printf 'scripts\n' >"$T/tree/.gate-select"
: >"$T/cargo"; : >"$T/calls.pp"
GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo 'FAIL speculative scripts .gate-select'; cat "$T/out"; exit 1; }
[ ! -s "$T/cargo" ] && grep -q 'gate: scripts-only;' "$T/out" || { echo 'FAIL speculative scripts lane ran cargo'; cat "$T/out"; exit 1; }
printf 'README.md\n' >"$T/tree/.gate-changed"
printf 'README.md\n' >"$T/tree/.gate-lane-changed"
printf 'full\n' >"$T/tree/.gate-select"
: >"$T/cargo"
GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo 'FAIL remote .gate-select=full'; cat "$T/out"; exit 1; }
grep -q -- '--no-run' "$T/cargo" && ! grep -q 'docs-only' "$T/out" || { echo 'FAIL remote .gate-select=full did not force full gate'; cat "$T/out"; exit 1; }
rm -f "$T/tree/.gate-select" "$T/tree/.gate-lane-changed" "$T/tree/scripts/test-paperplane.py" "$T/calls.pp"
pass=$((pass + 1))
echo 'ok remote .gate-select respects speculative short lanes and fails closed on full'

# 5. Split shards (fast-brick / fast2) fail closed when .gate-select is missing or full, and 0 Brick tests is red.
mkdir -p "$T/tree/docs/user" "$T/tree/src"
printf '[features]\nbrick = []\n' >"$T/tree/Cargo.toml"
printf '# New page\n' >"$T/tree/docs/user/new-page.md"
: >"$T/tree/src/settings_visibility_snapshot.rs"
printf 'docs/user/new-page.md\n' >"$T/tree/.gate-changed"
rm -f "$T/tree/.gate-select" "$T/tree/.gate-lane-changed"
: >"$T/cargo"
GATE_SHARD=fast-brick GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo 'FAIL fast-brick without .gate-select'; cat "$T/out"; exit 1; }
grep -q -- '--features brick' "$T/cargo" && ! grep -q 'skipped: short/medium lane' "$T/out" \
    || { echo 'FAIL fast-brick skipped without .gate-select'; cat "$T/out"; cat "$T/cargo"; exit 1; }
rc=0
GATE_FIXTURE_BRICK_EMPTY=1 GATE_SHARD=fast-brick GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
[ "$rc" = 1 ] && grep -q 'ran 0 tests' "$T/out" || { echo 'FAIL fast-brick 0 tests passed green'; cat "$T/out"; exit 1; }
printf 'full\n' >"$T/tree/.gate-select"
: >"$T/cargo"
GATE_SHARD=fast-brick GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || { echo 'FAIL fast-brick with .gate-select=full'; cat "$T/out"; exit 1; }
grep -q -- '--features brick' "$T/cargo" && ! grep -q 'skipped: short/medium lane' "$T/out" \
    || { echo 'FAIL fast-brick skipped on .gate-select=full'; cat "$T/out"; exit 1; }
rm -f "$T/tree/.gate-select" "$T/tree/docs/user/new-page.md" "$T/tree/src/settings_visibility_snapshot.rs"
pass=$((pass + 1))
echo 'ok split fast-brick fails closed on missing/full .gate-select and fails red on 0 tests'

# 6. Deleted PaperPlane suite fails red when GATE_RUN_PAPERPLANE=1; renamed PaperPlane start.sh still runs PaperPlane;
#    and a sabotaged gate-select.py cannot approve its own branch (origin/main selector + GATE_TOOLS guard + self-tests).
printf 'deploy/paperplane/frontend/overlay/frontend/pocket-ui/start.sh\n' >"$T/tree/.gate-changed"
rm -f "$T/tree/scripts/test-paperplane.py"
rc=0
GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$T/tree/scripts/gate.sh" "$T/tree" >"$T/out" 2>&1 || rc=$?
[ "$rc" = 1 ] && grep -q 'GATE: PaperPlane tests FAILED' "$T/out" \
    || { echo 'FAIL deleted test-paperplane.py passed green'; cat "$T/out"; exit 1; }

G="$T/git-audit"
mkdir -p "$G"
cp -R "$T/tree/." "$G/"
rm -f "$G/.gate-changed" "$G/.gate-select" "$G/.gate-lane" "$G/.gate-lane-changed"
cat >"$G/scripts/test-paperplane.py" <<'PPGIT'
import os, sys
cls = sys.argv[1] if len(sys.argv) > 1 else "all"
with open(os.environ["GATE_FIXTURE_CALLS"] + ".ppgit", "a") as f:
    f.write(cls + "\n")
print(f"test_game_saves_before_the_session_ends (__main__.{cls}) ... ok\nRan 2 tests in 0.001s\n\nOK")
PPGIT
printf '#!/bin/sh\nprintf "selftest\\n" >>"$GATE_FIXTURE_CALLS.self"\n' >"$G/scripts/test-run-tmp.sh"
chmod +x "$G/scripts/test-run-tmp.sh"
mkdir -p "$G/src"
printf 'fn main() {}\n' >"$G/src/main.rs"
git -C "$G" init -q -b main
git -C "$G" config user.name test
git -C "$G" config user.email test@local
git -C "$G" add .
git -C "$G" commit -qm base
git -C "$G" update-ref refs/remotes/origin/main "$(git -C "$G" rev-parse HEAD)"

# 6a. git mv start.sh out of deploy/paperplane/frontend/: --no-renames keeps old path so PaperPlane tests run.
git -C "$G" checkout -qb move-start
git -C "$G" mv deploy/paperplane/frontend/overlay/frontend/pocket-ui/start.sh deploy/paperplane/start.sh
git -C "$G" commit -qm 'move start.sh'
: >"$T/cargo"; : >"$T/calls"; : >"$T/calls.ppgit"
GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$G/scripts/gate.sh" "$G" >"$T/out" 2>&1 || { echo 'FAIL git mv start.sh'; cat "$T/out"; exit 1; }
grep -qx 'Frontend' "$T/calls.ppgit" && grep -qx 'BusyBox' "$T/calls.ppgit" \
    || { echo 'FAIL git mv start.sh skipped PaperPlane tests'; cat "$T/out"; exit 1; }

# 6b. Sabotaged gate-select.py returning "manual" + Rust edit stays full and runs gate self-tests.
git -C "$G" checkout -q main
git -C "$G" checkout -qb sabotage-selector
printf '#!/usr/bin/env python3\nprint("manual")\n' >"$G/scripts/gate-select.py"
printf 'fn main() { let _ = 1; }\n' >"$G/src/main.rs"
git -C "$G" commit -qam 'sabotage selector'
: >"$T/cargo"; : >"$T/calls"; : >"$T/calls.self"
GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate sh "$G/scripts/gate.sh" "$G" >"$T/out" 2>&1 || { echo 'FAIL sabotage selector test'; cat "$T/out"; exit 1; }
grep -q -- '--no-run' "$T/cargo" && ! grep -q 'manual-only' "$T/out" && grep -q 'selftest' "$T/calls.self" \
    || { echo 'FAIL sabotaged gate-select.py approved itself or skipped self-tests'; cat "$T/out"; cat "$T/cargo"; exit 1; }
pass=$((pass + 1))
echo 'ok deleted PaperPlane suite is red, git mv keeps PaperPlane tests, and sabotaged gate-select.py stays full with self-tests'

echo "$pass gate path-selection checks passed"
