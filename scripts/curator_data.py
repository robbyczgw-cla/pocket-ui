"""What the builders of assets/gamedb.bin and assets/curatordb.bin and scripts/curator-audit.py share: reading and writing
the two files, which hardware a tag needs, and the corrections of assets/data/curator-corrections.json.

A game on several systems is labelled once, but a port can lack a mode the original has: Final Fight is a game for two in
the arcade and on the Mega-CD, and for one on the Super Nintendo. Two things keep a tag off a system:

- the hardware (`hardware_allows`): no touch screen on the SNES, no co-op on one screen on a Game Boy;
- a correction: one version of one game, named by system and Wikidata QID, with its source.

A correction holds for its system only. Every way of writing the files goes through `corrected` / `correct_facts`, and
`joined_tags` never takes a corrected row as evidence for another system. A tag that a correction takes off stays in the game's
line with weight 0: src/curator/features.rs gives a game the tags of its Wikidata genres too, and those are the same for every
version ("3D platform game" also for the 2D one on a handheld), so the line has to say that this version lacks it.
"""
import json
import re
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CORRECTIONS = ROOT / "assets" / "data" / "curator-corrections.json"

GAMEDB_FIELDS = ["qid", "label", "year", "developers", "publishers", "genres", "series", "modes", "players", "scores", "aliases",
                 "enwiki", "sitelinks", "redump", "work", "mechanics", "inputs", "languages", "related", "follows", "followed"]
LABEL_FIELDS = ["qid", "tags", "length", "session", "difficulty", "text_heavy", "confidence", "checked"]

LENGTHS = ["short", "medium", "long", "epic", "endless"]
SESSIONS = ["pickup", "sitdown"]
DIFFICULTIES = ["easy", "moderate", "hard", "brutal"]
SCALARS = {"length": LENGTHS, "session": SESSIONS, "difficulty": DIFFICULTIES}

# ---------------------------------------------------------------- hardware

# Every system of gamedb.bin is in exactly one of these two (`unsorted_systems`; the audit fails otherwise): a system in
# neither would silently lose every "on one screen" tag, as the Xbox did.
HOME = {"nes", "fds", "snes", "n64", "gamecube", "wii", "wiiu", "megadrive", "mastersystem", "segacd", "sega32x", "saturn",
        "dreamcast", "sg-1000", "psx", "ps2", "ps3", "xbox", "pcengine", "pcenginecd", "atari2600", "atari5200", "atari7800",
        "atari800", "atarijaguar", "3do", "colecovision", "intellivision", "vectrex", "neogeo", "neocd", "amiga", "c64",
        "zxspectrum",
        "naomi", "atomiswave"}  # arcade cabinets: several players at one screen
HANDHELD = {"gb", "gbc", "gba", "nds", "3ds", "psp", "psvita", "ngp", "ngpc", "gamegear", "atarilynx", "wonderswan",
            "wonderswancolor", "virtualboy", "pokemini"}
# Two of the machine linked by cable or wireless; the PlayStation and the Saturn had a link cable too.
LINK = {"gb", "gbc", "gba", "nds", "3ds", "psp", "ngp", "ngpc", "gamegear", "atarilynx", "wonderswan", "wonderswancolor", "psx", "saturn"}
SYSTEM_ONLY = {
    # Several players on one screen need a home console (handhelds play together over link-play).
    "couch-coop": HOME,
    "couch-versus": HOME,
    "party-4p": HOME,
    "touch-screen": {"nds", "3ds"},
    "two-screens": {"nds", "3ds"},
    "motion-controls": {"wii", "3ds", "ps2", "gba"},  # Wii remote, 3DS gyro, EyeToy, GBA tilt cartridges
    "link-play": LINK,
}
NO_ANALOG = {"nes", "fds", "snes", "gb", "gbc", "gba", "megadrive", "mastersystem", "gamegear", "sg-1000", "pcengine", "pcenginecd", "ngp",
             "ngpc", "atarilynx", "atari2600", "atari7800", "wonderswan", "wonderswancolor", "virtualboy", "segacd", "sega32x", "nds",
             "pokemini"}
