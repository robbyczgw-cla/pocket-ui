#!/bin/sh
# scripts/code-sha.py on a throwaway repository: which change keeps a green full suite (README, CHANGELOG, store texts)
# and which one needs a new run (one line of Rust, the version, the manual, a translation, an embedded README, a file mode,
# a rename), and which receipts --check refuses. No build, seconds.
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
CS="python3 -I $ROOT/scripts/code-sha.py"
T=$(mktemp -d "${TMPDIR:-/tmp}/code-sha.XXXXXX")
trap 'rm -rf "$T"' EXIT HUP INT TERM
R=$T/repo
pass=0
ok() { pass=$((pass + 1)); echo "ok $1"; }
fail() { echo "FAIL $1"; exit 1; }
g() { git -C "$R" "$@"; }
sha() { $CS --repo "$R" "${1:-HEAD}" | sed -n 's/^code_sha=//p'; }
commit() { g add -A && g -c user.name=t -c user.email=t@example.invalid commit -qm "$1"; }
receipt() { # receipt FILE REV [key=value ...]: a green full-suite receipt of REV, keys overridden
    rf=$1 rev=$2; shift 2
    python3 -I - "$rf" "$(g rev-parse "$rev")" "$(sha "$rev")" "$@" <<'PY'
import json, sys
f, sha, code = sys.argv[1:4]
r = dict(kind="full-suite", suite="gate-full-v1", verdict="green", mode="full", sha=sha, tree="0" * 40,
         profile="gate", seconds=3000, code_sha=code)
for kv in sys.argv[4:]:
    k, v = kv.split("=", 1)
    if v == "DROP":
        r.pop(k)
    else:
        r[k] = v
json.dump(r, open(f, "w"))
PY
}

mkdir -p "$R/src" "$R/docs/user" "$R/assets/i18n" "$R/fastlane/metadata/android/en-US/changelogs" "$R/scripts"
git init -q "$R"
printf '[package]\nname = "pocket-ui"\nversion = "0.11.0"\n' >"$R/Cargo.toml"
printf 'pub fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n' >"$R/src/lib.rs"
printf 'pub const MANUAL: &str = include_str!("../docs/user/index.md");\n' >"$R/src/manual.rs"
printf '# pocket-ui\n' >"$R/README.md"
printf '# Changelog\n\n## [Unreleased]\n' >"$R/CHANGELOG.md"
printf 'Settings\n' >"$R/docs/user/index.md"
printf 'Settings\tSettings (de)\n' >"$R/assets/i18n/de.tsv"
printf 'First notes\n' >"$R/fastlane/metadata/android/en-US/changelogs/110001.txt"
printf '#!/bin/sh\necho hi\n' >"$R/scripts/run.sh"
commit base
BASE=$(g rev-parse HEAD) B=$(sha)
[ -n "$B" ] || fail "no code_sha printed"
$CS --repo "$R" | grep -q '^free=3 CHANGELOG.md README.md fastlane/' || fail "the free set is README, CHANGELOG and the store texts"
ok "fingerprint of the base: $(printf %.12s "$B"), free set README + CHANGELOG + store texts"

# --- free text: the same code, the suite carries
for f in README.md CHANGELOG.md fastlane/metadata/android/en-US/changelogs/110001.txt; do
    g checkout -q "$BASE"; printf 'release text\n' >>"$R/$f"; commit "text $f"
    [ "$(sha)" = "$B" ] || fail "$f changed the code_sha"
    receipt "$T/r.json" "$BASE"
    out=$($CS --repo "$R" --check "$T/r.json") || fail "$f: --check refused: $out"
    case $out in *"code-sha: carry"*"free text differs: $f"*) ;; *) fail "$f: --check line does not name the free file: $out" ;; esac
    ok "only $f changed: same code_sha, the green suite carries"
done
g checkout -q "$BASE"; printf 'notes\n' >"$R/fastlane/metadata/android/en-US/changelogs/110101.txt"; commit "new store text"
[ "$(sha)" = "$B" ] || fail "a new store text changed the code_sha"
ok "a new store changelog file keeps the code_sha"
g checkout -q "$BASE"; printf 'readme\n' >>"$R/README.md"; printf 'log\n' >>"$R/CHANGELOG.md"; commit "both texts"
[ "$(sha)" = "$B" ] || fail "README + CHANGELOG together changed the code_sha"
ok "README + CHANGELOG together keep the code_sha"

