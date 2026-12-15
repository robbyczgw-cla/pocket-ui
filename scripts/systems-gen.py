#!/usr/bin/env python3
"""Writes the system tables from their one source, assets/data/systems.toml.

    scripts/systems-gen.py           rewrite src/systems.rs and the two system tables in docs/user/systems.md
    scripts/systems-gen.py --check   exit 1 and name the files when either differs from what the TOML says

Change a system in the TOML, run the script, commit all three files together. The library's tests read the TOML
again (`systems::tests`) and fail when the compiled tables, the manual or the pocket-core routes disagree with it.
Standard library only (tomllib, Python 3.11 or newer).
"""
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TOML = ROOT / "assets/data/systems.toml"
RUST = ROOT / "src/systems.rs"
MANUAL = ROOT / "docs/user/systems.md"
MANUAL_HEADING = "## On pocket-ui's own host"
MANUAL_HEAD = "| System | Folders | Emulator core |\n|---|---|---|\n"
LISTING_HEADING = "## All recognized systems"
LISTING_HEAD = "| Family | Systems and folders |\n|---|---|\n"

CASES = {
    "handheld-cart": "HandheldCart",
    "console-cart": "ConsoleCart",
    "jewel-case": "JewelCase",
    "dvd-case": "DvdCase",
    "umd-case": "UmdCase",
    "card-box": "CardBox",
}
# A folder no system names gets a CD case (`cabinet::FormFactor::of`), so jewel-case systems need no match arm.
DEFAULT_CASE = "jewel-case"
SYSTEM_KEYS = {"id", "short", "case", "folders", "short_folders", "case_folders", "catalog", "pocket_core", "listing"}
LISTING_KEYS = {"name", "folders"}
CATALOG_KEYS = {"name", "lookup", "launcher", "colour", "takes"}
POCKET_CORE_KEYS = {"folders", "core", "manual_name", "manual_note", "manual_core"}


def fail(msg):
    sys.exit(f"systems.toml: {msg}")


def load():
    data = tomllib.loads(TOML.read_text(encoding="utf-8"))
    if set(data) != {"system", "family"}:
        fail(f"only [[system]] and [[family]] tables are allowed, found {sorted(set(data))}")
    systems, families = data["system"], data["family"]
    for f in families:
        if set(f) != {"id", "name", "systems"} or not f["systems"]:
            fail(f"a [[family]] needs id, name and systems: {f}")
    unique([f["id"] for f in families], "family")
    ids = [s.get("id") for s in systems]
    for s in systems:
        sid = s.get("id")
        if not isinstance(sid, str) or not sid:
            fail(f"a system without an id: {s}")
        if set(s) - SYSTEM_KEYS:
            fail(f"{sid}: unknown keys {sorted(set(s) - SYSTEM_KEYS)}")
        if s.get("case") not in CASES:
            fail(f"{sid}: case must be one of {sorted(CASES)}")
        for k in ("folders", "short_folders", "case_folders"):
            s.setdefault(k, [])
        if (s["folders"] or s["short_folders"]) and "short" not in s:
            fail(f"{sid}: folders and short_folders share the short name, so the system needs one")
        if s["case_folders"] and s["case"] == DEFAULT_CASE:
            fail(f"{sid}: case_folders on a {DEFAULT_CASE} system change nothing")
        c = s.get("catalog")
        if c is not None:
            if set(c) - CATALOG_KEYS or not {"name", "launcher", "colour", "takes"} <= set(c):
                fail(f"{sid}: [system.catalog] needs name, launcher, colour, takes (and may have lookup)")
            c.setdefault("lookup", [])
        p = s.get("pocket_core")
        if p is not None:
            if set(p) - POCKET_CORE_KEYS or not {"folders", "core", "manual_name", "manual_core"} <= set(p):
                fail(f"{sid}: [system.pocket_core] needs folders, core, manual_name, manual_core (and may have manual_note)")
            p.setdefault("manual_note", "")
            if not p["folders"]:
                fail(f"{sid}: [system.pocket_core] lists no folder")
        li = s.get("listing")
        if li is not None:
            if set(li) != LISTING_KEYS or not li["folders"]:
                fail(f"{sid}: [system.listing] needs name and folders")
    # Each key space maps a name to one system only.
    unique(ids, "id")
    unique([i for s in systems for i in [s["id"], *s["folders"], *s["short_folders"]] if "short" in s], "short-name key")
    unique([i for s in systems for i in [s["id"], *s["folders"], *s["case_folders"]]], "case key")
    unique([i for s in systems if "catalog" in s for i in [s["id"], *s["catalog"]["lookup"]]], "catalog key")
    unique([f for s in systems if "pocket_core" in s for f in s["pocket_core"]["folders"]], "pocket-core folder")
    unique([f for s in systems if "listing" in s for f in s["listing"]["folders"]], "listed folder")
    listed = [i for f in families for i in f["systems"]]
    unique(listed, "family member")
    with_listing = {s["id"] for s in systems if "listing" in s}
    if set(listed) != with_listing:
        fail(f"[[family]] systems and [system.listing] tables differ: {sorted(set(listed) ^ with_listing)}")
    return systems, families


