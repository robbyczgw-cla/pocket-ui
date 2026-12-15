//! The device tables against their one source, assets/data/devices.toml, and against what reads them: a handheld added or
//! changed in one place only (the TOML, the generated `devices.rs`, the models of src/device.rs, the usage counter's list,
//! docs/DEVICES.md or the release routes) turns these red. `scripts/devices-gen.py` rewrites the generated parts.
use super::*;
use crate::device::{from_override, Model};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const REGENERATE: &str = "edit assets/data/devices.toml, then run scripts/devices-gen.py";

fn repo_root() -> PathBuf {
    PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_else(|| env!("CARGO_MANIFEST_DIR").into()))
}

fn repo_file(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// A value of the TOML subset devices.toml is written in.
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    Strs(Vec<String>),
    Ints(Vec<i64>),
}

/// One `[[kind]]` table.
#[derive(Debug, Default)]
struct Entry {
    kind: String,
    keys: BTreeMap<String, Value>,
}

impl Entry {
    fn str(&self, key: &str) -> Option<&str> {
        self.keys.get(key).map(|v| match v {
            Value::Str(s) => s.as_str(),
            other => panic!("{key}: a string, not {other:?}"),
        })
    }

    fn need(&self, key: &str) -> &str {
        self.str(key).unwrap_or_else(|| panic!("{:?}: no {key}", self.keys.get("key")))
    }

    fn flag(&self, key: &str) -> bool {
        match self.keys.get(key) {
            None => false,
            Some(Value::Bool(b)) => *b,
            Some(other) => panic!("{key}: a bool, not {other:?}"),
        }
    }

    fn strs(&self, key: &str) -> Vec<String> {
        match self.keys.get(key) {
            None => Vec::new(),
            Some(Value::Strs(l)) => l.clone(),
            // `[]` reads as an empty list of numbers.
            Some(Value::Ints(l)) if l.is_empty() => Vec::new(),
            Some(other) => panic!("{key}: a list of strings, not {other:?}"),
        }
    }

    fn screen(&self) -> (u32, u32) {
        match self.keys.get("screen") {
            Some(Value::Ints(v)) if v.len() == 2 => (v[0] as u32, v[1] as u32),
            other => panic!("{:?}: screen is [w, h], not {other:?}", self.str("key")),
        }
    }

    fn inches(&self) -> Option<f32> {
        self.keys.get("inches").map(|v| match v {
            Value::Float(f) => *f as f32,
            Value::Int(i) => *i as f32,
            other => panic!("inches: a number, not {other:?}"),
        })
    }

    fn table(&self) -> Option<&str> {
        self.str("table")
    }
}

/// Reads devices.toml independently of the generator (which uses Python's tomllib): `[[kind]]` headers, `key = value` with a
/// string (also a `"""` block without escapes), an integer, a float, a bool or a one-line list of strings or integers, `#`
/// comments. Anything else fails with its line, so the file can't drift into syntax only one of the two readers understands.
fn parse(text: &str) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    let mut lines = text.lines().enumerate();
    while let Some((n, raw)) = lines.next() {
        let line = strip_comment(raw).trim();
        let at = || format!("devices.toml line {}: {raw}", n + 1);
        if line.is_empty() {
            continue;
        }
        if let Some(kind) = line.strip_prefix("[[").and_then(|l| l.strip_suffix("]]")) {
            assert!(kind.chars().all(|c| c.is_ascii_lowercase() || c == '_'), "{}: a table name", at());
            out.push(Entry { kind: kind.to_string(), ..Entry::default() });
            continue;
        }
        let (key, value) = line.split_once(" = ").unwrap_or_else(|| panic!("{}: not `key = value`", at()));
        let value = if value.trim() == "\"\"\"" {
            let mut block = String::new();
            loop {
                let (_, l) = lines.next().unwrap_or_else(|| panic!("{}: an open \"\"\" block", at()));
                if l == "\"\"\"" {
                    break;
                }
                assert!(!l.contains('\\') && !l.contains("\"\"\""), "{}: escapes in a \"\"\" block", at());
                block.push_str(l);
                block.push('\n');
            }
            Value::Str(block)
        } else {
            parse_value(value.trim()).unwrap_or_else(|| panic!("{}: unsupported value", at()))
        };
        let entry = out.last_mut().unwrap_or_else(|| panic!("{}: a key before any [[table]]", at()));
        assert!(entry.keys.insert(key.trim().to_string(), value).is_none(), "{}: key twice", at());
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
    if let Some(inner) = s.strip_prefix('[') {
        let inner = inner.strip_suffix(']')?;
        if inner.trim_start().starts_with('"') {
            let (mut items, mut rest) = (Vec::new(), inner);
            loop {
                rest = rest.trim_start();
                if rest.is_empty() {
                    return Some(Value::Strs(items));
                }
                let (item, after) = parse_string(rest)?;
                items.push(item);
                rest = after.trim_start();
                rest = rest.strip_prefix(',').unwrap_or(rest);
            }
        }
        let ints: Option<Vec<i64>> = inner.split(',').map(str::trim).filter(|x| !x.is_empty()).map(|x| x.parse().ok()).collect();
        return ints.map(Value::Ints);
    }
    match s {
        "true" => Some(Value::Bool(true)),
        "false" => Some(Value::Bool(false)),
        _ if s.contains('.') => s.parse().ok().map(Value::Float),
        _ => s.parse().ok().map(Value::Int),
    }
}

