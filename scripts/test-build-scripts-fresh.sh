#!/bin/sh
# test-build-scripts-fresh.sh: scripts/build-scripts-fresh.py against the 27.11.2026 trap, with real cargo on a tiny
# crate built like android/handheld (its build.rs takes a shared one in with #[path]): the shared build script gains a
# file the library includes, but arrives with an OLD file time (rsync keeps times). Without the tool cargo runs the old
# build script and the library does not compile; with it, it does, also going A -> B -> A between two checkouts on one
# target folder and with a second profile. Needs cargo (no network, no crates); ~15 s.
set -u
cd "$(dirname "$0")/.." || exit 2
export PATH=$HOME/.cargo/bin:$PATH
command -v cargo >/dev/null 2>&1 || { echo "test-build-scripts-fresh: SKIPPED (no cargo)"; exit 0; }
tool="python3 -I $PWD/scripts/build-scripts-fresh.py"
work=$(mktemp -d "${TMPDIR:-/tmp}/bsf.XXXXXX") || exit 2
trap 'rm -rf "$work"' EXIT INT TERM
fail=0
ok() { echo "ok    $1"; }
bad() { echo "FAIL  $1"; [ -n "${2:-}" ] && printf '%s\n' "$2" | tail -5; fail=1; }

old_version() { # <dir>: the crate before the change, file times of 2020
    d=$1; mkdir -p "$d/src" "$d/shared"
    printf '[package]\nname = "bsf-fixture"\nversion = "0.0.0"\nedition = "2021"\nbuild = "build.rs"\n[lib]\npath = "src/lib.rs"\n[profile.other]\ninherits = "dev"\n' > "$d/Cargo.toml"
    printf '#[path = "shared/build.rs"]\nmod shared;\nfn main() { shared::build(); }\n' > "$d/build.rs"
    printf 'pub fn build() {}\n' > "$d/shared/build.rs"
    printf 'pub fn f() -> u32 { 1 }\n' > "$d/src/lib.rs"
    touch -d "2020-01-01 00:00" "$d/build.rs" "$d/shared/build.rs" "$d/src/lib.rs" "$d/Cargo.toml"
}
new_version() { # <dir>: the shared build script writes a file the library includes; its file time is the OLD one
    d=$1; old_version "$d"
    printf 'pub fn build() {\n    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("dev.txt");\n    std::fs::write(out, "x").unwrap();\n}\n' > "$d/shared/build.rs"
    printf 'pub fn f() -> &'"'"'static str { include_str!(concat!(env!("OUT_DIR"), "/dev.txt")) }\n' > "$d/src/lib.rs"
    touch -d "2020-01-01 00:00" "$d/shared/build.rs"   # the library that includes it is new (its own new time)
}
T=$work/target   # one target folder for both checkouts, as on a gate host
build() { # <dir> [profile]: cargo check of the checkout, with or without the tool ($with)
    p=${2:-dev}
    if [ "$with" = 1 ]; then CARGO_TARGET_DIR=$T $tool "$T" "$1" -- cargo check --offline -q --profile "$p" --manifest-path "$1/Cargo.toml" >"$work/out" 2>&1
    else CARGO_TARGET_DIR=$T cargo check --offline -q --profile "$p" --manifest-path "$1/Cargo.toml" >"$work/out" 2>&1; fi
}

# 1. without the tool: the trap itself (the fixture shows it: the old program runs, dev.txt is missing)
with=0; old_version "$work/a"; build "$work/a" || bad "fixture: first build" "$(cat "$work/out")"
new_version "$work/a"
if build "$work/a"; then bad "fixture: cargo compiled the old-time build script again by itself (no trap shown)"
elif grep -q "dev.txt" "$work/out"; then ok "without the tool: the old build script runs, dev.txt is missing (the 27.11. trap)"
else bad "fixture: failed for another reason" "$(cat "$work/out")"; fi

# 2. with the tool: two checkouts (A old, B new) on one target, A -> B -> A -> B, and a second profile
rm -rf "$T" "$work/a"; with=1
old_version "$work/a"; new_version "$work/b"
build "$work/a" || bad "A (old) builds" "$(cat "$work/out")"
build "$work/b" && ok "B (new) after A on one target: compiled again by content" || bad "B (new) after A" "$(cat "$work/out")"
build "$work/a" && build "$work/b" && ok "A -> B again: each gets its own build script" || bad "A -> B again" "$(cat "$work/out")"
build "$work/b" other && ok "B in a second profile: its own program compiled again too" || bad "B, second profile" "$(cat "$work/out")"
# same content again: nothing touched
before=$(stat -c %Y "$work/b/build.rs")
build "$work/b" && [ "$before" = "$(stat -c %Y "$work/b/build.rs")" ] && ok "same content: nothing touched" || bad "same content: touched or failed"
# the command's status is passed on; a usage error is 2
CARGO_TARGET_DIR=$T $tool "$T" "$work/b" -- false; [ $? -eq 1 ] && ok "the command's exit status is passed on" || bad "exit status"
$tool "$T" >/dev/null 2>&1; [ $? -eq 2 ] && ok "usage error: exit 2" || bad "usage error"
# a failed build keeps no stamp: the next one looks again (and touches again)
new_version "$work/c"; printf 'pub fn f() -> u32 { "x" }\n' > "$work/c/src/lib.rs"
build "$work/c"; msg1=$(CARGO_TARGET_DIR=$T $tool "$T" "$work/c" -- true 2>&1)
printf '%s' "$msg1" | grep -q "compiled again" && ok "a failed build keeps no stamp" || bad "a failed build kept its stamp"
# A green, then B failing after its build script ran, then A again: A looks again (B's program may be in the folder)
rm -rf "$T"; old_version "$work/a"; build "$work/a"; build "$work/c"
msg2=$(CARGO_TARGET_DIR=$T $tool "$T" "$work/a" -- true 2>&1)
printf '%s' "$msg2" | grep -q "compiled again" && ok "after another tree's failed build, the next one looks again" || bad "A trusted its stamp after B failed"
# a target folder with a space in its path
mkdir -p "$work/sp ace"; CARGO_TARGET_DIR="$work/sp ace/t" $tool "$work/sp ace/t" "$work/b" -- true >/dev/null 2>&1 && ok "a target path with a space" || bad "a target path with a space"
# --release and --profile release are one kind
python3 -I - "$PWD/scripts/build-scripts-fresh.py" <<'PYK' && ok "--release and --profile release are one kind" || bad "--release and --profile release differ"
import importlib.util, sys
s = importlib.util.spec_from_file_location("b", sys.argv[1]); m = importlib.util.module_from_spec(s); s.loader.exec_module(m)
assert m.kind(["cargo", "build", "--release", "-q"]) == m.kind(["cargo", "build", "--profile", "release"]) == "--profile release"
assert m.kind(["cargo", "check", "--profile=gate", "--features", "brick"]) == "--profile=gate --features brick"
PYK

# 3. the gate's compile steps run cargo through it
grep -q 'build-scripts-fresh.py' scripts/check-compile.sh && grep -q '^fresh cargo check' scripts/check-compile.sh \
    && grep -q 'fresh "$tdir" \. "$(dirname "$m")" -- cargo check' scripts/check-platforms.sh && ok "check-compile.sh and check-platforms.sh run cargo through it" \
    || bad "a compile step runs cargo without it"
exit $fail
