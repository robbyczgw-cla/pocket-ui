#!/usr/bin/env python3
"""Checks the shipped Lens data, assets/curatordb.bin and assets/gamedb.bin, without a network or a label cache.

    scripts/curator-audit.py                     the report: revision, hashes, sizes, games per system, and for every filter
                                                 how many entries it knows, misses and contradicts
    scripts/curator-audit.py --before HEAD~1     the same next to the files of another revision (or of a folder)
    scripts/curator-audit.py --check             errors only, exit 1 when there are any
    scripts/curator-audit.py --list couch-coop-solo      the entries behind one line of the warnings
    scripts/curator-audit.py --lens psx arcade-racing drifting couch-versus
                                                 a way through the Lens: how many games stay after each pick, then their names

An error is what can't be true: a tag the vocabulary doesn't have, a weight that isn't 1 to 3, a second pace, a touch screen on
a console without one, a correction that is not in the file or not in what the Lens makes of it (`picks`), two lines of one game
that say different things without a correction. A warning is two sources that disagree (Wikidata lists one player,
the tags say co-op). Most warnings are gaps in Wikidata, so they are counted and listed, never corrected by a rule.

Three things are counted apart: an entry is one game on one system, a QID is one Wikidata item over all its systems, a work is a
game with all its versions merged. ROM files are the player's own and are not in the data at all.
"""
import argparse
import hashlib
import json
import re
import subprocess
import sys
from collections import Counter, defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from curator_data import (CORRECTIONS, DIFFICULTIES, LENGTHS, MULTI_MODES, NO_ANALOG, ROOT, SESSIONS, SOLO, correct_facts, curator_rows, gamedb_rows,
                          hardware_allows, read_corrections, split_sections, text_of, unsorted_systems)

CURATOR, GAMEDB = "assets/curatordb.bin", "assets/gamedb.bin"
VOCAB = ROOT / "assets" / "data" / "curator-tags.json"
PLAYER_TAGS = {"couch-coop", "couch-versus", "party-4p", "pass-and-play", "link-play"}
# src/curator/features.rs: a story-driven tag of weight 1 is "Some story".
STORY_DRIVEN_FROM = 2
GAME_BOYS = {"gb", "gbc", "gba"}


class Data:
    """The two files of one revision."""

    def __init__(self, curator, gamedb, name="working tree"):
        self.name, self.curator, self.gamedb = name, curator, gamedb
        self.vocab, self.tags = curator_rows(curator)
        self.games = gamedb_rows(gamedb)
        self.axis = {t["id"]: t["axis"] for t in self.vocab["tags"]}
        self.on = defaultdict(set)  # QID -> the systems it is on
        for system, rows in self.games.items():
            for q in rows:
                self.on[q].add(system)

    def entries(self):
        for system, rows in self.tags.items():
            for q, e in rows.items():
                yield system, q, e, self.games.get(system, {}).get(q)

    def label(self, system, q):
        return self.games.get(system, {}).get(q, {}).get("label", "?")


def load(where=None):
    if where is None:
        return Data((ROOT / CURATOR).read_bytes(), (ROOT / GAMEDB).read_bytes())
    if Path(where).is_dir():
        return Data((Path(where) / "curatordb.bin").read_bytes(), (Path(where) / "gamedb.bin").read_bytes(), where)
    show = lambda path: subprocess.run(["git", "-C", str(ROOT), "show", f"{where}:{path}"], check=True, capture_output=True).stdout
    return Data(show(CURATOR), show(GAMEDB), revision(where))


def revision(name="HEAD"):
    r = subprocess.run(["git", "-C", str(ROOT), "rev-parse", "--short=12", name], capture_output=True, text=True)
    return r.stdout.strip() or "no git"


def modes_of(game):
    return [m for m in game["modes"].split("|") if m]


def most_players(game):
    return max([int(n) for n in re.findall(r"\d+", game["players"])], default=0)


def says_multi(game):
    return bool(MULTI_MODES & set(modes_of(game))) or most_players(game) > 1


def says_solo_only(game):
    return not says_multi(game) and (SOLO in modes_of(game) or most_players(game) == 1)


# ---------------------------------------------------------------- errors