/// The file's tables by kind.
fn toml_of(text: &str) -> BTreeMap<String, Vec<Entry>> {
    let mut out: BTreeMap<String, Vec<Entry>> = BTreeMap::new();
    for e in parse(text) {
        out.entry(e.kind.clone()).or_default().push(e);
    }
    out
}

fn toml() -> BTreeMap<String, Vec<Entry>> {
    toml_of(&repo_file("assets/data/devices.toml"))
}

fn table_const(id: &str) -> &'static [H700Board] {
    match id {
        "h700" => H700_BOARDS,
        "rk3566" => RK3566_BOARDS,
        "rk3326" => RK3326_BOARDS,
        "darkos" => DARKOS_BOARDS,
        other => panic!("no table {other}"),
    }
}

#[test]
fn the_reader_reads_the_subset_and_refuses_the_rest() {
    let e = parse("# head\n[[device]]\nkey = \"a\" # note\nscreen = [640, 480]\ninches = 3.5\nlid = true\ncompatible = [\"x,y\", \"c#d\"]\nnote = \"\"\"\nline one\nline two\n\"\"\"\n");
    assert_eq!(e.len(), 1);
    assert_eq!(e[0].keys["key"], Value::Str("a".into()));
    assert_eq!(e[0].keys["screen"], Value::Ints(vec![640, 480]));
    assert_eq!(e[0].keys["inches"], Value::Float(3.5));
    assert_eq!(e[0].keys["lid"], Value::Bool(true));
    assert_eq!(e[0].keys["compatible"], Value::Strs(vec!["x,y".into(), "c#d".into()]));
    assert_eq!(e[0].keys["note"], Value::Str("line one\nline two\n".into()));
    for bad in ["[[Device]]\n", "[[device]]\nkey = 'a'\n", "[[device]]\nkey\n", "[[device]]\nscreen = [640,\n", "key = \"a\"\n",
        "[[device]]\nnote = \"\"\"\nopen\n"] {
        assert!(std::panic::catch_unwind(|| parse(bad)).is_err(), "{bad:?} must fail");
    }
}

/// Every generated board table is the TOML's rows of that table, in its order, field by field (the dArkOS rows have no
/// device tree: no `compatible`, Wi-Fi or lid).
#[test]
fn every_board_table_is_the_toml_s_rows() {
    let t = toml();
    for table in &t["table"] {
        let id = table.need("id");
        let rows: Vec<&Entry> = t["device"].iter().filter(|d| d.table() == Some(id)).collect();
        let got = table_const(id);
        let keys = |v: Vec<&str>| v.join(" ");
        assert_eq!(keys(got.iter().map(|b| b.key).collect()), keys(rows.iter().map(|d| d.need("key")).collect()), "{id}: {REGENERATE}");
        for (b, d) in got.iter().zip(&rows) {
            let k = b.key;
            assert_eq!(b.name, d.need("name"), "{k}: {REGENERATE}");
            assert_eq!(b.compatible.iter().map(|c| c.to_string()).collect::<Vec<_>>(), d.strs("compatible"), "{k}: {REGENERATE}");
            assert_eq!(b.screen, d.screen(), "{k}: {REGENERATE}");
            assert_eq!((b.sticks, b.wifi, b.lid), (d.flag("sticks"), d.flag("wifi"), d.flag("lid")), "{k}: {REGENERATE}");
        }
    }
}