def unique(keys, what):
    seen = {}
    for k in keys:
        low = k.lower()
        if low in seen:
            other = seen[low]
            if other == k:
                fail(f"{what} {k!r} belongs to two systems")
            fail(f"{what} {k!r} collides with {other!r} (case-insensitive)")
        seen[low] = k


def rs(v):
    if isinstance(v, str):
        return '"' + v.replace("\\", "\\\\").replace('"', '\\"') + '"'
    if isinstance(v, list):
        return "&[" + ", ".join(rs(x) for x in v) + "]"
    raise TypeError(v)


def pattern(keys):
    return " | ".join(rs(k) for k in keys)


def rust(systems):
    out = [
        "// @generated by scripts/systems-gen.py from assets/data/systems.toml. Edit the TOML and run the script; the",
        "// tests in src/systems_tests.rs fail while this file, the TOML or the manual disagree.",
        "//! Every system pocket-ui knows by id, from one source (`assets/data/systems.toml`): its short name for spines and",
        "//! chips, the case its games come in, the Android library's catalog entry, and the folders pocket-core plays.",
        "//! `system_names`, `document_library` and `cabinet` answer from here. The manual's words for the systems stay in the",
        "//! TOML: the script writes them into docs/user/systems.md and the tests check them there.",
        "",
        "use crate::cabinet::FormFactor;",
        "",
        "/// One system of `assets/data/systems.toml`.",
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]",
        "pub struct System {",
        "    /// Its folder name on a ROCKNIX card.",
        "    pub id: &'static str,",
        "    /// The name on a spine or a chip (`system_names::short`).",
        "    pub short: Option<&'static str>,",
        "    /// The case its games stand in (`cabinet::FormFactor::of`).",
        "    pub case: FormFactor,",
        "    /// Other folders of the same system: the short name and the case.",
        "    pub folders: &'static [&'static str],",
        "    /// Other folders that share only the short name.",
        "    pub short_folders: &'static [&'static str],",
        "    /// Other folders that share only the case.",
        "    pub case_folders: &'static [&'static str],",
        "    /// Its entry in the Android library's catalog (`document_library`).",
        "    pub catalog: Option<Catalog>,",
        "    /// The folders pocket-core plays by default, as the manual lists them (docs/user/systems.md).",
        "    pub pocket_core: Option<PocketCore>,",
        "}",
        "",
        "/// A system in the Android library's catalog.",
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]",
        "pub struct Catalog {",
        "    pub name: &'static str,",
        "    /// Other names the lookup accepts: ES-DE and Daijisho folder names, file types.",
        "    pub lookup: &'static [&'static str],",
        "    pub launcher: &'static str,",
        "    pub colour: u32,",
        "    /// The file types its players open (`document_library::takes`).",
        "    pub takes: &'static [&'static str],",
        "}",
        "",
        "/// A system pocket-core plays by default.",
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]",
        "pub struct PocketCore {",
        "    pub folders: &'static [&'static str],",
        "    /// The libretro core pocket-core runs for those folders (`hostsys`).",
        "    pub core: &'static str,",
        "}",
        "",
        "pub const SYSTEMS: &[System] = &[",
    ]
    for s in systems:
        out.append("    System {")
        out.append(f"        id: {rs(s['id'])},")
        out.append(f"        short: {'Some(' + rs(s['short']) + ')' if 'short' in s else 'None'},")
        out.append(f"        case: FormFactor::{CASES[s['case']]},")
        for k in ("folders", "short_folders", "case_folders"):
            out.append(f"        {k}: {rs(s[k])},")
        c = s.get("catalog")
        if c:
            out.append(
                f"        catalog: Some(Catalog {{ name: {rs(c['name'])}, lookup: {rs(c['lookup'])}, launcher: {rs(c['launcher'])}, "
                f"colour: 0x{c['colour']:06x}, takes: {rs(c['takes'])} }}),"
            )
        else:
            out.append("        catalog: None,")
        p = s.get("pocket_core")
        if p:
            out.append(f"        pocket_core: Some(PocketCore {{ folders: {rs(p['folders'])}, core: {rs(p['core'])} }}),")
        else:
            out.append("        pocket_core: None,")
        out.append("    },")
    out.append("];")
    catalog = [s for s in systems if "catalog" in s]
    out += [
        "",
        "/// The ids of the catalog's systems, in the file's order.",
        f"pub const CATALOG_IDS: [&str; {len(catalog)}] = [{', '.join(rs(s['id']) for s in catalog)}];",
        "",
        "/// The short name of the system with id or folder `id` (without the regional choice `system_names::short` adds).",
        "pub fn short_name(id: &str) -> Option<&'static str> {",
        "    Some(match id {",
    ]
    for s in systems:
        if "short" in s:
            out.append(f"        {pattern([s['id'], *s['folders'], *s['short_folders']])} => {rs(s['short'])},")
    out += ["        _ => return None,", "    })", "}", ""]
    out += [
        "/// The case a folder's games stand in; a CD case for a folder no system names.",
        "pub fn case_of(id: &str) -> FormFactor {",
        "    match id {",
    ]
    for s in systems:
        if s["case"] != DEFAULT_CASE:
            out.append(f"        {pattern([s['id'], *s['folders'], *s['case_folders']])} => FormFactor::{CASES[s['case']]},")
    out += [f"        _ => FormFactor::{CASES[DEFAULT_CASE]},", "    }", "}", ""]
    out += [
        "/// The catalog's entry for `id` (lower case) or one of its other names: (id, name, launcher, colour).",
        "pub fn catalog(id: &str) -> Option<(&'static str, &'static str, &'static str, u32)> {",
        "    Some(match id {",
    ]
    for s in catalog:
        c = s["catalog"]
        out.append(f"        {pattern([s['id'], *c['lookup']])} => ({rs(s['id'])}, {rs(c['name'])}, {rs(c['launcher'])}, 0x{c['colour']:06x}),")
    out += ["        _ => return None,", "    })", "}", ""]
    out += [
        "/// The file types the players of the catalog's system `id` open; none for any other id.",
        "pub fn takes(id: &str) -> &'static [&'static str] {",
        "    match id {",
    ]
    for s in catalog:
        out.append(f"        {rs(s['id'])} => {rs(s['catalog']['takes'])},")
    out += ["        _ => &[],", "    }", "}", ""]
    out += ["#[cfg(test)]", '#[path = "systems_tests.rs"]', "mod tests;", ""]
    return "\n".join(out)


