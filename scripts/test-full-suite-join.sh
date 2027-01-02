#!/bin/sh
# The sharded full suite end to end on a throwaway repository with a stand-in cargo (no build): scripts/full-suite.sh
# --shard main and --shard brick write shard receipts, scripts/full-suite-join.py joins them into one gate-full-v1 receipt,
# scripts/code-sha.py --check lets a README-only commit carry it and refuses a one-line Rust change. Then every way a join
# must refuse: a red or missing half, two mains, shards of different commits, a log that lacks its half or changed after.
set -eu
for v in $(env | sed -n 's/^\(GATE_[A-Za-z0-9_]*\)=.*/\1/p'); do unset "$v"; done
ROOT=$(cd "$(dirname "$0")/.." && pwd)
T=$(mktemp -d "${TMPDIR:-/tmp}/full-suite-join.XXXXXX")
trap 'rm -rf "$T"' EXIT HUP INT TERM
R=$T/tree
mkdir -p "$R/scripts" "$R/src" "$R/tests" "$R/.config" "$T/bin" "$T/logs"
printf '[profile.default]\ntest-threads = 4\n' >"$R/.config/nextest.toml"
sed -e "s|/tmp/gate-|$T/logs/gate-|g" -e 's|^export PATH=.*|export PATH="$GATE_FIXTURE_BIN:$PATH"|' "$ROOT/scripts/gate.sh" >"$R/scripts/gate.sh"
sed "s|/tmp/gate-|$T/logs/gate-|g" "$ROOT/scripts/gate-shell.sh" >"$R/scripts/gate-shell.sh"
for f in check-compile.sh test-timing.sh gate-select.py gate-parts.py gate-cpus.py full-suite.sh code-sha.py full-suite-join.py; do cp "$ROOT/scripts/$f" "$R/scripts/$f"; done
printf '[package]\nname = "pocket-ui"\nversion = "0.11.1"\n[features]\nbrick = []\n' >"$R/Cargo.toml"
printf 'pub fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n' >"$R/src/lib.rs"
for s in button_layout brick_settings_walk text_size long_titles search_titles nav_explorer; do : >"$R/tests/$s.rs"; done
printf '# pocket-ui\n' >"$R/README.md"
printf '.gate-changed\n' >"$R/.gitignore"
# The shell suites of the full gate as stand-ins (the same list as scripts/test-gate-paths.sh)
for suite in deploy/test-run-pocket-ui.sh scripts/test-verify-device.sh scripts/test-check-core-licences.sh \
    deploy/package/test-package.sh deploy/test-grub-quiet.sh scripts/image/test-grub-checks.sh scripts/image/test-bios-checks.sh scripts/test-check-release-tree.sh scripts/image/test-rocknix-source.sh scripts/image/test-h700-pins.sh scripts/image/test-storage-budget.sh deploy/fat/test-hook.sh \
    deploy/image/test-mount-storage.sh scripts/image/test-first-boot-sim.sh deploy/darkos/test-make-port.sh; do
    mkdir -p "$R/$(dirname "$suite")"; printf '#!/bin/sh\nexit 0\n' >"$R/$suite"
done
for suite in scripts/image/test-receipts.py scripts/test-device-portability.py scripts/test-device-transfer.py scripts/android/test-release-check.py scripts/test-package-complete.py; do
    mkdir -p "$R/$(dirname "$suite")"; printf 'import sys\nsys.exit(0)\n' >"$R/$suite"
done
cat >"$R/scripts/test-paperplane.py" <<'PPSTUB'
import sys
cls = sys.argv[1] if len(sys.argv) > 1 else "all"
print(f"test_game_saves_before_the_session_ends (__main__.{cls}) ... ok\nRan 1 test in 0.001s\n\nOK")
PPSTUB
cat >"$T/bin/cargo" <<'CARGO'
#!/bin/sh
printf '%s\n' "$*" >>"$FIXTURE_CARGO"
case " $* " in
    *" nextest --version "*) echo "cargo-nextest 0.9.99"; exit 0 ;;
    *" --test button_layout -q -- --list "*)
        for n in $(sed -n '/^brick_corpus_names="/,/"$/p' scripts/gate.sh | sed 's/^brick_corpus_names=//' | tr -d '"'); do echo "input_corpus_tests::$n: test"; done
        echo "brick_hw::tests::the_saved_slider_choice_reaches_the_card_watcher: test"; exit 0 ;;
    *" nextest run "*)
        case " $* " in *" --partition count:2/"*) [ "${FIXTURE_MAIN2_FAIL:-0}" = 0 ] || exit 1 ;; esac
        echo '     Summary [   1.000s] 10 tests run: 10 passed, 10 skipped'
        exit 0 ;;