def errors(data, corrections, vocab=None):
    """Every error as a line of text. `corrections` as `read_corrections` returns them."""
    out = []
    say = out.append
    for system in unsorted_systems(set(data.games) | set(data.tags)):
        say(f"{system}: neither a home console nor a handheld in curator_data.py, so it would lose every tag for two on one screen")
    if vocab is not None and vocab != data.vocab:
        say(f"the vocabulary in {CURATOR} is not {VOCAB.name}")
    for name, blob, magic in ((CURATOR, data.curator, "PCDB1"), (GAMEDB, data.gamedb, "PGDB1")):
        for system, section in split_sections(blob, magic):
            if system == "_vocab":
                continue
            for q, n in Counter(line.split("\t")[0] for line in text_of(section).splitlines()).items():
                if n > 1:
                    say(f"{name}: {system} {q} is there {n} times")
    for system, q, e, game in data.entries():
        who = f"{system} {q} {data.label(system, q)}"
        if game is None:
            say(f"{who}: tagged, but {GAMEDB} doesn't have it on this system")
        for t in sorted(e["off"] - {t for t, w in corrections.get((system, q), {}).items() if w == 0}):
            say(f"{who}: {t} is taken off without a correction")
        for t, w in e["tags"].items():
            if t not in data.axis:
                say(f"{who}: unknown tag {t}")
            if w not in (1, 2, 3):
                say(f"{who}: {t} has weight {w}")
            if not hardware_allows(t, system, game and game["year"], data.on[q]):
                say(f"{who}: {t} can't be on this system")
        for key, allowed in (("length", LENGTHS), ("session", SESSIONS), ("difficulty", DIFFICULTIES)):
            if e[key] is not None and e[key] not in allowed:
                say(f"{who}: {key} is {e[key]!r}")
        paces = sorted(t for t in e["tags"] if data.axis.get(t) == "pace")
        if len(paces) > 1:
            say(f"{who}: more than one pace ({', '.join(paces)})")
    out += disagreements(data, corrections)
    for system, rows in data.games.items():
        for q, game in rows.items():
            numbers = [int(n) for n in re.findall(r"\d+", game["players"])]
            if numbers != sorted(numbers) or (game["players"] and not re.fullmatch(r"\d+(-\d+)?", game["players"])):
                say(f"{system} {q} {game['label']}: players {game['players']!r}")
    for (system, q), tags in corrections.items():
        who = f"correction {system} {q} {data.label(system, q)}"
        game, e = data.games.get(system, {}).get(q), data.tags.get(system, {}).get(q)
        if game is None or (e is None and set(tags) - {"multi"}):
            say(f"{who}: the game isn't in the data any more")
            continue
        if tags.get("multi") == 0 and e and e["tags"].keys() & PLAYER_TAGS:
            say(f"{who}: for one player, but tagged {', '.join(sorted(e['tags'].keys() & PLAYER_TAGS))}")
        shown = picks(data, system, q)
        for t, w in tags.items():
            if t == "multi":
                now = (modes_of(game), game["players"])
                if correct_facts(*now, system, q, corrections) != now:
                    say(f"{who}: \"Two or more\" is not corrected in {GAMEDB}")
            elif e["tags"].get(t, 0) != w:
                say(f"{who}: {t} is {e['tags'].get(t, 0)}, not {w}")
            elif not w and t not in e["off"]:
                say(f"{who}: its line doesn't say that this version lacks {t}")
            if (lens_value(t, w) in shown) != bool(w):
                say(f"{who}: the Lens {'lacks' if w else 'still has'} {t}")
    return out


def disagreements(data, corrections):
    """A game is labelled once, so its lines differ only by hardware and corrections. A tag that one line has and another, whose
    system could have it, lacks was lost on the way: so every tag for two on one screen was once gone from the Xbox."""
    out = []
    lines = defaultdict(dict)
    for system, q, e, game in data.entries():
        lines[q][system] = (e, game)
    for q, by_system in lines.items():
        if len(by_system) < 2:
            continue
        who = f"{q} {data.label(min(by_system), q)}"
        for t in sorted({t for e, _ in by_system.values() for t in e["tags"]}):
            weights = {s: e["tags"].get(t, 0) for s, (e, game) in by_system.items()
                       if t not in corrections.get((s, q), {}) and hardware_allows(t, s, game and game["year"], data.on[q])}
            if len(set(weights.values())) > 1:
                out.append(f"{who}: its lines disagree on {t} ({', '.join(f'{s} {w}' for s, w in sorted(weights.items()))})")
        for key in ("length", "session", "difficulty", "text_heavy", "confidence", "checked"):
            if len({e[key] for e, _ in by_system.values()}) > 1:
                out.append(f"{who}: its lines disagree on {key} ({', '.join(f'{s} {e[key]}' for s, (e, _) in sorted(by_system.items()))})")
    return out


# ---------------------------------------------------------------- warnings