def manual_table(systems):
    rows = []
    for s in systems:
        p = s.get("pocket_core")
        if not p:
            continue
        folders = ", ".join(f"`{f}`" for f in p["folders"])
        if p["manual_note"]:
            folders += f" ({p['manual_note']})"
        rows.append(f"| {p['manual_name']} | {folders} | {p['manual_core']} |\n")
    return MANUAL_HEAD + "".join(rows)


def listing_table(systems, families):
    rows = []
    for f in families:
        by_id = {s["id"]: s for s in systems}
        entries = [by_id[i]["listing"] for i in f["systems"]]
        names = ", ".join(f"{e['name']} ({', '.join(f'`{x}`' for x in e['folders'])})" for e in entries)
        rows.append(f"| {f['name']} ({len(entries)}) | {names} |\n")
    return LISTING_HEAD + "".join(rows)


def replace_table(text, heading, head, table):
    start = text.index(heading)
    at = text.index(head, start)
    end = text.find("\n\n", at)
    end = len(text) if end < 0 else end + 1
    return text[:at] + table + text[end:]


def manual(systems, families, text):
    text = replace_table(text, MANUAL_HEADING, MANUAL_HEAD, manual_table(systems))
    return replace_table(text, LISTING_HEADING, LISTING_HEAD, listing_table(systems, families))


def main():
    check = sys.argv[1:] == ["--check"]
    if sys.argv[1:] not in ([], ["--check"]):
        sys.exit(__doc__)
    systems, families = load()
    want = {RUST: rust(systems), MANUAL: manual(systems, families, MANUAL.read_text(encoding="utf-8"))}
    stale = [p for p, t in want.items() if not p.exists() or p.read_bytes() != t.encode("utf-8")]
    if check:
        for p in stale:
            print(f"{p.relative_to(ROOT)} differs from assets/data/systems.toml: run scripts/systems-gen.py", file=sys.stderr)
        sys.exit(1 if stale else 0)
    for p in stale:
        p.write_bytes(want[p].encode("utf-8"))
        print(f"wrote {p.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
