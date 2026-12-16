#!/bin/sh
# Shared full selection for pre-release, nightly and RC. A fresh main run can issue a pre-cut receipt.
# Usage: scripts/full-suite.sh [--receipt FILE] [--shard main|main1|main2..mainN|brick] [--partition I/N] [tree]
#   --receipt FILE   a clean checkout only: when green, a JSON receipt (suite gate-full-v1) naming the commit, its tree
#                    and its code fingerprint (scripts/code-sha.py), so a later commit with the same code can carry it.
#   --shard S        one disjoint part of the full gate (scripts/gate.sh GATE_SHARD):
#                      main  = everything except the Brick stage (unpartitioned)
#                      main1 = primary partitioned main shard (compile-first, cheap checks, nextest count:1/N,
#                              doctests, shells, JVM companion, i18n snapshots, serial timing; default 1/2)
#                      main2..mainN = worker nextest partition count:K/N only (default 2/2 for main2)
#                      brick = the Brick stage only
#                    Its receipt is kind=full-suite-shard; only scripts/full-suite-join.py turns a complete green set
#                    of shards of the same commit into a full-suite receipt.
#   --partition I/N  optional nextest count partition (1 <= I <= N, N >= 2) for main1..mainN (default GATE_NEXTEST_PART).
set -eu
receipt= shard= part=${GATE_NEXTEST_PART:-}
while [ $# -gt 0 ]; do
    case $1 in
        --receipt) receipt=${2:?--receipt needs a file}; shift 2 ;;
        --shard) shard=${2:?--shard needs main, main1..mainN or brick}; shift 2 ;;
        --partition) part=${2:?--partition needs I/N}; shift 2 ;;
        *) break ;;
    esac
done
part_i= part_n=
case $shard in
    ''|main|brick)
        [ -z "$part" ] || { echo "full-suite: --partition needs --shard main1..mainN, not '${shard:-all}'" >&2; exit 2; } ;;
    main[1-9]|main[1-9][0-9]*)
        shard_num=${shard#main}
        if [ -z "$part" ]; then
            case $shard_num in
                1) part=1/2 ;;
                2) part=2/2 ;;
                *) echo "full-suite: --shard $shard needs --partition $shard_num/N (N >= $shard_num)" >&2; exit 2 ;;
            esac
        fi
        case $part in
            *[!0-9/]*|""|/*|*/|*/*/*)
                echo "full-suite: invalid --partition $part (want I/N with 1 <= I <= N, N >= 2)" >&2; exit 2 ;;
            */*)
                part_i=${part%/*} part_n=${part#*/}
                case $part_i:$part_n in
                    0*:*|*:0*) echo "full-suite: invalid --partition $part (indices start at 1)" >&2; exit 2 ;;
                esac
                if [ "$part_n" -lt 2 ] || [ "$part_i" -lt 1 ] || [ "$part_i" -gt "$part_n" ] || [ "$part_i" -ne "$shard_num" ]; then
                    echo "full-suite: --shard $shard does not match --partition $part" >&2; exit 2
                fi ;;
            *)
                echo "full-suite: invalid --partition $part (want I/N with 1 <= I <= N, N >= 2)" >&2; exit 2 ;;
        esac ;;
    *) echo "full-suite: --shard is main, main1..mainN or brick, not $shard" >&2; exit 2 ;;
esac
case $receipt in ''|/*) ;; *) receipt=$PWD/$receipt ;; esac
cd "${1:-$(dirname "$0")/..}"
if [ -n "$receipt" ]; then
    sha=$(git rev-parse HEAD)
    tree=$(git rev-parse 'HEAD^{tree}')
    [ -z "$(git status --porcelain --untracked-files=normal)" ] || { echo 'full-suite: receipt requires a clean checkout' >&2; exit 2; }
    case ${GATE_PROFILE:-gate} in gate|release) ;; *) echo 'full-suite: receipt requires gate or release profile' >&2; exit 2 ;; esac
    code=$(python3 -I scripts/code-sha.py HEAD | sed -n 's/^code_sha=//p')
    [ -n "$code" ] || { echo 'full-suite: scripts/code-sha.py gave no code fingerprint' >&2; exit 2; }
    # Never leave an old green result at the requested output after a failed fresh run.
    rm -f "$receipt"
fi
start=$(date +%s)
GATE_FULL=1 GATE_SHARD=${shard:-all} GATE_NEXTEST_PART="$part" sh scripts/gate.sh "$PWD"
if [ -n "$receipt" ]; then
    [ "$sha" = "$(git rev-parse HEAD)" ] && [ "$tree" = "$(git rev-parse 'HEAD^{tree}')" ] &&
        [ -z "$(git status --porcelain --untracked-files=normal)" ] || { echo 'full-suite: checkout changed during run; no receipt' >&2; exit 2; }
    python3 - "$receipt" "$sha" "$tree" "${GATE_PROFILE:-gate}" "$(( $(date +%s) - start ))" "$code" "$shard" "$(hostname -s 2>/dev/null || echo host)" "$part" "$part_i" "$part_n" <<'PY'
import json, os, sys, tempfile, time
path, sha, tree, profile, seconds, code, shard, host, part, part_i, part_n = sys.argv[1:]
r = dict(kind='full-suite', suite='gate-full-v1', verdict='green', mode='full', gate_full=True, sha=sha, tree=tree,
         code_sha=code, profile=profile, seconds=int(seconds), finished=int(time.time()))
if shard:
    r.update(kind='full-suite-shard', shard=shard, host=host)
    if part:
        r.update(partition=f'count:{part}', partition_index=int(part_i), partition_total=int(part_n))
fd, tmp = tempfile.mkstemp(prefix='.full-suite-', dir=os.path.dirname(path))
with os.fdopen(fd, 'w') as f:
    json.dump(r, f, indent=2)
os.replace(tmp, path)
PY
    echo "full-suite: green ${shard:+shard $shard }${part:+(count:$part) }receipt $receipt ($sha, code $(printf %.12s "$code"))"
fi