WARNINGS = {
    "couch-coop-solo": "co-op on one screen, Wikidata lists one player only",
    "multiplayer-solo": "any tag for two or more, Wikidata lists one player only",
    "multi-untagged": "two or more in Wikidata, no tag says how",
    "party-alone": "up to four players, neither co-op nor versus",
    "dpad-and-analog": "plays well on a D-pad and needs a stick",
    "3d-on-a-game-boy": "3D platforming on a Game Boy, GBC or GBA, the game is on a 3D console too",
}


def warnings(data):
    """{warning: [(system, qid)]}."""
    out = {k: [] for k in WARNINGS}
    for system, q, e, game in data.entries():
        tags, at = set(e["tags"]), (system, q)
        if game and says_solo_only(game):
            if "couch-coop" in tags:
                out["couch-coop-solo"].append(at)
            if tags & PLAYER_TAGS:
                out["multiplayer-solo"].append(at)
        if game and says_multi(game) and not tags & PLAYER_TAGS:
            out["multi-untagged"].append(at)
        if tags & PLAYER_TAGS == {"party-4p"}:
            out["party-alone"].append(at)
        if "3d-platformer" in tags and system in GAME_BOYS and data.on[q] - GAME_BOYS - NO_ANALOG:
            out["3d-on-a-game-boy"].append(at)  # often a 2D game of the same name; an isometric one has the tag rightly
        if {"dpad-friendly", "needs-analog"} <= tags:
            out["dpad-and-analog"].append(at)
    return out


# ---------------------------------------------------------------- filters

def filters(data):
    """{filter: (known, missing, contradictory)} over the tagged entries."""
    bad = {k: set(v) for k, v in warnings(data).items()}
    contra = {"Players": bad["multiplayer-solo"] | bad["party-alone"], "Controls": bad["dpad-and-analog"], "Sub-genre": bad["3d-on-a-game-boy"],
              "Pace": set()}
    known = Counter()
    total = 0
    for system, q, e, game in data.entries():
        total += 1
        axes = {data.axis.get(t) for t in e["tags"]}
        genres = {data.axis.get(t) for g in (game["genres"].split("|") if game else []) for t in data.vocab["genre_map"].get(g, []) if t not in e["off"]}
        if sum(data.axis.get(t) == "pace" for t in e["tags"]) > 1:
            contra["Pace"].add((system, q))
        known.update({
            "Family": "family" in axes | genres,
            "Sub-genre": "subgenre" in axes | genres,
            "Players": "multiplayer" in axes or bool(game and (says_multi(game) or says_solo_only(game))),
            "Players: how two play together": "multiplayer" in axes,
            "Length": e["length"] is not None,
            "Session": e["session"] is not None,
            "Difficulty": e["difficulty"] is not None,
            "Reading": e["text_heavy"] is not None,
            "Era": bool(game and game["year"]),
            "Pace": "pace" in axes,
            "Mechanics": "mechanics" in axes,
            "Controls": "controls" in axes,
            "Setting": "setting" in axes | genres,
            "Mood": "mood" in axes,
            "Story-driven": "story-driven" in e["tags"],
            "Grinding": "grinding" in e["tags"],
        })
    return total, {f: (known[f], total - known[f], len(contra[f]) if f in contra else None) for f in known}


def lens_value(tag, weight):
    """The Lens's value for a tag: its id, but a minor story is "Some story"."""
    return "story-some" if tag == "story-driven" and 0 < weight < STORY_DRIVEN_FROM else tag


def picks(data, system, q):
    """The Lens values of a game, as src/curator/features.rs gives them (tag ids; "solo" and "multi" for the players)."""
    game, e = data.games[system][q], data.tags.get(system, {}).get(q)
    if e is None:  # filed under another item of the same work on this system
        e = data.tags.get(system, {}).get(game["work"])
    out = {t for g in game["genres"].split("|") for t in data.vocab["genre_map"].get(g, [])} - (e["off"] if e else set())
    if SOLO in modes_of(game):
        out.add("solo")
    if says_multi(game):
        out.add("multi")
    if e:
        out |= {lens_value(t, w) for t, w in e["tags"].items()}
        if e["tags"].keys() & PLAYER_TAGS:
            out.add("multi")
        out |= {f"{k}-{e[k]}" for k in ("length", "session", "difficulty") if e[k]}
    return out


def lens(data, system, steps):
    left = set(data.games[system])
    counts = [len(left)]
    for step in steps:
        left = {q for q in left if step in picks(data, system, q)}
        counts.append(len(left))
    return counts, sorted(left, key=lambda q: (data.label(system, q), q))


# ---------------------------------------------------------------- the report

