#!/usr/bin/env python3
"""Join the shards of one full gate into one full-suite receipt, and check a full suite's evidence.

    python3 scripts/full-suite-join.py join OUT SHARD.json:SHARD.log ...
    python3 scripts/full-suite-join.py verify RECEIPT [LOG]

join: accepts either two unpartitioned shards (`main` + `brick`) or a complete partitioned set (`main1`..`mainN`
covering nextest count partitions 1/N..N/N with N >= 2, plus `brick`). Every shard receipt must be a green
kind=full-suite-shard receipt of scripts/full-suite.sh --shard with the exact same commit, tree, code fingerprint,
profile and full-gate mode (partitioned shards also require explicit gate_full=true; any gate_full != true is
refused). Each log must prove its exact shard and partition ran (main/main1: full tier, serial timing with real
duration, GATE: ok; main1..mainN: exact `count:I/N` partition and non-zero passed count; brick: Brick corpus and
UI walk with a real duration, GATE: ok). Missing partitions, duplicate partitions, mismatched totals or mixed
unpartitioned/partitioned shards are refused with exit 1 and no OUT file.

OUT is a kind=full-suite receipt like a single run's, plus `shards` (host, seconds, relative log path, log SHA-256,
and partition metadata when partitioned). Its `seconds` is the longest shard. Anything else: no OUT, exit 1.

verify: the check every consumer of a full-suite receipt shares (pre-release carry, release check, publish). A single
run's receipt needs LOG with the full tier, "GATE: ok" and a Brick and a timing stage with real durations. A joined
receipt needs a complete shard set (either `main` + `brick`, or `main1`..`mainN` covering 1/N..N/N plus `brick`)
with every shard log unchanged (SHA-256) and showing its exact shard/partition. Prints one line; exit 0 ok, 1 not.
"""
import hashlib
import json
import os
import re
import sys
import tempfile

HEX40 = re.compile(r"[0-9a-f]{40}")
HEX64 = re.compile(r"[0-9a-f]{64}")
STAGES = re.compile(r"^gate: stages .*brick corpus\+UI (\d+) s, serial timing (\d+) s", re.M)
MAIN_PART_SHARD = re.compile(r"^main([1-9][0-9]*)$")
PART_VALUE = re.compile(r"^count:([1-9][0-9]*)/([1-9][0-9]*)$")
GATE_OK_COUNT = re.compile(r"^GATE: ok \((\d+) passed\)", re.M)


class Bad(Exception):
    pass


def need(cond, why):
    if not cond:
        raise Bad(why)


def load(path):
    try:
        with open(path, encoding="utf-8") as f:
            r = json.load(f)
    except (OSError, ValueError) as e:
        raise Bad(f"{path}: unreadable ({e})")
    need(isinstance(r, dict), f"{path}: not a JSON object")
    return r


def read_log(path):
    try:
        with open(path, "rb") as f:
            data = f.read()
    except OSError as e:
        raise Bad(f"log {path}: {e}")
    return data, data.decode("utf-8", "replace")


def parse_partition(r, where):
    shard = r.get("shard")
    has_part = any(k in r for k in ("partition", "partition_index", "partition_total"))
    m = MAIN_PART_SHARD.fullmatch(str(shard or ""))
    if m:
        shard_idx = int(m.group(1))
        part = r.get("partition")
        pm = PART_VALUE.fullmatch(str(part or ""))
        need(pm is not None, f"{where}: shard {shard} needs partition 'count:I/N'")
        idx, total = int(pm.group(1)), int(pm.group(2))
        need(total >= 2 and 1 <= idx <= total, f"{where}: invalid partition {part!r}")
        need(idx == shard_idx, f"{where}: shard {shard} does not match partition {part!r}")
        if "partition_index" in r:
            need(type(r["partition_index"]) is int and r["partition_index"] == idx,
                 f"{where}: partition_index {r['partition_index']!r} != {idx}")
        if "partition_total" in r:
            need(type(r["partition_total"]) is int and r["partition_total"] == total,
                 f"{where}: partition_total {r['partition_total']!r} != {total}")
        return idx, total
    need(not has_part, f"{where}: non-partitioned shard {shard!r} must not carry partition fields")
    return None