# The first year a console's own pad had a stick (Dual Analog, April 1997; Saturn 3D Control Pad, July 1996). A game that came
# out before can't need one.
ANALOG_SINCE = {"psx": 1997, "saturn": 1996}
# A PlayStation 2 game knows motion through the EyeToy camera only. On a game that is also on the Wii the tag means the Wii
# remote (Resident Evil 4, Ōkami), so the PlayStation 2 version doesn't get it.
MOTION_FROM_WII = {"ps2"}
# The tags that depend on the system, so a row of one system says nothing about them on another.
SYSTEM_TAGS = set(SYSTEM_ONLY) | {"needs-analog"}


def unsorted_systems(systems):
    """The systems in neither or in both of HOME and HANDHELD."""
    return sorted(s for s in systems if (s in HOME) == (s in HANDHELD))


def hardware_allows(tag, system, year=None, systems=()):
    """Whether a game of `year` (its first release; None or "" when unknown) on `system` can have `tag`; `systems` are all
    the systems the game is on."""
    if tag == "motion-controls" and system in MOTION_FROM_WII and "wii" in systems:
        return False
    if tag == "needs-analog":
        since = ANALOG_SINCE.get(system)
        return system not in NO_ANALOG and not (since and year and int(year) < since)
    return tag not in SYSTEM_ONLY or system in SYSTEM_ONLY[tag]


# ---------------------------------------------------------------- the files

def split_sections(data, magic):
    """[(name, zlib stream)] of a data file, in its order."""
    end = data.index(b"\n\n")
    header = data[:end].decode().split("\n")
    if header[0] != magic:
        raise SystemExit(f"not a {magic} file")
    base = end + 2
    return [(n, data[base + int(o):base + int(o) + int(ln)]) for n, o, ln in (l.split() for l in header[1:])]


def join_sections(sections, magic):
    """The file of `sections`: (name, text to compress) or (name, zlib stream kept as it is)."""
    blobs, header, offset = [], [magic], 0
    for name, text in sections:
        blob = text if isinstance(text, bytes) else zlib.compress(text.encode(), 9)
        header.append(f"{name} {offset} {len(blob)}")
        blobs.append(blob)
        offset += len(blob)
    return ("\n".join(header) + "\n\n").encode() + b"".join(blobs)


def replace_file(path, data):
    tmp = path.with_suffix(".tmp")
    tmp.write_bytes(data)
    tmp.replace(path)


def text_of(blob):
    return zlib.decompress(blob).decode()


def gamedb_rows(data):
    """{system: {qid: {field: text}}} of gamedb.bin's bytes."""
    out = {}
    for system, blob in split_sections(data, "PGDB1"):
        rows = {}
        for line in text_of(blob).splitlines():
            f = line.split("\t")
            f += [""] * (len(GAMEDB_FIELDS) - len(f))
            rows[f[0]] = dict(zip(GAMEDB_FIELDS, f))
        out[system] = rows
    return out


def label_of(line):
    """(qid, label) of a line of curatordb.bin."""
    f = line.split("\t")
    f += [""] * (len(LABEL_FIELDS) - len(f))
    r = dict(zip(LABEL_FIELDS, f))
    tags = {t: int(w) for t, w in (x.split(":") for x in r["tags"].split(",") if x)}
    return r["qid"], {
        "tags": {t: w for t, w in tags.items() if w},
        "off": {t for t, w in tags.items() if not w},  # taken off this version by a correction
        "length": r["length"] or None,
        "session": r["session"] or None,
        "difficulty": r["difficulty"] or None,
        "text_heavy": {"1": True, "0": False}.get(r["text_heavy"]),
        "confidence": int(r["confidence"] or 1),
        "checked": r["checked"] == "1",
    }


def line_of(qid, e, order):
    """The line of curatordb.bin for label `e`; `order` gives a tag's place in the vocabulary."""
    tags = {**e["tags"], **dict.fromkeys(e.get("off", ()), 0)}
    return "\t".join([
        qid,
        ",".join(f"{t}:{w}" for t, w in sorted(tags.items(), key=lambda kv: order[kv[0]])),
        e.get("length") or "",
        e.get("session") or "",
        e.get("difficulty") or "",
        {True: "1", False: "0"}.get(e.get("text_heavy"), ""),
        str(e["confidence"]),
        "1" if e.get("checked") else "",
    ])


def curator_rows(data):
    """(vocabulary, {system: {qid: label}}) of curatordb.bin's bytes."""
    vocab, out = None, {}
    for system, blob in split_sections(data, "PCDB1"):
        if system == "_vocab":
            vocab = json.loads(text_of(blob))
        else:
            out[system] = dict(label_of(l) for l in text_of(blob).splitlines())
    return vocab, out