/// The RK3566 quirks and every board's size are the TOML's: HOME, the second card slot, the tree's `model`, and the inches
/// `Model::panel_inches` reads (a dArkOS row by the name after `darkos-`).
#[test]
fn the_rk3566_quirks_and_the_panel_sizes_are_the_toml_s() {
    let t = toml();
    for d in t["device"].iter().filter(|d| d.table() == Some("rk3566")) {
        let b = RK3566_BOARDS.iter().find(|b| b.key == d.need("key")).unwrap();
        let home = match d.need("home") {
            "f-key" => Rk3566Home::FKey,
            "right-stick-click" => Rk3566Home::RightStickClick,
            other => panic!("{}: home {other}", b.key),
        };
        assert_eq!(rk3566_home(b), home, "{}", b.key);
        assert_eq!(rk3566_second_card_slot(b), d.flag("second_card_slot"), "{}", b.key);
        let tree = RK3566_TREE_MODELS.iter().find(|(k, _)| *k == b.key).map(|(_, m)| m.to_string());
        assert_eq!(tree, d.str("tree_model").map(str::to_string), "{}", b.key);
        assert_eq!(crate::device_model::rk3566_tree_model(b), d.str("tree_model").unwrap_or(b.name), "{}", b.key);
    }
    for d in t["device"].iter().filter(|d| d.table().is_some()) {
        assert_eq!(board_inches(d.need("key")), d.inches(), "{}: {REGENERATE}", d.need("key"));
    }
}

/// The usage counter's slugs, Rust's side: every counted device (a `usage_after` row right after the device it names), each
/// family's unknown model, every Android pair, in the TOML's order (`update_hint` tests hold scripts/usage-check-assets.py to
/// the same list).
#[test]
fn the_usage_slugs_are_the_toml_s() {
    let t = toml();
    let counted: Vec<&Entry> = t["device"].iter().filter(|d| !matches!(d.keys.get("usage"), Some(Value::Bool(false)))).collect();
    let mut want: Vec<String> = counted.iter().filter(|d| d.str("usage_after").is_none()).map(|d| d.need("key").to_string()).collect();
    for d in counted.iter().filter(|d| d.str("usage_after").is_some()) {
        let at = want.iter().position(|k| k == d.need("usage_after")).unwrap_or_else(|| panic!("{}: usage_after names no counted row", d.need("key")));
        want.insert(at + 1, d.need("key").to_string());
    }
    want.extend(t["counter"].iter().map(|c| c.need("slug").to_string()));
    for soc in &t["android_soc"] {
        for ram in &t["android_ram"] {
            want.push(format!("android-{}-{}", soc.need("slug"), ram.need("slug")));
        }
    }
    assert_eq!(USAGE_TARGETS.iter().map(|s| s.to_string()).collect::<Vec<_>>(), want, "{REGENERATE}");
}