esac
# real durations for the stages the evidence checks (the Brick stage and the serial timing tier)
case " $* " in *" --features brick "*|*" timing_ "*) sleep 1 ;; esac
case " $* " in *" --features brick --test brick_settings_walk "*) [ "${FIXTURE_BRICK_FAIL:-0}" = 0 ] || exit 1 ;; esac
echo 'test result: ok. 1 passed'
CARGO
chmod +x "$T/bin/cargo"
printf '#!/bin/sh\necho 1\n' >"$T/bin/nproc"; chmod +x "$T/bin/nproc"
export GATE_FIXTURE_BIN="$T/bin" FIXTURE_CARGO="$T/cargo" TMPDIR="$T" GATE_EXCLUSIVE=0 GATE_PARALLEL=0 GATE_RUNNER=cargo GATE_PROFILE=gate
git -C "$R" init -q && git -C "$R" add -A && git -C "$R" -c user.name=t -c user.email=t@example.invalid commit -qm base
pass=0
ok() { pass=$((pass + 1)); echo "ok $1"; }
fail() { echo "FAIL $1"; exit 1; }
J="python3 -I $R/scripts/full-suite-join.py"
shard() { # shard NAME OUT [PART]: a shard run of the tree, its receipt OUT.json and log OUT.log
    p=${3:-}
    rc=0; (cd "$R" && sh scripts/full-suite.sh --receipt "$2.json" --shard "$1" ${p:+--partition "$p"} "$R") >"$2.log" 2>&1 || rc=$?
    return $rc
}
shard main "$T/main" || { cat "$T/main.log"; fail "main shard red"; }
shard brick "$T/brick" || { cat "$T/brick.log"; fail "brick shard red"; }
python3 -I - "$T/main.json" "$T/brick.json" <<'PY' || fail "shard receipts"
import json, sys
m, b = (json.load(open(p)) for p in sys.argv[1:])
assert m["kind"] == b["kind"] == "full-suite-shard" and (m["shard"], b["shard"]) == ("main", "brick"), (m, b)
assert m["sha"] == b["sha"] and len(m["code_sha"]) == 64 and m["code_sha"] == b["code_sha"]
PY
ok "full-suite.sh --shard main / brick: green shard receipts of one commit with its code fingerprint"
out=$($J join "$T/full.json" "$T/main.json:$T/main.log" "$T/brick.json:$T/brick.log") || fail "join refused: $out"
$J verify "$T/full.json" >/dev/null || fail "the joined receipt does not verify: $($J verify "$T/full.json")"
python3 -I -c 'import json,sys; r=json.load(open(sys.argv[1])); assert r["kind"]=="full-suite" and [s["shard"] for s in r["shards"]]==["brick","main"]' "$T/full.json" \
    || fail "joined receipt shape"
ok "join: one gate-full-v1 receipt from the two shards, its evidence verifies"
# A release text commit carries it; one line of Rust does not.
printf 'release notes\n' >>"$R/README.md"; git -C "$R" commit -qam readme
python3 -I "$R/scripts/code-sha.py" --repo "$R" --check "$T/full.json" >/dev/null || fail "a README-only commit did not carry the joined suite"
sed -i 's/a + b/a.wrapping_add(b)/' "$R/src/lib.rs"; git -C "$R" commit -qam rust
rc=0; python3 -I "$R/scripts/code-sha.py" --repo "$R" --check "$T/full.json" >/dev/null || rc=$?
[ "$rc" = 1 ] || fail "a one-line Rust change carried the joined suite"
ok "the joined receipt carries to a README-only commit, not to a changed .rs line"
git -C "$R" reset -q --hard HEAD~2

