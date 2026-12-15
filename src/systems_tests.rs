//! The system tables against their one source, assets/data/systems.toml, and against what reads them: a system added or
//! changed in one place only (the TOML, the generated `systems.rs`, the manual, pocket-core's routes or the lists of
//! handhelds) turns these red. `scripts/systems-gen.py` rewrites the generated parts.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const REGENERATE: &str = "edit assets/data/systems.toml, then run scripts/systems-gen.py";

fn repo_root() -> PathBuf {
    PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_else(|| env!("CARGO_MANIFEST_DIR").into()))
}

fn repo_file(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// A value of the TOML subset systems.toml is written in.
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Str(String),
    Int(i64),
    List(Vec<String>),
}

/// One `[[system]]` with its `[system.<name>]` sub-tables, or one `[[family]]`.
#[derive(Debug, Default)]
struct Entry {
    kind: String,
    keys: BTreeMap<String, Value>,
    tables: BTreeMap<String, BTreeMap<String, Value>>,
}

/// Reads systems.toml independently of the generator (which uses Python's tomllib): `[[system]]`, `[[family]]` and
/// `[system.<name>]` headers, `key = value` with a string, an integer (decimal or 0x hex) or a one-line list of strings, `#` comments.
/// Anything else fails with its line, so the file can't drift into syntax only one of the two readers understands.
fn parse(text: &str) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    let mut table: Option<String> = None;
    for (n, raw) in text.lines().enumerate() {
        let line = strip_comment(raw).trim();
        let at = || format!("systems.toml line {}: {raw}", n + 1);
        if line.is_empty() {
            continue;
        }
        if let Some(kind @ ("system" | "family")) = line.strip_prefix("[[").and_then(|l| l.strip_suffix("]]")) {
            out.push(Entry { kind: kind.to_string(), ..Entry::default() });
            table = None;
            continue;
        }
        if let Some(name) = line.strip_prefix("[system.").and_then(|l| l.strip_suffix(']')) {
            let entry = out.last_mut().filter(|e| e.kind == "system").unwrap_or_else(|| panic!("{}: a sub-table outside a [[system]]", at()));
            assert!(entry.tables.insert(name.to_string(), BTreeMap::new()).is_none(), "{}: twice", at());
            table = Some(name.to_string());
            continue;
        }
        let (key, value) = line.split_once(" = ").unwrap_or_else(|| panic!("{}: not `key = value`", at()));
        let value = parse_value(value.trim()).unwrap_or_else(|| panic!("{}: unsupported value", at()));
        let entry = out.last_mut().unwrap_or_else(|| panic!("{}: a key before any [[system]]", at()));
        let map = match &table {
            Some(t) => entry.tables.get_mut(t).unwrap(),
            None => &mut entry.keys,
        };
        assert!(map.insert(key.trim().to_string(), value).is_none(), "{}: key twice", at());
    }
    out
}

fn strip_comment(line: &str) -> &str {
    let (mut quoted, mut escaped) = (false, false);
    for (i, c) in line.char_indices() {
        if quoted {
            quoted = escaped || c != '"';
            escaped = !escaped && c == '\\';
        } else if c == '"' {
            quoted = true;
        } else if c == '#' {
            return &line[..i];
        }
    }
    line
}

fn parse_string(s: &str) -> Option<(String, &str)> {
    let mut chars = s.strip_prefix('"')?.char_indices();
    let mut out = String::new();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, &s[i + 2..])),
            '\\' => out.push(match chars.next()?.1 {
                '"' => '"',
                '\\' => '\\',
                _ => return None,
            }),
            c => out.push(c),
        }
    }
    None
}

fn parse_value(s: &str) -> Option<Value> {
    if s.starts_with('"') {
        let (v, rest) = parse_string(s)?;
        return rest.trim().is_empty().then_some(Value::Str(v));
    }
    if let Some(mut rest) = s.strip_prefix('[') {
        let mut items = Vec::new();
        loop {
            rest = rest.trim_start();
            if let Some(end) = rest.strip_prefix(']') {
                return end.trim().is_empty().then_some(Value::List(items));
            }
            let (item, after) = parse_string(rest)?;
            items.push(item);
            rest = after.trim_start();
            rest = rest.strip_prefix(',').unwrap_or(rest);
        }
    }
    match s.strip_prefix("0x") {
        Some(hex) => i64::from_str_radix(hex, 16).ok().map(Value::Int),
        None => s.parse().ok().map(Value::Int),
    }
}