/// What the code knows about each TOML device and the TOML about each model of the code, as findings: a model of
/// `Model::FIXED`, a board row or a TrimUI/dArkOS board without its TOML row, a TOML row no model answers to, or one whose
/// name, screen, size or first-start words differ.
fn model_findings(devices: &[Entry]) -> Vec<String> {
    let mut found = Vec::new();
    let by_key: BTreeMap<&str, &Entry> = devices.iter().map(|d| (d.need("key"), d)).collect();
    let mut code: Vec<Model> = Model::FIXED.to_vec();
    code.extend(H700_BOARDS.iter().map(Model::H700));
    code.extend(RK3566_BOARDS.iter().map(Model::Rk3566));
    code.extend(RK3326_BOARDS.iter().map(Model::Rk3326));
    #[cfg(feature = "brick")]
    code.extend(crate::brick_profile::Board::ALL.into_iter().map(Model::Brick));
    #[cfg(feature = "brick")]
    code.extend(crate::darkos::BOARDS.iter().map(Model::H700));
    for m in &code {
        let Some(d) = by_key.get(m.key()) else {
            found.push(format!("{} ({}) has no row in assets/data/devices.toml", m.key(), m.name()));
            continue;
        };
        let k = m.key();
        if m.name() != d.need("name") {
            found.push(format!("{k}: the code calls it {:?}, devices.toml {:?}", m.name(), d.need("name")));
        }
        if m.screen() != d.screen() {
            found.push(format!("{k}: screen {:?} in the code, {:?} in devices.toml", m.screen(), d.screen()));
        }
        if m.panel_inches() != d.inches() {
            found.push(format!("{k}: inches {:?} in the code, {:?} in devices.toml", m.panel_inches(), d.inches()));
        }
        if (m.played_on(), m.beta()) != (d.flag("played_on"), d.flag("beta")) {
            found.push(format!("{k}: played_on/beta {:?} in the code, {:?} in devices.toml", (m.played_on(), m.beta()), (d.flag("played_on"), d.flag("beta"))));
        }
    }
    let known: Vec<&str> = code.iter().map(|m| m.key()).collect();
    for d in devices {
        let k = d.need("key");
        // The TrimUI boards and the dArkOS rows exist only in a `--features brick` build.
        if !cfg!(feature = "brick") && (d.need("family") == "brick" || d.table() == Some("darkos")) {
            continue;
        }
        if !known.contains(&k) {
            found.push(format!("{k}: a row of devices.toml no model of the code answers to"));
        } else if !matches!(from_override(k).model, Some(m) if m.key() == k) {
            found.push(format!("{k}: POCKETUI_DEVICE={k} does not find it"));
        }
    }
    found
}

/// Every handheld the code has a profile for has its row (name, screen, size, what the first start says), and every row
/// is a handheld `POCKETUI_DEVICE` finds by its key.
#[test]
fn every_model_has_its_row_and_every_row_a_model() {
    let t = toml();
    let found = model_findings(&t["device"]);
    assert!(found.is_empty(), "{REGENERATE} (or the model in src/device.rs):\n{}", found.join("\n"));
}

/// The guard above on a file that lost a row, gained one no model answers to, and got a model's screen wrong.
#[test]
fn a_missing_extra_or_wrong_row_is_named() {
    let text = repo_file("assets/data/devices.toml");
    let mut t = toml_of(&text).remove("device").unwrap();
    t.retain(|d| !matches!(d.need("key"), "rg35xx-plus" | "odin2"));
    let mut extra = Entry { kind: "device".into(), ..Entry::default() };
    for (k, v) in [("key", "rg99"), ("name", "Anbernic RG99"), ("family", "h700")] {
        extra.keys.insert(k.into(), Value::Str(v.into()));
    }
    extra.keys.insert("screen".into(), Value::Ints(vec![640, 480]));
    t.push(extra);
    let nova = t.iter_mut().find(|d| d.need("key") == "nova").unwrap();
    nova.keys.insert("screen".into(), Value::Ints(vec![1920, 1080]));
    let found = model_findings(&t).join("\n");
    for want in ["rg35xx-plus (Anbernic RG35XX Plus) has no row", "odin2 (AYN Odin 2) has no row", "rg99: a row of devices.toml no model", "nova: screen (1280, 960)"] {
        assert!(found.contains(want), "{want:?} not named in:\n{found}");
    }
}

fn run_devices_gen(script: &Path, check: bool) -> std::process::Output {
    let mut cmd = std::process::Command::new(script);
    if check {
        cmd.arg("--check");
    }
    cmd.env("LC_ALL", "C")
        .env("PYTHONCOERCECLOCALE", "0")
        .env("PYTHONUTF8", "0")
        .output()
        .unwrap_or_else(|e| panic!("running {}: {e}", script.display()))
}