# ---------------------------------------------------------------- corrections

# Two values of the Lens's Players filter come from gamedb.bin (Wikidata's modes and player counts) instead of a tag:
# "multi" ("Two or more") is the one a version can lack.
FACT_TAGS = {"multi"}
SOLO, MULTI = "single-player video game", "multiplayer video game"
# The modes src/curator/features.rs reads as "Two or more".
MULTI_MODES = {MULTI, "two-player video game", "shared/splitscreen multiplayer", "hotseat", "player versus player", "co-op mode"}


def read_corrections(vocab, path=None):
    """{(system, qid): {tag: weight}} of the correction file; weight 0 takes the tag off, 1-3 sets it. Any entry that isn't
    complete is an error: a correction without its reason and source can't be checked again."""
    raw = json.loads(Path(path or CORRECTIONS).read_text())
    if raw.get("version") != 1:
        raise SystemExit(f"corrections: version {raw.get('version')!r}, this script reads 1")
    axis = {t["id"]: t["axis"] for t in vocab["tags"]}
    out = {}
    for c in raw["corrections"]:
        name = f"corrections: {c.get('system')} {c.get('qid')} {c.get('title')}"
        missing = [k for k in ("system", "qid", "title", "tags", "reason", "source", "checked") if not c.get(k)]
        if missing:
            raise SystemExit(f"{name}: no {', '.join(missing)}")
        if c["system"] not in HOME | HANDHELD or not re.fullmatch(r"Q\d+", c["qid"]):
            raise SystemExit(f"{name}: not a system and a QID")
        if not re.fullmatch(r"\d{4}-\d\d-\d\d", c["checked"]) or not c["source"].startswith("https://"):
            raise SystemExit(f"{name}: `checked` is a date (2026-12-31), `source` a link")
        for t, w in c["tags"].items():
            if t not in FACT_TAGS and axis.get(t) in (None, "length", "session", "difficulty", "text"):
                raise SystemExit(f"{name}: {t} is not a tag a correction can change")
            if w not in (0, 1, 2, 3):
                raise SystemExit(f"{name}: {t} has weight {w!r}, not 0 to 3")
            if w and not hardware_allows(t, c["system"]):
                raise SystemExit(f"{name}: {c['system']} can't have {t}")
        key = (c["system"], c["qid"])
        if key in out:
            raise SystemExit(f"{name}: listed twice")
        out[key] = dict(c["tags"])
    return out


def tag_corrections(system, qid, corrections):
    """The correction of this version without what belongs to gamedb.bin; empty when there is none."""
    return {t: w for t, w in corrections.get((system, qid), {}).items() if t not in FACT_TAGS}


def corrected(e, system, qid, corrections):
    """Label `e` as it is on `system`'s version of the game: its "tags", and in "off" the ones it is known to lack."""
    fixed = tag_corrections(system, qid, corrections)
    tags = {**e["tags"], **fixed}
    return {**e, "tags": {t: w for t, w in tags.items() if w}, "off": {t for t, w in fixed.items() if not w}}


def correct_facts(modes, players, system, qid, corrections):
    """Wikidata's modes (a list) and player count of a game, as they are on `system`'s version."""
    multi = corrections.get((system, qid), {}).get("multi")
    if multi is None:
        return modes, players
    if not multi:
        return [SOLO], "1"
    return (modes if MULTI_MODES & set(modes) else sorted([*modes, MULTI])), ("" if players == "1" else players)


def joined_tags(rows, qid, corrections):
    """The game's tags before any system's hardware or correction, put together from its lines in the shipped file
    (`rows`, {system: label}, at least one), for a system that has no line of its own yet.

    The lines agree on everything but the tags that depend on the system and the corrected ones. For those a line that lacks
    the tag proves nothing (its hardware or a correction may have taken it off), so a tag counts when any line has it that
    was not corrected in this tag. Everything else comes from the first line."""
    touched = {t for s in rows for t in corrections.get((s, qid), {})} | SYSTEM_TAGS
    first = min(rows)
    out = {}
    for s in sorted(rows):
        fixed = corrections.get((s, qid), {})
        for t, w in rows[s]["tags"].items():
            if t not in fixed and (t in touched or s == first):
                out[t] = max(w, out.get(t, 0))
    return out