fn str_of(map: &BTreeMap<String, Value>, key: &str) -> Option<String> {
    map.get(key).map(|v| match v {
        Value::Str(s) => s.clone(),
        other => panic!("{key}: a string, not {other:?}"),
    })
}

fn list_of(map: &BTreeMap<String, Value>, key: &str) -> Vec<String> {
    map.get(key).map_or_else(Vec::new, |v| match v {
        Value::List(l) => l.clone(),
        other => panic!("{key}: a list, not {other:?}"),
    })
}

fn case_named(name: &str) -> FormFactor {
    match name {
        "handheld-cart" => FormFactor::HandheldCart,
        "console-cart" => FormFactor::ConsoleCart,
        "jewel-case" => FormFactor::JewelCase,
        "dvd-case" => FormFactor::DvdCase,
        "umd-case" => FormFactor::UmdCase,
        "card-box" => FormFactor::CardBox,
        other => panic!("unknown case {other:?}"),
    }
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// The file's `[[system]]` and `[[family]]` tables.
fn toml() -> (Vec<Entry>, Vec<Entry>) {
    let (systems, families): (Vec<Entry>, Vec<Entry>) = parse(&repo_file("assets/data/systems.toml")).into_iter().partition(|e| e.kind == "system");
    (systems, families)
}

/// Every system of the TOML is compiled in, in its order, with every field as the file says; nothing else is.
#[test]
fn the_compiled_table_is_the_toml() {
    let (entries, _) = toml();
    let ids: Vec<String> = entries.iter().map(|e| str_of(&e.keys, "id").expect("every system has an id")).collect();
    let compiled: Vec<&str> = SYSTEMS.iter().map(|s| s.id).collect();
    assert_eq!(ids, strs(&compiled), "the systems or their order differ: {REGENERATE}");
    for (e, s) in entries.iter().zip(SYSTEMS) {
        let id = s.id;
        let k = &e.keys;
        assert_eq!(str_of(k, "short").as_deref(), s.short, "{id}: short; {REGENERATE}");
        assert_eq!(case_named(&str_of(k, "case").unwrap_or_else(|| panic!("{id}: no case"))), s.case, "{id}: case; {REGENERATE}");
        assert_eq!(list_of(k, "folders"), strs(s.folders), "{id}: folders; {REGENERATE}");
        assert_eq!(list_of(k, "short_folders"), strs(s.short_folders), "{id}: short_folders; {REGENERATE}");
        assert_eq!(list_of(k, "case_folders"), strs(s.case_folders), "{id}: case_folders; {REGENERATE}");
        match (e.tables.get("catalog"), s.catalog) {
            (None, None) => {}
            (Some(c), Some(have)) => {
                assert_eq!(str_of(c, "name").as_deref(), Some(have.name), "{id}: catalog name; {REGENERATE}");
                assert_eq!(list_of(c, "lookup"), strs(have.lookup), "{id}: catalog lookup; {REGENERATE}");
                assert_eq!(str_of(c, "launcher").as_deref(), Some(have.launcher), "{id}: launcher; {REGENERATE}");
                assert_eq!(c.get("colour"), Some(&Value::Int(have.colour as i64)), "{id}: colour; {REGENERATE}");
                assert_eq!(list_of(c, "takes"), strs(have.takes), "{id}: takes; {REGENERATE}");
            }
            (want, have) => panic!("{id}: catalog {want:?} in the TOML, {have:?} compiled; {REGENERATE}"),
        }
        match (e.tables.get("pocket_core"), s.pocket_core) {
            (None, None) => {}
            (Some(p), Some(have)) => {
                assert_eq!(list_of(p, "folders"), strs(have.folders), "{id}: pocket-core folders; {REGENERATE}");
                assert_eq!(str_of(p, "core").as_deref(), Some(have.core), "{id}: pocket-core core; {REGENERATE}");
            }
            (want, have) => panic!("{id}: pocket_core {want:?} in the TOML, {have:?} compiled; {REGENERATE}"),
        }
    }
}

/// What the shelf, the spines and the Android library ask (`system_names::short`, `cabinet::FormFactor::of`,
/// `document_library::system`, `takes`) is what the table says, for every id and folder in it; a name in none of its
/// lists gets no short name, a CD case and no catalog entry.
#[test]
fn every_name_answers_as_its_system_says() {
    for s in SYSTEMS {
        for id in std::iter::once(&s.id).chain(s.folders).chain(s.short_folders) {
            assert_eq!(short_name(id), s.short, "{id} ({})", s.id);
        }
        for id in std::iter::once(&s.id).chain(s.folders).chain(s.case_folders) {
            assert_eq!(crate::cabinet::FormFactor::of(id), s.case, "{id} ({})", s.id);
        }
        for id in s.short_folders {
            assert_ne!(crate::cabinet::FormFactor::of(id), s.case, "{id}: listed for the short name only, so its case differs");
        }
        match s.catalog {
            Some(c) => {
                for key in std::iter::once(&s.id).chain(c.lookup) {
                    assert_eq!(crate::document_library::system(key), Some((s.id, c.name, c.launcher, c.colour)), "{key}");
                    assert_eq!(crate::document_library::system(&key.to_ascii_uppercase()).map(|x| x.0), Some(s.id), "{key} in capitals");
                }
                assert_eq!(crate::document_library::takes(s.id), c.takes);
                assert_eq!(crate::document_library::system_name(s.id), c.name);
            }
            // Not in the catalog itself; its id may still be another name of a catalog system ("arcade" finds Neo Geo).
            None => assert!(catalog(s.id).map(|c| c.0) != Some(s.id) && crate::document_library::takes(s.id).is_empty(), "{}", s.id),
        }
    }
    let catalog_ids: Vec<&str> = SYSTEMS.iter().filter(|s| s.catalog.is_some()).map(|s| s.id).collect();
    assert_eq!(crate::document_library::SYSTEM_IDS.to_vec(), catalog_ids);
    for unknown in ["", "notasystem", "GBA ", "roms"] {
        assert_eq!(short_name(unknown), None);
        assert_eq!(crate::cabinet::FormFactor::of(unknown), FormFactor::JewelCase);
        assert_eq!(catalog(unknown), None);
        assert!(takes(unknown).is_empty());
    }
}

/// The manual's table of the systems pocket-core plays (docs/user/systems.md, "On pocket-ui's own host") is the
/// TOML's, row by row: a folder, a core or a note changed in the manual alone, or in the TOML alone, is red. The
/// manual's words live only in the TOML, not in the binary.
#[test]
fn the_manual_lists_the_pocket_core_systems_of_the_toml() {
    let mut want = String::from("| System | Folders | Emulator core |\n|---|---|---|\n");
    for e in toml().0 {
        let Some(p) = e.tables.get("pocket_core") else { continue };
        let mut folders = list_of(p, "folders").iter().map(|f| format!("`{f}`")).collect::<Vec<_>>().join(", ");
        if let Some(note) = str_of(p, "manual_note") {
            folders += &format!(" ({note})");
        }
        want += &format!("| {} | {folders} | {} |\n", str_of(p, "manual_name").expect("manual_name"), str_of(p, "manual_core").expect("manual_core"));
    }
    assert_eq!(manual_table("## On pocket-ui's own host", "| System |"), want, "docs/user/systems.md and the TOML disagree: {REGENERATE}");
    assert!(want.lines().count() > 20, "the manual lists every pocket-core system, not a few");
}

/// The manual's table under `heading` that starts with `head`, up to the blank line after it.
fn manual_table(heading: &str, head: &str) -> String {
    let manual = repo_file("docs/user/systems.md");
    let section = &manual[manual.find(heading).unwrap_or_else(|| panic!("the manual's {heading}"))..];
    let table = &section[section.find(head).expect("its table")..];
    table[..table.find("\n\n").map_or(table.len(), |e| e + 1)].to_string()
}

/// The manual's list of every recognized system (docs/user/systems.md, "All recognized systems") is the TOML's: each
/// family's row names its systems in order with their folders, and its count is the number it names. A system added
/// to the list by hand, or to the TOML without its row, is red.
#[test]
fn the_manual_lists_every_recognized_system_of_the_toml() {
    let mut want = String::from("| Family | Systems and folders |\n|---|---|\n");
    let (systems, families) = toml();
    let listing = |id: &str| systems.iter().find(|e| str_of(&e.keys, "id").as_deref() == Some(id)).and_then(|e| e.tables.get("listing"));
    let mut listed = Vec::new();
    for f in &families {
        let family = str_of(&f.keys, "id").expect("a family id");
        let names: Vec<String> = list_of(&f.keys, "systems")
            .iter()
            .map(|id| {
                let l = listing(id).unwrap_or_else(|| panic!("family {family}: {id} has no [system.listing]"));
                listed.push(id.clone());
                format!("{} ({})", str_of(l, "name").expect("a name"), list_of(l, "folders").iter().map(|x| format!("`{x}`")).collect::<Vec<_>>().join(", "))
            })
            .collect();
        want += &format!("| {} ({}) | {} |\n", str_of(&f.keys, "name").expect("a family name"), names.len(), names.join(", "));
    }
    let mut with_listing: Vec<String> = systems.iter().filter(|e| e.tables.contains_key("listing")).filter_map(|e| str_of(&e.keys, "id")).collect();
    listed.sort_unstable();
    with_listing.sort_unstable();
    assert_eq!(listed, with_listing, "every listed system is in exactly one family");
    assert_eq!(manual_table("## All recognized systems", "| Family |"), want, "docs/user/systems.md and the TOML disagree: {REGENERATE}");
    // Every folder the list names is one the TOML (or the other names of `layouts`) knows, and none belongs to two
    // listed systems.
    let known = |f: &str| {
        SYSTEMS.iter().any(|s| {
            s.id == f || [s.folders, s.short_folders, s.case_folders, s.catalog.map_or(&[][..], |c| c.lookup)].iter().any(|l| l.contains(&f))
        })
    };
    let mut seen = BTreeSet::new();
    for e in &systems {
        let Some(l) = e.tables.get("listing") else { continue };
        for folder in list_of(l, "folders") {
            assert!(known(&folder) || crate::layouts::system_ids(&folder).into_iter().any(known), "{folder}: listed, but the TOML doesn't know it");
            assert!(seen.insert(folder.to_ascii_lowercase()), "{folder}: listed twice");
        }
    }
}

/// The manual's count of the TrimUI Brick's built-in systems is the number its built-in list holds
/// (deploy/brick/es_systems.cfg, what the shelf runs on without a card's own list).
#[test]
fn the_manual_counts_the_brick_built_in_systems() {
    let built_in = repo_file("deploy/brick/es_systems.cfg").matches("<system>").count();
    let manual = repo_file("docs/user/systems.md");
    assert!(manual.contains(&format!("TrimUI Brick includes {built_in} built-in systems")), "docs/user/systems.md: the Brick lists {built_in} systems");
}

/// What the manual says starts in pocket-core does: the folders and cores of the TOML's `pocket_core` tables are
/// exactly the ones pocket-ui routes to pocket-core (`hostsys::routed_cores`, what an OS update must still carry). A
/// system routed without its row in the manual, or a row for a folder that never starts there, is red.
#[cfg(target_os = "linux")]
#[test]
fn pocket_core_plays_exactly_the_folders_the_toml_names() {
    let routed: BTreeSet<(String, String)> = crate::hostsys::routed_cores()
        .into_iter()
        .flat_map(|(core, folders)| folders.into_iter().map(move |f| (f.to_string(), core.to_string())))
        .collect();
    let named: BTreeSet<(String, String)> = SYSTEMS
        .iter()
        .filter_map(|s| s.pocket_core)
        .flat_map(|p| p.folders.iter().map(move |f| (f.to_string(), p.core.to_string())))
        .collect();
    let missing: Vec<_> = routed.difference(&named).collect();
    let extra: Vec<_> = named.difference(&routed).collect();
    assert!(missing.is_empty() && extra.is_empty(), "routed to pocket-core but not in the TOML: {missing:?}; in the TOML but not routed: {extra:?}");
}

/// The handhelds other features list on their own (frames Auto under Settings → Screen frames, the rigs with a
/// display) are handhelds in the TOML too: their games stand in a handheld's cart, card box or UMD case. A home console
/// added to one of those lists, or a handheld given a console's case, is red.
#[test]
fn the_lists_of_handhelds_agree_with_the_toml() {
    let handheld = |id: &str| matches!(crate::cabinet::FormFactor::of(id), FormFactor::HandheldCart | FormFactor::CardBox | FormFactor::UmdCase);
    for id in crate::option_table::HANDHELDS {
        assert_eq!(crate::cabinet::FormFactor::of(id), FormFactor::HandheldCart, "{id}: frame Auto treats it as a cartridge handheld");
    }
    // The GBA SP is a second rig of the `gba` system, not a folder of its own.
    for id in crate::insert_rig::HANDHELD_RIGS.iter().filter(|id| **id != "gba-sp") {
        assert!(handheld(id), "{id}: a handheld rig, but its games stand in a home console's case");
    }
    assert!(crate::insert_rig::HANDHELD_RIGS.contains(&"gba-sp"), "the GBA SP rig is the exception named above");
}

/// Every console with a fact sheet (assets/data/consoles.json, the console page) is a system of the TOML: a sheet
/// for an id the rest of pocket-ui doesn't know would never be reached by its short name or case.
#[test]
fn every_console_fact_sheet_is_a_system() {
    let sheets: serde_json::Value = serde_json::from_str(&repo_file("assets/data/consoles.json")).expect("consoles.json");
    let ids: BTreeSet<&str> = SYSTEMS.iter().map(|s| s.id).collect();
    let sheets = sheets["systems"].as_array().expect("its systems");
    assert!(sheets.len() > 40);
    for sheet in sheets {
        let id = sheet["id"].as_str().expect("an id");
        assert!(ids.contains(id), "{id}: a fact sheet without a system in assets/data/systems.toml");
    }
}

#[test]
fn the_toml_reader_takes_only_the_subset_the_file_uses() {
    let e = parse("# head\n[[system]]\nid = \"a\" # note\nfolders = [\"b\", \"c#d\"]\n\n[system.catalog]\ncolour = 0x80a878\nname = \"say \\\"hi\\\"\"\n");
    assert_eq!(e.len(), 1);
    assert_eq!(e[0].keys["id"], Value::Str("a".into()));
    assert_eq!(e[0].keys["folders"], Value::List(vec!["b".into(), "c#d".into()]));
    assert_eq!(e[0].tables["catalog"]["colour"], Value::Int(0x80a878));
    assert_eq!(e[0].tables["catalog"]["name"], Value::Str("say \"hi\"".into()));
    assert_eq!(parse("[[family]]\nid = \"f\"\nsystems = [\"a\"]\n")[0].kind, "family");
    for bad in ["[[family]]\n[system.catalog]\n", "[[other]]\n", "[[system]]\nid = 'a'\n", "[[system]]\nid = true\n", "[[system]]\nid\n", "[[system]]\nfolders = [\"a\",\n"] {
        assert!(std::panic::catch_unwind(|| parse(bad)).is_err(), "{bad:?} must fail");
    }
}

fn run_systems_gen_check(script: &Path) -> std::process::Output {
    std::process::Command::new(script)
        .arg("--check")
        .env("LC_ALL", "C")
        .env("PYTHONCOERCECLOCALE", "0")
        .env("PYTHONUTF8", "0")
        .output()
        .unwrap_or_else(|e| panic!("running {}: {e}", script.display()))
}

/// Byte-for-byte drift guard: `scripts/systems-gen.py --check` runs directly under `LC_ALL=C`, verifying the
/// executable bit, UTF-8 file handling under an ASCII locale, case-insensitive key uniqueness, and that neither
/// `src/systems.rs` nor `docs/user/systems.md` has any hand-edited drift (such as an extra match arm).
#[test]
fn the_generated_files_match_the_generator() {
    let script = repo_root().join("scripts/systems-gen.py");
    let out = run_systems_gen_check(&script);
    assert!(
        out.status.success(),
        "{} --check failed ({}):\n{}{}",
        script.display(),
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
}

/// Proves the generator rejects case-insensitive key collisions across every key space and rejects a hand-edited
/// match arm in `src/systems.rs`, while passing cleanly under `LC_ALL=C` on an unmodified copy.
#[test]
fn the_generator_rejects_case_collisions_and_hand_edited_arms() {
    let root = repo_root();
    let dir = tempfile::tempdir().expect("tempdir");
    for rel in ["scripts/systems-gen.py", "assets/data/systems.toml", "src/systems.rs", "docs/user/systems.md"] {
        let dst = dir.path().join(rel);
        std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
        std::fs::copy(root.join(rel), &dst).unwrap();
    }
    let script = dir.path().join("scripts/systems-gen.py");
    let toml_path = dir.path().join("assets/data/systems.toml");
    let rust_path = dir.path().join("src/systems.rs");
    let clean_toml = std::fs::read_to_string(&toml_path).unwrap();
    let clean_rust = std::fs::read_to_string(&rust_path).unwrap();

    let clean = run_systems_gen_check(&script);
    assert!(clean.status.success(), "clean copy failed: {}", String::from_utf8_lossy(&clean.stderr));

    let collisions = [
        ("id", "\n[[system]]\nid = \"GB\"\ncase = \"jewel-case\"\n"),
        ("short-name key", "\n[[system]]\nid = \"probe_short\"\nshort = \"PRB\"\ncase = \"jewel-case\"\nshort_folders = [\"GB\"]\n"),
        ("case key", "\n[[system]]\nid = \"probe_case\"\ncase = \"handheld-cart\"\ncase_folders = [\"GBH\"]\n"),
        (
            "catalog key",
            "\n[[system]]\nid = \"probe_catalog\"\ncase = \"jewel-case\"\n\n[system.catalog]\nname = \"Probe\"\nlookup = [\"GAMEBOY\"]\nlauncher = \"retroarch:gambatte\"\ncolour = 0x112233\ntakes = [\"gb\"]\n",
        ),
        (
            "pocket-core folder",
            "\n[[system]]\nid = \"probe_core\"\ncase = \"jewel-case\"\n\n[system.pocket_core]\nfolders = [\"GB\"]\ncore = \"gambatte\"\nmanual_name = \"Probe\"\nmanual_core = \"Gambatte\"\n",
        ),
        (
            "listed folder",
            "\n[[system]]\nid = \"probe_listing\"\ncase = \"jewel-case\"\n\n[system.listing]\nname = \"Probe\"\nfolders = [\"GB\"]\n",
        ),
    ];
    for (what, extra) in collisions {
        std::fs::write(&toml_path, format!("{clean_toml}{extra}")).unwrap();
        let out = run_systems_gen_check(&script);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{what}: case-insensitive collision must fail");
        assert!(err.contains(what) && err.contains("case-insensitive"), "{what}: unexpected stderr: {err}");
    }
    std::fs::write(&toml_path, &clean_toml).unwrap();

    let anchor = "pub fn short_name(id: &str) -> Option<&'static str> {\n    Some(match id {\n";
    assert!(clean_rust.contains(anchor), "short_name anchor present");
    let tampered = clean_rust.replacen(anchor, &format!("{anchor}        \"rogue_hand_arm\" => \"ROGUE\",\n"), 1);
    std::fs::write(&rust_path, tampered).unwrap();
    let drift = run_systems_gen_check(&script);
    let err = String::from_utf8_lossy(&drift.stderr);
    assert!(!drift.status.success(), "hand-edited match arm in src/systems.rs must fail");
    assert!(err.contains("src/systems.rs"), "expected src/systems.rs in stderr: {err}");
}