refuse() { # refuse LABEL ARGS...
    label=$1; shift
    rm -f "$T/x.json"; rc=0; $J join "$T/x.json" "$@" >"$T/out" 2>&1 || rc=$?
    [ "$rc" = 1 ] && [ ! -e "$T/x.json" ] || { cat "$T/out"; fail "join accepted: $label"; }
    ok "join refuses: $label"
}
refuse "two main shards" "$T/main.json:$T/main.log" "$T/main.json:$T/main.log"
refuse "one shard only" "$T/main.json:$T/main.log"
refuse "the main log given for the brick shard" "$T/main.json:$T/main.log" "$T/brick.json:$T/main.log"
python3 -I -c 'import json,sys; r=json.load(open(sys.argv[1])); r["sha"]="1"*40; json.dump(r,open(sys.argv[2],"w"))' "$T/brick.json" "$T/other.json"
refuse "shards of different commits" "$T/main.json:$T/main.log" "$T/other.json:$T/brick.log"
python3 -I -c 'import json,sys; r=json.load(open(sys.argv[1])); r["verdict"]="red"; json.dump(r,open(sys.argv[2],"w"))' "$T/brick.json" "$T/red.json"
refuse "a red shard" "$T/main.json:$T/main.log" "$T/red.json:$T/brick.log"
rc=0; FIXTURE_BRICK_FAIL=1 shard brick "$T/brick-red" || rc=$?
[ "$rc" = 1 ] && [ ! -e "$T/brick-red.json" ] || fail "a red Brick walk left a shard receipt"
ok "a red Brick walk fails its shard and writes no receipt"
python3 -I -c 'import json,sys; r=json.load(open(sys.argv[1])); r["kind"]="full-suite"; r.pop("shard"); json.dump(r,open(sys.argv[2],"w"))' "$T/main.json" "$T/single.json"
refuse "a whole-suite receipt as a shard" "$T/single.json:$T/main.log" "$T/brick.json:$T/brick.log"
cp "$T/full.json" "$T/full2.json"; printf 'edited\n' >>"$T/brick.log"
rc=0; $J verify "$T/full2.json" >"$T/out" || rc=$?
[ "$rc" = 1 ] && grep -q 'changed since the join' "$T/out" || fail "a shard log edited after the join still verifies"
ok "verify refuses a shard log changed after the join"
rc=0; python3 -I "$R/scripts/code-sha.py" --repo "$R" --check "$T/main.json" >/dev/null || rc=$?
[ "$rc" = 1 ] || fail "a lone shard receipt carried a full suite"
ok "a lone shard receipt never carries a full suite"

# Multi-host partitioned full suite (main1 count:1/2 + main2 count:2/2 + brick, and 3-way 1/3..3/3 + brick)
GATE_RUNNER=nextest shard main1 "$T/main1" || { cat "$T/main1.log"; fail "main1 shard red"; }
GATE_RUNNER=nextest shard main2 "$T/main2" || { cat "$T/main2.log"; fail "main2 shard red"; }
python3 -I - "$T/main1.json" "$T/main2.json" "$T/brick.json" <<'PY' || fail "partitioned shard receipts"
import json, sys
m1, m2, b = (json.load(open(p)) for p in sys.argv[1:])
assert m1["gate_full"] is True and m2["gate_full"] is True and b["gate_full"] is True
assert (m1["shard"], m1["partition"], m1["partition_index"], m1["partition_total"]) == ("main1", "count:1/2", 1, 2)
assert (m2["shard"], m2["partition"], m2["partition_index"], m2["partition_total"]) == ("main2", "count:2/2", 2, 2)
assert m1["sha"] == m2["sha"] == b["sha"] and m1["tree"] == m2["tree"] == b["tree"] and m1["code_sha"] == m2["code_sha"] == b["code_sha"]
PY
ok "full-suite.sh --shard main1 / main2: green partitioned receipts with gate_full=true"
out=$($J join "$T/full-part.json" "$T/main1.json:$T/main1.log" "$T/main2.json:$T/main2.log" "$T/brick.json:$T/brick.log") || fail "3-shard join refused: $out"
$J verify "$T/full-part.json" >/dev/null || fail "3-shard joined receipt does not verify: $($J verify "$T/full-part.json")"
python3 -I -c 'import json,sys; r=json.load(open(sys.argv[1])); assert r["kind"]=="full-suite" and r["gate_full"] is True and r["partitions"]=={"scheme":"count","total":2} and [s["shard"] for s in r["shards"]]==["brick","main1","main2"]' "$T/full-part.json" \
    || fail "3-shard joined receipt shape"
ok "join + verify: main1 (1/2) + main2 (2/2) + brick -> one verified gate-full-v1 receipt"
# README-only commit carries the 3-shard receipt; a Rust change refuses it.
printf 'more notes\n' >>"$R/README.md"; git -C "$R" commit -qam readme2
python3 -I "$R/scripts/code-sha.py" --repo "$R" --check "$T/full-part.json" >/dev/null || fail "README-only commit did not carry 3-shard receipt"
sed -i 's/a + b/a.saturating_add(b)/' "$R/src/lib.rs"; git -C "$R" commit -qam rust2
rc=0; python3 -I "$R/scripts/code-sha.py" --repo "$R" --check "$T/full-part.json" >/dev/null || rc=$?
[ "$rc" = 1 ] || fail "Rust change carried 3-shard receipt"
git -C "$R" reset -q --hard HEAD~2
ok "3-shard joined receipt carries to README-only commit, refuses Rust change"