def check_half(shard, text, where, partition=None):
    need(re.search(r"^GATE: ok", text, re.M), f"{where}: no 'GATE: ok'")
    if shard == "main":
        need(partition is None, f"{where}: unpartitioned main shard cannot carry partition {partition!r}")
        need(re.search(r"^gate: tier full\b", text, re.M), f"{where}: not the full tier")
        need(re.search(r"^gate: shard main:", text, re.M), f"{where}: not a main shard")
        need(not re.search(r"^gate: shard main\d+; nextest partition ", text, re.M),
             f"{where}: partitioned log supplied for unpartitioned main shard")
        m = STAGES.search(text)
        need(m and int(m.group(2)) > 0, f"{where}: the serial timing tier did not run")
    elif shard == "brick":
        need(partition is None, f"{where}: brick shard cannot carry partition {partition!r}")
        need(re.search(r"^gate: tier full; shard brick\b", text, re.M), f"{where}: not the full tier's Brick shard")
        m = re.search(r"^gate: shard brick; .*brick corpus\+UI (\d+) s", text, re.M)
        need(m and int(m.group(1)) > 0, f"{where}: the Brick corpus and UI walk did not run")
    elif shard and MAIN_PART_SHARD.fullmatch(shard):
        need(partition is not None, f"{where}: partitioned shard {shard} needs partition metadata")
        idx, total = partition
        part_str = f"count:{idx}/{total}"
        ok_m = GATE_OK_COUNT.search(text)
        need(ok_m and int(ok_m.group(1)) > 0, f"{where}: partition {part_str} reported no passed tests")
        if idx == 1:
            need(re.search(r"^gate: tier full\b", text, re.M), f"{where}: not the full tier")
            need(re.search(r"^gate: shard main1:", text, re.M), f"{where}: not a main1 shard")
            need(re.search(rf"^gate: shard main1; nextest partition {re.escape(part_str)}\b", text, re.M),
                 f"{where}: log does not match nextest partition {part_str}")
            m = STAGES.search(text)
            need(m and int(m.group(2)) > 0, f"{where}: the serial timing tier did not run")
        else:
            need(re.search(rf"^gate: tier full; shard {re.escape(shard)}; nextest partition {re.escape(part_str)}\b", text, re.M),
                 f"{where}: not full tier {shard} partition {part_str}")
            m = re.search(rf"^gate: shard {re.escape(shard)}; .*nextest partition {re.escape(part_str)}; runner (\d+) s", text, re.M)
            need(m is not None, f"{where}: missing runner summary for {shard} partition {part_str}")
    else:
        need(re.search(r"^gate: tier full\b", text, re.M), f"{where}: not the full tier")
        m = STAGES.search(text)
        need(m and int(m.group(1)) > 0 and int(m.group(2)) > 0, f"{where}: the Brick or the timing stage did not run")


def validate_shard_set(entries, where):
    """Enforce exact complete coverage: either {main, brick} or {brick, main1..mainN} with 1/N..N/N."""
    names = [s.get("shard") for s in entries]
    need(len(names) == len(set(names)), f"{where}: duplicate shard(s) in {names}")
    need("brick" in names, f"{where}: missing brick shard (got {sorted(names)})")
    others = [s for s in entries if s.get("shard") != "brick"]
    need(others, f"{where}: missing main shard(s)")
    if len(others) == 1 and others[0].get("shard") == "main":
        need(parse_partition(others[0], where) is None, f"{where}: main shard must not be partitioned")
        return None
    need("main" not in names, f"{where}: cannot mix unpartitioned main with partitioned shards {sorted(names)}")
    parts = []
    totals = set()
    for s in others:
        parsed = parse_partition(s, f"{where} ({s.get('shard')})")
        need(parsed is not None, f"{where}: unexpected shard {s.get('shard')!r}")
        idx, total = parsed
        parts.append(idx)
        totals.add(total)
    need(len(totals) == 1, f"{where}: mismatched partition totals {sorted(totals)}")
    total = totals.pop()
    need(total >= 2, f"{where}: partition total must be >= 2 (got {total})")
    want = list(range(1, total + 1))
    got = sorted(parts)
    need(len(parts) == len(set(parts)) and got == want,
         f"{where}: incomplete or duplicate partitions (got {got}, need 1..{total})")
    return total


def shard_sort_key(s):
    name = s.get("shard", "")
    if name == "brick":
        return (0, 0, name)
    if name == "main":
        return (1, 0, name)
    m = MAIN_PART_SHARD.fullmatch(name)
    if m:
        return (1, int(m.group(1)), name)
    return (2, 0, name)