def totals(data):
    qids = Counter(q for _, q, _, _ in data.entries())
    works = {(game and game["work"]) or q for _, q, _, game in data.entries()}
    all_games = [(q, g) for rows in data.games.values() for q, g in rows.items()]
    return {
        f"{CURATOR}, bytes": len(data.curator),
        f"{CURATOR}, sha256": hashlib.sha256(data.curator).hexdigest()[:16],
        f"{GAMEDB}, bytes": len(data.gamedb),
        f"{GAMEDB}, sha256": hashlib.sha256(data.gamedb).hexdigest()[:16],
        "Tagged systems": len(data.tags),
        "Tagged entries (a game on a system)": sum(qids.values()),
        "Tagged QIDs": len(qids),
        "Tagged QIDs on several systems": sum(n > 1 for n in qids.values()),
        "Tagged works (versions merged)": len(works),
        "Systems with facts": len(data.games),
        "Entries with facts": len(all_games),
        "QIDs with facts": len({q for q, _ in all_games}),
        "Works with facts": len({g["work"] or q for q, g in all_games}),
        "Entries, two or more players (Wikidata)": sum(says_multi(g) for _, g in all_games),
    }


def table(head, rows):
    line = lambda cells: "| " + " | ".join(str(c) for c in cells) + " |"
    print("\n".join([line(head), line(["---"] * len(head)), *map(line, rows)]) + "\n")


def report(sides, corrections):
    heads = [d.name for d in sides]
    print("# Lens data\n")
    if (ROOT / ".git").exists():
        print(f"Checkout: {revision()}. Corrections: {len(corrections)} games, sha256 {hashlib.sha256(CORRECTIONS.read_bytes()).hexdigest()[:16]}.\n")
    sums = [totals(d) for d in sides]
    table(["", *heads], [[k, *(s[k] for s in sums)] for k in sums[0]])

    print("## Filters\n\nEvery share is of the tagged entries. Missing means that the data says nothing, not that the answer is no.\n")
    got = [filters(d) for d in sides]
    cell = lambda total, f: f"{f[0]} ({100 * f[0] / total:.1f} %), {f[1]}, {'-' if f[2] is None else f[2]}"
    table(["Known, missing, contradictory", *(f"{h} (of {t})" for h, (t, _) in zip(heads, got))],
          [[f, *(cell(t, x[f]) for t, x in got)] for f in got[0][1]])

    print("## Tags for two or more players\n")
    count = [Counter(t for _, _, e, _ in d.entries() for t in e["tags"]) for d in sides]
    table(["Entries", *heads], [[t, *(c[t] for c in count)] for t in sorted(PLAYER_TAGS)])

    print("## Systems\n\nTagged entries, of the entries with facts.\n")
    table(["System", *heads], [[s, *(f"{len(d.tags.get(s, {}))} of {len(d.games.get(s, {}))}" for d in sides)]
                               for s in sorted(set().union(*(d.tags for d in sides)))])

    print("## Errors and warnings\n")
    wrong = [errors(d, corrections) for d in sides]
    found = [warnings(d) for d in sides]
    table(["", *heads], [["**Errors**", *map(len, wrong)]] + [[f"{text} (`{k}`)", *(len(w[k]) for w in found)] for k, text in WARNINGS.items()])


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--before", help="a revision, or a folder with the two files, to compare with")
    ap.add_argument("--check", action="store_true", help="errors only; exit 1 when there are any")
    ap.add_argument("--list", choices=list(WARNINGS), help="the entries behind one warning")
    ap.add_argument("--lens", nargs="+", metavar=("SYSTEM", "TAG"), help="a way through the Lens")
    args = ap.parse_args()
    data = load()
    corrections = read_corrections(data.vocab)
    sides = ([load(args.before)] if args.before else []) + [data]
    if args.lens:
        system, *steps = args.lens
        for d in sides:
            unknown = [s for s in steps if s not in set(d.axis) | {"solo", "multi", "story-some"}]
            if system not in d.games or unknown:
                raise SystemExit(f"not in the data: {system if system not in d.games else ', '.join(unknown)}")
            counts, left = lens(d, system, steps)
            print(f"{d.name}: {system} {counts[0]}" + "".join(f" > {s} {n}" for s, n in zip(steps, counts[1:])))
            for q in left:
                print(f"  {q} {d.label(system, q)}")
    elif args.list:
        for system, q in warnings(data)[args.list]:
            print(system, q, data.label(system, q), sep="\t")
    elif args.check:
        wrong = errors(data, corrections, json.loads(VOCAB.read_text()))
        print("\n".join(wrong) or f"Lens data: no errors, {len(corrections)} corrections in effect")
        sys.exit(bool(wrong))
    else:
        report(sides, corrections)


if __name__ == "__main__":
    main()