# --- code: a new run
nocarry() { # nocarry LABEL [NAME]: the code_sha differs from B, --check refuses and (when given) names NAME
    s=$(sha); [ "$s" != "$B" ] || fail "$1 kept the code_sha"
    receipt "$T/r.json" "$BASE"
    rc=0; out=$($CS --repo "$R" --check "$T/r.json") || rc=$?
    [ "$rc" = 1 ] || fail "$1: --check exit $rc, wants 1: $out"
    case $out in "code-sha: NO carry"*) ;; *) fail "$1: no NO line: $out" ;; esac
    [ -z "${2:-}" ] || case $out in *"$2"*) ;; *) fail "$1: the refusal does not name $2: $out" ;; esac
    ok "$1: new code_sha, the full suite runs again"
}
g checkout -q "$BASE"; sed -i 's/a + b/a.wrapping_add(b)/' "$R/src/lib.rs"; commit "one line of Rust"
nocarry "one changed .rs line" src/lib.rs
g checkout -q "$BASE"; sed -i 's/0.11.0/0.11.1/' "$R/Cargo.toml"; commit "version"
nocarry "the version in Cargo.toml (the program shows it and picks its update tour from it)" Cargo.toml
g checkout -q "$BASE"; printf 'More\n' >>"$R/docs/user/index.md"; commit "manual"
nocarry "a manual page (embedded in the program)" docs/user/index.md
g checkout -q "$BASE"; printf 'Back\tBack (de)\n' >>"$R/assets/i18n/de.tsv"; commit "translation"
nocarry "a translation table" assets/i18n/de.tsv
g checkout -q "$BASE"; chmod +x "$R/scripts/run.sh"; commit "mode"
nocarry "a file mode (+x)" scripts/run.sh
g checkout -q "$BASE"; g mv src/lib.rs src/core.rs; commit "rename"
nocarry "a renamed source" src/core.rs
g checkout -q "$BASE"; printf 'pub const README: &str = include_str!("../README.md");\n' >"$R/src/about.rs"; commit "embed README"
EMB=$(g rev-parse HEAD) E=$(sha)
$CS --repo "$R" | grep -q '^free=2 CHANGELOG.md fastlane/' || fail "an embedded README stayed free"
printf 'changed\n' >>"$R/README.md"; commit "embedded README text"
[ "$(sha)" != "$E" ] || fail "a README that include_str! embeds kept the code_sha"
ok "a README embedded by include_str! is code: its change needs a new run"

# --- receipts --check refuses
g checkout -q "$BASE"
refuse() { # refuse LABEL key=value...
    label=$1; shift
    receipt "$T/r.json" "$BASE" "$@"
    rc=0; out=$($CS --repo "$R" --check "$T/r.json") || rc=$?
    [ "$rc" = 1 ] || fail "$label: exit $rc, wants 1 ($out)"
    ok "refused: $label"
}
refuse "a red suite" verdict=red
refuse "a shard alone, not the joined suite" kind=full-suite-shard
refuse "another suite" suite=gate-fast
refuse "a quick profile" profile=quick
refuse "a receipt without code_sha (older full-suite.sh)" code_sha=DROP
refuse "a damaged code_sha" code_sha=xyz
printf 'not json' >"$T/bad.json"
rc=0; $CS --repo "$R" --check "$T/bad.json" >/dev/null || rc=$?
[ "$rc" = 1 ] || fail "an unreadable receipt: exit $rc"
ok "refused: an unreadable receipt"
receipt "$T/r.json" "$BASE" sha=1111111111111111111111111111111111111111
out=$($CS --repo "$R" --check "$T/r.json") || fail "same code from a commit not in this repository: $out"
case $out in *"content match only"*) ;; *) fail "a foreign commit with the same code is not called a content match: $out" ;; esac
ok "same code_sha from a commit outside this repository carries (content match, said so)"
rc=0; $CS --repo "$R" --check >/dev/null 2>&1 || rc=$?
[ "$rc" = 2 ] || fail "--check without a receipt: exit $rc"
ok "usage errors exit 2"

# --- this tree: the free set is exactly README, CHANGELOG and the store texts, and the fingerprint is stable
git -C "$ROOT" rev-parse --git-dir >/dev/null 2>&1 && {
    out=$($CS --repo "$ROOT" HEAD)
    printf '%s\n' "$out" | sed -n 's/^free=[0-9]* //p' | tr ' ' '\n' | grep -v '^$' | grep -Ev '^(README\.md|CHANGELOG\.md|fastlane/.+)$' \
        && fail "this tree has a free file outside README, CHANGELOG and fastlane/"
    [ "$($CS --repo "$ROOT" HEAD | sed -n 's/^code_sha=//p')" = "$(printf '%s\n' "$out" | sed -n 's/^code_sha=//p')" ] || fail "fingerprint not stable"
    ok "this tree: free set README + CHANGELOG + store texts, fingerprint stable"
}
echo "$pass code-sha checks passed"