# 3-way nextest partition (1/3 + 2/3 + 3/3 + brick)
GATE_RUNNER=nextest shard main1 "$T/p1" 1/3 || { cat "$T/p1.log"; fail "main1 1/3 red"; }
GATE_RUNNER=nextest shard main2 "$T/p2" 2/3 || { cat "$T/p2.log"; fail "main2 2/3 red"; }
GATE_RUNNER=nextest shard main3 "$T/p3" 3/3 || { cat "$T/p3.log"; fail "main3 3/3 red"; }
out=$($J join "$T/full-3way.json" "$T/p1.json:$T/p1.log" "$T/p2.json:$T/p2.log" "$T/p3.json:$T/p3.log" "$T/brick.json:$T/brick.log") || fail "4-shard join refused: $out"
$J verify "$T/full-3way.json" >/dev/null || fail "4-shard receipt does not verify"
ok "join + verify: 3-way partition 1/3 + 2/3 + 3/3 + brick"

# Fail-closed partition refusals (including revert-proof: missing 2/2 must fail hard!)
refuse "missing partition 2/2 (main1 + brick only)" "$T/main1.json:$T/main1.log" "$T/brick.json:$T/brick.log"
refuse "missing partition 1/2 (main2 + brick only)" "$T/main2.json:$T/main2.log" "$T/brick.json:$T/brick.log"
refuse "missing middle partition 2/3 (1/3 + 3/3 + brick)" "$T/p1.json:$T/p1.log" "$T/p3.json:$T/p3.log" "$T/brick.json:$T/brick.log"
refuse "duplicate partition (main1 + main1 + brick)" "$T/main1.json:$T/main1.log" "$T/main1.json:$T/main1.log" "$T/brick.json:$T/brick.log"
refuse "mismatched partition totals (1/2 + 2/3 + brick)" "$T/main1.json:$T/main1.log" "$T/p2.json:$T/p2.log" "$T/brick.json:$T/brick.log"
refuse "mixing unpartitioned main with main2" "$T/main.json:$T/main.log" "$T/main2.json:$T/main2.log" "$T/brick.json:$T/brick.log"
refuse "missing brick shard (main1 + main2 only)" "$T/main1.json:$T/main1.log" "$T/main2.json:$T/main2.log"
refuse "wrong partition log (main1 log given for main2)" "$T/main1.json:$T/main1.log" "$T/main2.json:$T/main1.log" "$T/brick.json:$T/brick.log"
python3 -I -c 'import json,sys; r=json.load(open(sys.argv[1])); r["sha"]="2"*40; json.dump(r,open(sys.argv[2],"w"))' "$T/main2.json" "$T/m2-bad-sha.json"
refuse "main2 commit mismatch" "$T/main1.json:$T/main1.log" "$T/m2-bad-sha.json:$T/main2.log" "$T/brick.json:$T/brick.log"
python3 -I -c 'import json,sys; r=json.load(open(sys.argv[1])); r["gate_full"]=False; json.dump(r,open(sys.argv[2],"w"))' "$T/main2.json" "$T/m2-not-full.json"
refuse "main2 gate_full=false" "$T/main1.json:$T/main1.log" "$T/m2-not-full.json:$T/main2.log" "$T/brick.json:$T/brick.log"
python3 -I -c 'import json,sys; r=json.load(open(sys.argv[1])); r.pop("gate_full",None); json.dump(r,open(sys.argv[2],"w"))' "$T/main2.json" "$T/m2-no-gf.json"
refuse "main2 missing gate_full" "$T/main1.json:$T/main1.log" "$T/m2-no-gf.json:$T/main2.log" "$T/brick.json:$T/brick.log"
rc=0; GATE_RUNNER=nextest FIXTURE_MAIN2_FAIL=1 shard main2 "$T/main2-red" || rc=$?
[ "$rc" = 1 ] && [ ! -e "$T/main2-red.json" ] || fail "a red main2 shard left a receipt"
ok "a red main2 shard fails and writes no receipt"
python3 -I -c 'import json,sys; r=json.load(open(sys.argv[1])); r["shards"]=[s for s in r["shards"] if s["shard"]!="main2"]; json.dump(r,open(sys.argv[2],"w"))' "$T/full-part.json" "$T/full-drop-m2.json"
rc=0; $J verify "$T/full-drop-m2.json" >"$T/out" 2>&1 || rc=$?
[ "$rc" = 1 ] && grep -q 'incomplete or duplicate partitions' "$T/out" || { cat "$T/out"; fail "verify accepted receipt with missing main2 shard"; }
ok "verify refuses joined receipt with missing main2 partition"
cp "$T/full-part.json" "$T/full-part2.json"; printf 'tampered\n' >>"$T/main2.log"
rc=0; $J verify "$T/full-part2.json" >"$T/out" 2>&1 || rc=$?
[ "$rc" = 1 ] && grep -q 'changed since the join' "$T/out" || { cat "$T/out"; fail "verify accepted tampered main2 log"; }
ok "verify refuses main2 log tampered after join"
echo "$pass full-suite join checks passed"