/// Byte-for-byte drift guard: `scripts/devices-gen.py --check` runs directly (its executable bit) under `LC_ALL=C`, so the
/// TOML is read as UTF-8 under an ASCII locale, and neither `src/devices.rs` nor the usage list of
/// `scripts/usage-check-assets.py` may differ from what the TOML says; docs/DEVICES.md's H700 table and the release routes
/// must agree with it too.
#[test]
fn the_generated_files_match_the_generator() {
    let script = repo_root().join("scripts/devices-gen.py");
    let out = run_devices_gen(&script, true);
    assert!(
        out.status.success(),
        "{} --check failed ({}):\n{}{}",
        script.display(),
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
}

/// A copy of the files the generator reads and writes, for the proofs below.
struct Copy {
    _dir: tempfile::TempDir,
    root: PathBuf,
    clean: BTreeMap<&'static str, String>,
}

const GEN_FILES: [&str; 6] =
    ["scripts/devices-gen.py", "assets/data/devices.toml", "src/devices.rs", "scripts/usage-check-assets.py", "docs/DEVICES.md", "scripts/release-routes.json"];

impl Copy {
    fn new() -> Copy {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        let mut clean = BTreeMap::new();
        for rel in GEN_FILES {
            let dst = root.join(rel);
            std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
            std::fs::copy(repo_root().join(rel), &dst).unwrap();
            clean.insert(rel, repo_file(rel));
        }
        Copy { _dir: dir, root, clean }
    }

    fn reset(&self) {
        for (rel, text) in &self.clean {
            std::fs::write(self.root.join(rel), text).unwrap();
        }
    }

    /// `rel` with `from` replaced by `to` once (which must be there), then the check's (success, stderr).
    fn check_with(&self, rel: &'static str, from: &str, to: &str) -> (bool, String) {
        self.reset();
        assert!(self.clean[rel].contains(from), "{rel} lacks {from:?}");
        std::fs::write(self.root.join(rel), self.clean[rel].replacen(from, to, 1)).unwrap();
        let out = run_devices_gen(&self.root.join("scripts/devices-gen.py"), true);
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

/// Proofs that the check goes red where the single source is bypassed: a TOML edit without running the script, a hand-edited
/// generated file or usage list, a key, name, `compatible` or usage slug that collides with another one in another case, a
/// device the release routes test that the TOML lost, and an H700 docs row that is missing or wrong. A clean copy passes.
#[test]
fn the_check_refuses_drift_collisions_and_missing_devices() {
    let c = Copy::new();
    let clean = run_devices_gen(&c.root.join("scripts/devices-gen.py"), true);
    assert!(clean.status.success(), "a clean copy must pass: {}", String::from_utf8_lossy(&clean.stderr));

    let toml = "assets/data/devices.toml";
    // Rows are added in front of the first counter (a `[[device]]` may follow other tables in TOML).
    const COUNTER: &str = "[[counter]]\nslug = \"rocknix-other\"";
    let cases: Vec<(&str, &'static str, String, String, Vec<&str>)> = vec![
        ("a TOML edit without the script", toml, "key = \"rg353ps\"\nname = \"Anbernic RG353PS\"".into(), "key = \"rg353ps\"\nname = \"Anbernic RG353PS2\"".into(), vec!["src/devices.rs differs"]),
        ("a hand-edited board table", "src/devices.rs", "pub const H700_BOARDS: &[H700Board] = &[\n".into(), "pub const H700_BOARDS: &[H700Board] = &[\n    board(\"rogue\", \"Rogue\", &[], (640, 480), false, false, false),\n".into(), vec!["src/devices.rs differs"]),
        ("a hand-edited usage list", "scripts/usage-check-assets.py", "    (\"rg28xx\", \"h700\", \"H700\", \"1 GB\"),\n".into(), String::new(), vec!["scripts/usage-check-assets.py differs"]),
        ("a key in another case", toml, COUNTER.into(), "[[device]]\nkey = \"RG28XX\"\nname = \"Probe\"\nfamily = \"h700\"\nchip = \"H700\"\nram = \"1 GB\"\nscreen = [640, 480]\n\n[[counter]]\nslug = \"rocknix-other\"".into(), vec!["device key 'RG28XX' collides with 'rg28xx' (case-insensitive)"]),
        ("a compatible in another case", toml, COUNTER.into(), "[[device]]\nkey = \"probe\"\nname = \"Probe\"\nfamily = \"h700\"\nchip = \"H700\"\nram = \"1 GB\"\nscreen = [640, 480]\ntable = \"h700\"\ncompatible = [\"Anbernic,RG28XX\"]\nsticks = false\nwifi = false\nlid = false\n\n[[counter]]\nslug = \"rocknix-other\"".into(), vec!["compatible 'Anbernic,RG28XX' collides with 'anbernic,rg28xx' (case-insensitive)"]),
        ("a name in another case", toml, COUNTER.into(), "[[device]]\nkey = \"probe\"\nname = \"anbernic rg28xx\"\nfamily = \"h700\"\nchip = \"H700\"\nram = \"1 GB\"\nscreen = [640, 480]\n\n[[counter]]\nslug = \"rocknix-other\"".into(), vec!["device name 'anbernic rg28xx' collides with 'Anbernic RG28XX' (case-insensitive)"]),
        ("a usage slug in another case", toml, "slug = \"rocknix-other\"".into(), "slug = \"MiniV2\"".into(), vec!["usage slug 'MiniV2' collides with 'miniv2' (case-insensitive)"]),
        ("a device the release routes test, gone from the TOML", toml, "[[device]]\nkey = \"r36s\"".into(), "[[device]]\nkey = \"r36s-gone\"".into(), vec!["scripts/release-routes.json", "'r36s' is no device"]),
        ("a docs row gone", "docs/DEVICES.md", "| `rg-sp` | `Anbernic RG-SP` / `anbernic,rg-sp` | 720×480 | no | yes | yes | |\n".into(), String::new(), vec!["docs/DEVICES.md H700 table lists", "devices.toml's h700 rows are"]),
        ("a docs row with another screen", "docs/DEVICES.md", "| `rg34xx` | `Anbernic RG34XX` / `anbernic,rg34xx` | 720×480 |".into(), "| `rg34xx` | `Anbernic RG34XX` / `anbernic,rg34xx` | 640×480 |".into(), vec!["rg34xx: screen '640×480', devices.toml says '720×480'"]),
        ("a usage_after outside the family", toml, "usage_after = \"darkos-r36s\"".into(), "usage_after = \"r36s\"".into(), vec!["darkos-rgb10: usage_after must name another counted device of its family"]),
        ("a docs row without the lid", "docs/DEVICES.md", "| `rg34xx-sp` | `Anbernic RG34XX-SP` / `anbernic,rg34xx-sp` | 720×480 | yes | yes | yes |".into(), "| `rg34xx-sp` | `Anbernic RG34XX-SP` / `anbernic,rg34xx-sp` | 720×480 | yes | yes | no |".into(), vec!["rg34xx-sp: lid False, devices.toml says True"]),
    ];
    for (what, rel, from, to, wants) in cases {
        let (ok, err) = c.check_with(rel, &from, &to);
        assert!(!ok, "{what}: the check must fail");
        for want in wants {
            assert!(err.contains(want), "{what}: {want:?} not in:\n{err}");
        }
    }

    // A CRLF checkout: --check compares bytes, so the usage list with CRLF line ends is stale, while docs/DEVICES.md (only
    // compared, never written) reads the same with CRLF; writing turns the usage list back into the LF bytes.
    c.reset();
    for rel in ["scripts/usage-check-assets.py", "docs/DEVICES.md"] {
        std::fs::write(c.root.join(rel), c.clean[rel].replace('\n', "\r\n")).unwrap();
    }
    let crlf = run_devices_gen(&c.root.join("scripts/devices-gen.py"), true);
    let err = String::from_utf8_lossy(&crlf.stderr);
    assert!(!crlf.status.success() && err.contains("scripts/usage-check-assets.py differs"), "a CRLF usage list must be stale: {err}");
    assert!(!err.contains("docs/DEVICES.md"), "a CRLF docs file reads the same: {err}");
    let wrote = run_devices_gen(&c.root.join("scripts/devices-gen.py"), false);
    assert!(wrote.status.success(), "writing over a CRLF checkout: {}", String::from_utf8_lossy(&wrote.stderr));
    assert_eq!(std::fs::read(c.root.join("scripts/usage-check-assets.py")).unwrap(), c.clean["scripts/usage-check-assets.py"].as_bytes(), "back to LF");
    let again = run_devices_gen(&c.root.join("scripts/devices-gen.py"), true);
    assert!(again.status.success(), "after writing, --check passes (docs/DEVICES.md still CRLF): {}", String::from_utf8_lossy(&again.stderr));

    // Writing mode repairs what it writes (the generated files), and still refuses what it only compares.
    c.reset();
    std::fs::write(c.root.join("src/devices.rs"), "// hand-edited\n").unwrap();
    let wrote = run_devices_gen(&c.root.join("scripts/devices-gen.py"), false);
    assert!(wrote.status.success(), "{}", String::from_utf8_lossy(&wrote.stderr));
    assert_eq!(std::fs::read_to_string(c.root.join("src/devices.rs")).unwrap(), c.clean["src/devices.rs"], "the script rewrites the generated file");
}