def join(out, pairs):
    need(len(pairs) >= 2, "join needs at least two shards (main+brick, or main1..mainN+brick)")
    shards, ref = [], None
    for pair in pairs:
        need(":" in pair, f"{pair}: wants RECEIPT:LOG")
        rpath, lpath = pair.split(":", 1)
        r = load(rpath)
        need(r.get("kind") == "full-suite-shard" and r.get("suite") == "gate-full-v1", f"{rpath}: not a full-gate shard")
        need(r.get("verdict") == "green" and r.get("mode") == "full", f"{rpath}: not green")
        if "gate_full" in r:
            need(r["gate_full"] is True, f"{rpath}: gate_full must be true")
        shard_name = r.get("shard")
        need(shard_name in ("main", "brick") or bool(MAIN_PART_SHARD.fullmatch(str(shard_name or ""))),
             f"{rpath}: shard {shard_name!r}")
        parsed_part = parse_partition(r, rpath)
        if parsed_part is not None:
            need(r.get("gate_full") is True, f"{rpath}: partitioned shard {shard_name} requires gate_full=true")
        need(r.get("profile") in ("gate", "release"), f"{rpath}: profile {r.get('profile')!r}")
        need(HEX40.fullmatch(str(r.get("sha"))) and HEX40.fullmatch(str(r.get("tree"))), f"{rpath}: no commit or tree")
        need(HEX64.fullmatch(str(r.get("code_sha"))), f"{rpath}: no code fingerprint")
        key = tuple(r.get(k) for k in ("sha", "tree", "code_sha", "profile"))
        need(ref is None or key == ref, f"{rpath}: another commit, tree, code or profile than the other shard")
        ref = key
        data, text = read_log(lpath)
        check_half(shard_name, text, f"{shard_name} log {lpath}", partition=parsed_part)
        entry = dict(shard=shard_name, host=r.get("host", "?"), seconds=int(r.get("seconds", 0)),
                     finished=int(r.get("finished", 0)),
                     log=os.path.relpath(lpath, os.path.dirname(os.path.abspath(out))),
                     log_sha256=hashlib.sha256(data).hexdigest())
        if parsed_part is not None:
            entry.update(partition=f"count:{parsed_part[0]}/{parsed_part[1]}",
                         partition_index=parsed_part[0], partition_total=parsed_part[1])
        shards.append(entry)
    part_total = validate_shard_set(shards, "join")
    sha, tree, code, profile = ref
    r = dict(kind="full-suite", suite="gate-full-v1", verdict="green", mode="full", gate_full=True,
             sha=sha, tree=tree, code_sha=code, profile=profile,
             seconds=max(s["seconds"] for s in shards), finished=max(s["finished"] for s in shards),
             shards=sorted(shards, key=shard_sort_key))
    if part_total is not None:
        r["partitions"] = dict(scheme="count", total=part_total)
    fd, tmp = tempfile.mkstemp(prefix=".full-suite-join-", dir=os.path.dirname(os.path.abspath(out)))
    with os.fdopen(fd, "w") as f:
        json.dump(r, f, indent=2)
    os.replace(tmp, out)
    hosts = ", ".join(f"{s['shard']} on {s['host']} {s['seconds']} s" for s in r["shards"])
    return f"full-suite: joined green receipt {out} ({sha[:12]}, code {code[:12]}; {hosts}; wall {r['seconds']} s)"


def verify(path, log=None):
    r = load(path)
    need(r.get("kind") == "full-suite" and r.get("suite") == "gate-full-v1", f"{path}: not a full-suite receipt")
    need(r.get("verdict") == "green" and r.get("mode") == "full", f"{path}: not green")
    if "gate_full" in r:
        need(r["gate_full"] is True, f"{path}: gate_full must be true")
    if "shards" in r:
        need(isinstance(r["shards"], list) and len(r["shards"]) >= 2, f"{path}: invalid shards list")
        part_total = validate_shard_set(r["shards"], path)
        if part_total is not None:
            need(r.get("gate_full") is True, f"{path}: partitioned full-suite receipt requires gate_full=true")
            pmeta = r.get("partitions")
            if pmeta is not None:
                need(isinstance(pmeta, dict) and pmeta.get("scheme") == "count" and pmeta.get("total") == part_total,
                     f"{path}: partitions metadata {pmeta!r} does not match shards (count/{part_total})")
        else:
            need("partitions" not in r, f"{path}: unpartitioned receipt must not carry partitions metadata")
        here = os.path.dirname(os.path.abspath(path))
        for s in r["shards"]:
            parsed_part = parse_partition(s, f"{path} ({s.get('shard')})")
            data, text = read_log(os.path.join(here, s.get("log", "")))
            need(hashlib.sha256(data).hexdigest() == s.get("log_sha256"), f"{s['shard']} log {s.get('log')} changed since the join")
            check_half(s["shard"], text, f"{s['shard']} log {s['log']}", partition=parsed_part)
        return (f"full-suite evidence: ok, joined shards of {str(r.get('sha'))[:12]} "
                f"({', '.join(s['shard'] + ' on ' + str(s.get('host')) for s in r['shards'])})")
    need(log, f"{path}: a single run's receipt needs its log")
    _, text = read_log(log)
    check_half(None, text, f"log {log}")
    return f"full-suite evidence: ok, one run of {str(r.get('sha'))[:12]} ({log})"


def main(argv):
    try:
        if len(argv) >= 2 and argv[0] == "join":
            print(join(argv[1], argv[2:]))
        elif len(argv) in (2, 3) and argv[0] == "verify":
            print(verify(argv[1], argv[2] if len(argv) == 3 else None))
        else:
            print(__doc__.strip(), file=sys.stderr)
            return 2
    except Bad as e:
        print(f"full-suite: NO: {e}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
