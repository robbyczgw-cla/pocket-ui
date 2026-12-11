//! One-button safe save importer for external SD cards (`Settings > Games > Import saves`).
//!
//! Players moving a games card from another handheld setup often have in-game saves in a separate
//! folder (`saves/<system>/`, `Saves/<system>/`, `Saves/.../<core>/`, or `PSP/SAVEDATA`) while
//! pocket-ui reads battery saves right beside each ROM (`<game>.srm`, `<game>.rtc`, `<game>.sav`
//! or `<game>.dsv` for Nintendo DS, and `roms/psp/PSP/SAVEDATA/<ID>/...` for PSP).
//!
//! Hard safety invariants:
//! 1. Never overwrite: if a target save already exists next to the ROM, skip it and count it as
//!    `already_present`.
//! 2. Never delete or move originals: strictly read-only copy via an atomic temp file + rename in
//!    the destination directory.
//! 3. Never follow symlinks or allow path traversal outside the card.
//! 4. Never self-match files that already sit beside the ROM or in the target `PSP/SAVEDATA`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// A scanned game currently on the player's shelf that can receive an imported save.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShelfGame {
    /// Canonical system id from the library (e.g. `"gba"`, `"nds"`, `"psx"`, `"psp"`).
    pub system: String,
    /// Full path to the ROM file on disk.
    pub path: PathBuf,
}

/// One planned non-destructive copy from a separate saves folder to beside its matching ROM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedCopy {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub system: String,
}

/// What a scan of separate save folders on the card found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanResult {
    /// Saves that can be safely copied (destination does not exist yet).
    pub to_copy: Vec<PlannedCopy>,
    /// Matched saves whose destination already exists next to the ROM.
    pub already_present: usize,
}

/// Outcome of copying planned saves.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub copied: usize,
    pub already_present: usize,
    pub failed: usize,
}

impl ImportReport {
    /// Calm one-line summary for the Settings notice banner.
    pub fn message(&self) -> String {
        if self.copied == 1 {
            "Copied 1 save. Originals stayed untouched.".to_string()
        } else if self.copied > 1 {
            format!("Copied {} saves. Originals stayed untouched.", self.copied)
        } else if self.failed > 0 {
            "Could not copy saves from the card. Check free space.".to_string()
        } else if self.already_present > 0 {
            "All card saves are already next to your games.".to_string()
        } else {
            "No extra saves found on the card.".to_string()
        }
    }
}

/// Maximum directory depth explored inside a discovered saves root.
const MAX_SAVE_ROOT_DEPTH: usize = 4;
/// Maximum directory depth explored inside a `PSP/SAVEDATA` tree.
const MAX_PSP_DEPTH: usize = 6;
/// Folder names under a saves/roms root that are pocket-ui backups or sync copies, never import sources.
const SKIP_DIRS: &[&str] = &["backup", "backups", "sync-backups", "savestates", "states"];

/// Known ROM extensions that other setups may keep inside a double-extension save name
/// (e.g. `Pokemon Emerald.gba.sav` or `Mario Kart DS.nds.sav`).
const ROM_EXTENSIONS: &[&str] = &[
    "gba", "gb", "gbc", "nes", "fds", "sfc", "smc", "snes", "n64", "z64", "v64", "nds", "dsi",
    "md", "gen", "smd", "bin", "cue", "chd", "iso", "cso", "pbp", "m3u", "gdi", "cdi", "pce",
    "sgx", "gg", "sms", "sg", "32x", "ngp", "ngc", "ws", "wsc", "lnx", "a26", "a52", "a78",
    "col", "vb", "min", "zip", "7z", "rar",
];

/// Emulator/core folder names used by setups that sort saves by core instead of system.
const CORE_FOLDERS: &[(&str, &[&str])] = &[
    ("mgba", &["gba", "gbc", "gb"]),
    ("gpsp", &["gba"]),
    ("vbam", &["gba", "gbc", "gb"]),
    ("vbanext", &["gba"]),
    ("gambatte", &["gb", "gbc"]),
    ("sameboy", &["gb", "gbc"]),
    ("gearboy", &["gb", "gbc"]),
    ("tgbdual", &["gb", "gbc"]),
    ("fceumm", &["nes", "famicom"]),
    ("nestopia", &["nes", "famicom"]),
    ("mesen", &["nes", "famicom"]),
    ("quicknes", &["nes", "famicom"]),
    ("snes9x", &["snes", "sfc"]),
    ("snes9x2005", &["snes", "sfc"]),
    ("snes9x2005plus", &["snes", "sfc"]),
    ("snes9x2010", &["snes", "sfc"]),
    ("bsnes", &["snes", "sfc"]),
    ("bsneshd", &["snes", "sfc"]),
    ("supafaust", &["snes", "sfc"]),
    ("mednafensupafaust", &["snes", "sfc"]),
    ("chimerasnes", &["snes", "sfc"]),
    ("mupen64plusnext", &["n64"]),
    ("mupen64plus", &["n64"]),
    ("paralleln64", &["n64"]),
    ("pcsxrearmed", &["psx"]),
    ("swanstation", &["psx"]),
    ("duckstation", &["psx"]),
    ("beetlepsx", &["psx"]),
    ("beetlepsxhw", &["psx"]),
    ("mednafenpsx", &["psx"]),
    ("genesisplusgx", &["megadrive", "genesis", "mastersystem", "gamegear", "segacd", "sega32x"]),
    ("picodrive", &["megadrive", "genesis", "mastersystem", "segacd", "sega32x"]),
    ("melonds", &["nds"]),
    ("melondsds", &["nds"]),
    ("desmume", &["nds"]),
    ("drastic", &["nds"]),
    ("beetlepce", &["pcengine", "pcenginecd", "tg16"]),
    ("beetlepcefast", &["pcengine", "pcenginecd", "tg16"]),
    ("mednafenpce", &["pcengine", "pcenginecd", "tg16"]),
    ("mednafenpcefast", &["pcengine", "pcenginecd", "tg16"]),
    ("beetlesupergrafx", &["pcengine", "supergrafx"]),
    ("beetleneopop", &["ngp", "ngpc"]),
    ("mednafenneopop", &["ngp", "ngpc"]),
    ("beetlecygne", &["wonderswan", "wonderswancolor"]),
    ("mednafenwswan", &["wonderswan", "wonderswancolor"]),
    ("beetlelynx", &["atarilynx"]),
    ("mednafenlynx", &["atarilynx"]),
    ("handy", &["atarilynx"]),
    ("finalburnneo", &["fbneo", "arcade", "neogeo"]),
    ("fbalpha", &["fbneo", "arcade", "neogeo"]),
    ("mame2003plus", &["mame", "arcade"]),
    ("ppsspp", &["psp"]),
    ("flycast", &["dreamcast", "naomi", "atomiswave"]),
    ("yabasanshiro", &["saturn"]),
    ("yabause", &["saturn"]),
    ("beetlesaturn", &["saturn"]),
    ("kronos", &["saturn"]),
    ("beetlevb", &["virtualboy"]),
    ("mednafenvb", &["virtualboy"]),
    ("stella", &["atari2600"]),
    ("stella2014", &["atari2600"]),
    ("prosystem", &["atari7800"]),
];

/// Regional and sibling system ids that share the same save pool when matching a separate saves folder.
const SIBLING_SYSTEMS: &[&[&str]] = &[
    &["megadrive", "genesis"],
    &["nes", "famicom"],
    &["snes", "sfc"],
    &["pcengine", "tg16"],
    &["pcenginecd", "tg16cd"],
    &["segacd", "megacd"],
    &["mastersystem", "sms"],
    &["gamegear", "gg"],
    &["atarilynx", "lynx"],
    &["arcade", "fbneo", "mame"],
    &["ngp", "ngpc"],
    &["nds", "ds"],
    &["psx", "ps1"],
    &["wonderswan", "wswan"],
    &["wonderswancolor", "wswanc"],
];

fn plain(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn dir_id(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        fs::symlink_metadata(path).ok().map(|m| (m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
}

fn is_real_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink())
}

fn is_ds_system(system: &str) -> bool {
    matches!(system.to_ascii_lowercase().as_str(), "nds" | "ds")
}

/// Resolve a save folder name (system alias, bracket tag, or core name) into candidate system ids.
pub fn systems_for_folder(name: &str) -> Vec<String> {
    let key = plain(name);
    if key.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    let mut push = |id: &str| {
        let lower = id.to_ascii_lowercase();
        if !out.contains(&lower) {
            out.push(lower);
        }
    };

    // 1. Existing pocket-ui layout aliases and bracket tags (`GBA`, `FC`, `SFC`, `Game Boy Advance (GBA)`...).
    for id in crate::layouts::system_ids(name) {
        push(id);
    }

    // 2. Direct short/canonical names that may not be in ALIASES when lowercase (e.g. `gb`, `gbc`, `pce`).
    for (folder_alias, ids) in CORE_FOLDERS {
        if *folder_alias == key {
            for id in *ids {
                push(id);
            }
        }
    }

    // 3. Always include the plain folder name itself (e.g. `gb`, `gbc`, `psx`, `n64`, `gba`) so any
    //    system id present on the shelf matches directly.
    push(&key);

    // 4. Expand regional/sibling equivalents (e.g. `genesis` <-> `megadrive`, `fc`/`famicom` <-> `nes`).
    drop(push);
    let snapshot = out.clone();
    for id in &snapshot {
        for group in SIBLING_SYSTEMS {
            if group.iter().any(|g| *g == id.as_str()) {
                for sibling in *group {
                    let lower = sibling.to_ascii_lowercase();
                    if !out.contains(&lower) {
                        out.push(lower);
                    }
                }
            }
        }
    }

    out
}

/// Candidate save source directories and optional direct `PSP/SAVEDATA` directories relative to
/// `roms_root` and an optional external `card_root`.
fn discover_save_roots(roms_root: &Path, card_root: Option<&Path>) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut bases: Vec<PathBuf> = Vec::new();
    if let Some(card) = card_root {
        bases.push(card.to_path_buf());
    }
    if let Some(parent) = roms_root.parent() {
        if !bases.contains(&parent.to_path_buf()) {
            bases.push(parent.to_path_buf());
        }
    }
    if !bases.contains(&roms_root.to_path_buf()) {
        bases.push(roms_root.to_path_buf());
    }

    let mut seen_save_dirs: HashSet<(u64, u64)> = HashSet::new();
    let mut seen_save_paths: HashSet<PathBuf> = HashSet::new();
    let mut save_roots: Vec<PathBuf> = Vec::new();

    let mut seen_psp_dirs: HashSet<(u64, u64)> = HashSet::new();
    let mut seen_psp_paths: HashSet<PathBuf> = HashSet::new();
    let mut direct_psp_dirs: Vec<PathBuf> = Vec::new();

    for base in bases {
        if !is_real_dir(&base) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&base) else { continue };
        let mut children: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()))
            .map(|e| e.path())
            .collect();
        children.sort();

        for child in children {
            let Some(name) = child.file_name().and_then(|n| n.to_str()) else { continue };
            if name.eq_ignore_ascii_case("saves") {
                let fresh = dir_id(&child).map_or_else(
                    || seen_save_paths.insert(child.clone()),
                    |id| seen_save_dirs.insert(id),
                );
                if fresh {
                    save_roots.push(child);
                }
            } else if name.eq_ignore_ascii_case("psp") {
                if let Some(savedata) = find_child_dir_ci(&child, "savedata") {
                    let fresh = dir_id(&savedata).map_or_else(
                        || seen_psp_paths.insert(savedata.clone()),
                        |id| seen_psp_dirs.insert(id),
                    );
                    if fresh {
                        direct_psp_dirs.push(savedata);
                    }
                }
            }
        }
    }

    (save_roots, direct_psp_dirs)
}

fn find_child_dir_ci(parent: &Path, target: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(parent).ok()?;
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()) {
            continue;
        }
        if entry.file_name().to_str().is_some_and(|n| n.eq_ignore_ascii_case(target)) {
            return Some(entry.path());
        }
    }
    None
}

/// Indexed game lookup per system for fast stem/filename matching.
struct GameIndex<'a> {
    /// `(system_lower, lowercase_key) -> Vec<&ShelfGame>`
    by_filename: HashMap<(String, String), Vec<&'a ShelfGame>>,
    by_stem: HashMap<(String, String), Vec<&'a ShelfGame>>,
    /// Best destination directory for `PSP/SAVEDATA` (from scanned PSP games or `<roms_root>/psp`).
    psp_dir: Option<PathBuf>,
}

impl<'a> GameIndex<'a> {
    fn build(roms_root: &Path, games: &'a [ShelfGame]) -> Self {
        let mut by_filename: HashMap<(String, String), Vec<&'a ShelfGame>> = HashMap::new();
        let mut by_stem: HashMap<(String, String), Vec<&'a ShelfGame>> = HashMap::new();
        let mut psp_dir: Option<PathBuf> = None;

        for g in games {
            let sys = g.system.to_ascii_lowercase();
            if sys == "psp" && psp_dir.is_none() {
                if let Some(parent) = g.path.parent() {
                    psp_dir = Some(parent.to_path_buf());
                }
            }
            if let Some(fname) = g.path.file_name().and_then(|n| n.to_str()) {
                by_filename.entry((sys.clone(), fname.to_ascii_lowercase())).or_default().push(g);
            }
            if let Some(stem) = g.path.file_stem().and_then(|n| n.to_str()) {
                by_stem.entry((sys, stem.to_ascii_lowercase())).or_default().push(g);
            }
        }

        if psp_dir.is_none() {
            if let Some(existing) = find_child_dir_ci(roms_root, "psp") {
                psp_dir = Some(existing);
            }
        }

        Self { by_filename, by_stem, psp_dir }
    }

    fn find_game(&self, systems: &[String], save_base: &str) -> Option<&'a ShelfGame> {
        let base_lower = save_base.to_ascii_lowercase();

        // 1. Exact filename match (e.g. `Pokemon Emerald.gba` from `Pokemon Emerald.gba.sav`).
        for sys in systems {
            if let Some(list) = self.by_filename.get(&(sys.clone(), base_lower.clone())) {
                if let Some(g) = list.first() {
                    return Some(g);
                }
            }
        }

        // 2. Exact stem match (e.g. `Pokemon Emerald` from `Pokemon Emerald.sav`).
        for sys in systems {
            if let Some(list) = self.by_stem.get(&(sys.clone(), base_lower.clone())) {
                if let Some(g) = list.first() {
                    return Some(g);
                }
            }
        }

        // 3. Double-extension fallback when the ROM is zipped or has a different extension
        //    (e.g. `Pokemon Emerald.gba.sav` matching `Pokemon Emerald.zip`).
        if let Some((inner_stem, inner_ext)) = base_lower.rsplit_once('.') {
            if ROM_EXTENSIONS.contains(&inner_ext) && !inner_stem.is_empty() {
                for sys in systems {
                    if let Some(list) = self.by_stem.get(&(sys.clone(), inner_stem.to_string())) {
                        if let Some(g) = list.first() {
                            return Some(g);
                        }
                    }
                }
            }
        }

        None
    }
}

/// Priority when two different source saves map to the same destination (higher wins).
fn source_priority(src_ext: &str, ds: bool) -> u8 {
    if ds {
        match src_ext {
            "sav" => 3,
            "srm" => 2,
            "dsv" => 1,
            _ => 0,
        }
    } else {
        match src_ext {
            "srm" => 3,
            "sav" => 2,
            "mcr" => 1,
            "rtc" => 3,
            _ => 0,
        }
    }
}

/// Determine the destination save path next to `game.path`, and an optional alternate existing
/// save path that also means the game already has a save (for DS `.dsv` when `.sav` exists).
fn target_for_save(game: &ShelfGame, src_ext: &str) -> Option<(PathBuf, Option<PathBuf>)> {
    let dir = game.path.parent()?;
    let stem = game.path.file_stem()?.to_str()?;
    let ds = is_ds_system(&game.system);

    match src_ext {
        "rtc" => Some((dir.join(format!("{stem}.rtc")), None)),
        "dsv" if ds => Some((dir.join(format!("{stem}.dsv")), Some(dir.join(format!("{stem}.sav"))))),
        "sav" | "srm" if ds => Some((dir.join(format!("{stem}.sav")), None)),
        "sav" | "srm" | "mcr" if !ds => Some((dir.join(format!("{stem}.srm")), None)),
        _ => None,
    }
}

fn same_dir(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (dir_id(a), dir_id(b)) {
        (Some(ia), Some(ib)) => ia == ib,
        _ => false,
    }
}

/// Scan separate save folders on the card and build a non-destructive copy plan.
pub fn scan(roms_root: &Path, card_root: Option<&Path>, games: &[ShelfGame]) -> ScanResult {
    let index = GameIndex::build(roms_root, games);
    let (save_roots, direct_psp_dirs) = discover_save_roots(roms_root, card_root);

    let mut visited_dirs: HashSet<(u64, u64)> = HashSet::new();
    let mut planned: BTreeMap<PathBuf, (u8, PlannedCopy)> = BTreeMap::new();
    let mut already_present_targets: HashSet<PathBuf> = HashSet::new();

    for root in &save_roots {
        walk_save_tree(root, 0, &index, &mut visited_dirs, &mut planned, &mut already_present_targets);
    }

    for psp_savedata in &direct_psp_dirs {
        collect_psp_savedata(psp_savedata, &index, &mut visited_dirs, &mut planned, &mut already_present_targets);
    }

    ScanResult {
        to_copy: planned.into_values().map(|(_, copy)| copy).collect(),
        already_present: already_present_targets.len(),
    }
}

fn walk_save_tree(
    dir: &Path,
    depth: usize,
    index: &GameIndex<'_>,
    visited_dirs: &mut HashSet<(u64, u64)>,
    planned: &mut BTreeMap<PathBuf, (u8, PlannedCopy)>,
    already_present: &mut HashSet<PathBuf>,
) {
    if depth > MAX_SAVE_ROOT_DEPTH || !is_real_dir(dir) {
        return;
    }
    if let Some(id) = dir_id(dir) {
        if !visited_dirs.insert(id) {
            return;
        }
    }

    let dir_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let parent_name = dir.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("");

    // Detect `.../PSP/SAVEDATA` anywhere inside a saves root.
    if dir_name.eq_ignore_ascii_case("savedata") && parent_name.eq_ignore_ascii_case("psp") {
        collect_psp_savedata_inner(dir, index, visited_dirs, planned, already_present);
        return;
    }

    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut files: Vec<PathBuf> = Vec::new();
    let mut subdirs: Vec<PathBuf> = Vec::new();

    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        if crate::library::computer_litter(name) || name.starts_with('.') {
            continue;
        }
        if ft.is_dir() {
            if SKIP_DIRS.iter().any(|s| name.eq_ignore_ascii_case(s)) {
                continue;
            }
            subdirs.push(path);
        } else if ft.is_file() {
            files.push(path);
        }
    }

    files.sort();
    subdirs.sort();

    // If this directory's name maps to one or more systems (and we are inside a saves root, depth >= 1),
    // match its save files against scanned games on the shelf.
    if depth >= 1 {
        let systems = systems_for_folder(dir_name);
        if !systems.is_empty() {
            for src in &files {
                match_save_file(src, &systems, index, planned, already_present);
            }
        }
    }

    for sub in subdirs {
        walk_save_tree(&sub, depth + 1, index, visited_dirs, planned, already_present);
    }
}

fn match_save_file(
    src: &Path,
    systems: &[String],
    index: &GameIndex<'_>,
    planned: &mut BTreeMap<PathBuf, (u8, PlannedCopy)>,
    already_present: &mut HashSet<PathBuf>,
) {
    // An empty or oversized file is no save: it must not take the place of a real save from another folder.
    if !fs::symlink_metadata(src).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink() && m.len() > 0 && m.len() <= MAX_SAVE_BYTES) {
        return;
    }
    let Some(ext) = src.extension().and_then(|e| e.to_str()) else { return };
    let ext_lower = ext.to_ascii_lowercase();
    if !matches!(ext_lower.as_str(), "sav" | "srm" | "rtc" | "dsv" | "mcr") {
        return;
    }
    let Some(save_base) = src.file_stem().and_then(|s| s.to_str()) else { return };
    let Some(game) = index.find_game(systems, save_base) else { return };
    let Some((dst, alt_existing)) = target_for_save(game, &ext_lower) else { return };

    // Invariant 4: never self-match files that already live beside the ROM.
    if let (Some(sp), Some(dp)) = (src.parent(), dst.parent()) {
        if same_dir(sp, dp) {
            return;
        }
    }

    // Invariant 1: never overwrite an existing save next to the ROM.
    let exists = fs::symlink_metadata(&dst).is_ok()
        || alt_existing.as_ref().is_some_and(|alt| fs::symlink_metadata(alt).is_ok());
    if exists {
        already_present.insert(dst);
        return;
    }

    let prio = source_priority(&ext_lower, is_ds_system(&game.system));
    let copy = PlannedCopy {
        src: src.to_path_buf(),
        dst: dst.clone(),
        system: game.system.clone(),
    };
    match planned.get(&dst) {
        Some((existing_prio, _)) if *existing_prio >= prio => {}
        _ => {
            planned.insert(dst, (prio, copy));
        }
    }
}

fn collect_psp_savedata(
    src_savedata: &Path,
    index: &GameIndex<'_>,
    visited_dirs: &mut HashSet<(u64, u64)>,
    planned: &mut BTreeMap<PathBuf, (u8, PlannedCopy)>,
    already_present: &mut HashSet<PathBuf>,
) {
    if !is_real_dir(src_savedata) {
        return;
    }
    if let Some(id) = dir_id(src_savedata) {
        if !visited_dirs.insert(id) {
            return;
        }
    }
    collect_psp_savedata_inner(src_savedata, index, visited_dirs, planned, already_present);
}

fn collect_psp_savedata_inner(
    src_savedata: &Path,
    index: &GameIndex<'_>,
    visited_dirs: &mut HashSet<(u64, u64)>,
    planned: &mut BTreeMap<PathBuf, (u8, PlannedCopy)>,
    already_present: &mut HashSet<PathBuf>,
) {
    let Some(psp_dir) = &index.psp_dir else { return };
    let dst_savedata = psp_dir.join("PSP").join("SAVEDATA");

    // Invariant 4: never self-match when the source SAVEDATA IS the destination SAVEDATA.
    if same_dir(src_savedata, &dst_savedata) {
        return;
    }

    walk_psp_files(src_savedata, src_savedata, &dst_savedata, 0, visited_dirs, planned, already_present);
}

fn walk_psp_files(
    root: &Path,
    current: &Path,
    dst_root: &Path,
    depth: usize,
    visited_dirs: &mut HashSet<(u64, u64)>,
    planned: &mut BTreeMap<PathBuf, (u8, PlannedCopy)>,
    already_present: &mut HashSet<PathBuf>,
) {
    if depth > MAX_PSP_DEPTH || !is_real_dir(current) {
        return;
    }
    if depth > 0 {
        if let Some(id) = dir_id(current) {
            if !visited_dirs.insert(id) {
                return;
            }
        }
    }

    let Ok(entries) = fs::read_dir(current) else { return };
    let mut paths: Vec<(bool, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        if crate::library::computer_litter(name) || name.starts_with('.') {
            continue;
        }
        if ft.is_dir() {
            paths.push((true, path));
        } else if ft.is_file() {
            paths.push((false, path));
        }
    }
    paths.sort_by(|a, b| a.1.cmp(&b.1));

    for (is_dir, path) in paths {
        if is_dir {
            walk_psp_files(root, &path, dst_root, depth + 1, visited_dirs, planned, already_present);
            continue;
        }
        // Only copy files inside a game save ID folder (depth >= 1 under SAVEDATA).
        if depth < 1 {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else { continue };
        // Invariant 3: strictly normal relative path components, no traversal.
        if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
            continue;
        }
        let dst = dst_root.join(rel);
        if fs::symlink_metadata(&dst).is_ok() {
            already_present.insert(dst);
            continue;
        }
        planned.entry(dst.clone()).or_insert_with(|| {
            (
                3,
                PlannedCopy {
                    src: path,
                    dst,
                    system: "psp".to_string(),
                },
            )
        });
    }
}

/// Apply a copy plan safely: strictly copy (never move/delete originals), atomic temp+rename in the
/// destination directory, and never overwrite any existing file.
pub fn apply(plan: &ScanResult) -> ImportReport {
    let mut report = ImportReport {
        copied: 0,
        already_present: plan.already_present,
        failed: 0,
    };

    for item in &plan.to_copy {
        // Re-check source is still a regular non-symlink file of a believable save size.
        if !is_real_file(&item.src) {
            report.failed += 1;
            continue;
        }
        // Cheap early skip; the publish step below is what really guarantees no overwrite.
        if fs::symlink_metadata(&item.dst).is_ok() {
            report.already_present += 1;
            continue;
        }
        let Some(dst_dir) = item.dst.parent() else {
            report.failed += 1;
            continue;
        };
        if fs::create_dir_all(dst_dir).is_err() {
            report.failed += 1;
            continue;
        }
        match copy_file_atomic(&item.src, dst_dir, &item.dst) {
            Ok(CopyOutcome::Copied) => report.copied += 1,
            Ok(CopyOutcome::AlreadyPresent) => report.already_present += 1,
            Err(_) => report.failed += 1,
        }
    }

    report
}

enum CopyOutcome {
    Copied,
    AlreadyPresent,
}

/// The largest save file the importer copies. Battery saves, memory cards and PSP save folders stay far below; anything
/// larger on a card is not a save this importer understands.
const MAX_SAVE_BYTES: u64 = 64 << 20;

#[cfg(test)]
thread_local! {
    /// Tests: runs once after the copy is on the card and before it is published, the moment another writer could put
    /// a save at the destination.
    static BEFORE_PUBLISH: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

/// Copies `src` to `dst` without ever replacing what is at `dst`, even when another writer creates it at the same moment:
/// the copy goes to a temporary file made exclusively in `dst_dir` (no symlink followed), is synced, and is published
/// with one no-replace rename. A save that arrived meanwhile, under any spelling the card's file system treats as the
/// same name, wins and the copy is dropped.
fn copy_file_atomic(src: &Path, dst_dir: &Path, dst: &Path) -> io::Result<CopyOutcome> {
    use std::os::unix::fs::OpenOptionsExt;
    static SEQ: AtomicU64 = AtomicU64::new(0);

    let mut reader = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(src)?;
    let len = reader.metadata()?.len();
    if !reader.metadata()?.is_file() || len == 0 || len > MAX_SAVE_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "not a save file"));
    }
    let (tmp, mut writer) = {
        let mut made = None;
        for _ in 0..16 {
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp = dst_dir.join(format!(".pocket-import-{}-{seq}.tmp", std::process::id()));
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(&tmp)
            {
                Ok(f) => {
                    made = Some((tmp, f));
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        made.ok_or_else(|| io::Error::from(io::ErrorKind::AlreadyExists))?
    };
    let published = (|| {
        let copied = io::copy(&mut io::Read::take(&mut reader, MAX_SAVE_BYTES + 1), &mut writer)?;
        if copied != len {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "save changed while it was copied"));
        }
        writer.sync_all()?;
        drop(writer);
        #[cfg(test)]
        if let Some(hook) = BEFORE_PUBLISH.with(|h| h.borrow_mut().take()) {
            hook();
        }
        crate::fsutil::rename_no_replace(&tmp, dst)
    })();
    match published {
        Ok(()) => {
            crate::fsutil::sync_dir(dst_dir);
            Ok(CopyOutcome::Copied)
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            if e.kind() == io::ErrorKind::AlreadyExists {
                Ok(CopyOutcome::AlreadyPresent)
            } else {
                Err(e)
            }
        }
    }
}

/// Convenience entry point: scan the card and copy all missing saves.
pub fn import_from_card(roms_root: &Path, card_root: Option<&Path>, games: &[ShelfGame]) -> ImportReport {
    let plan = scan(roms_root, card_root, games);
    apply(&plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    struct TempCard {
        root: TestDir,
    }

    impl TempCard {
        fn new(label: &str) -> Self {
            Self { root: TestDir::new(&format!("card-save-import-{label}")) }
        }

        fn put(&self, rel: &str, bytes: &[u8]) -> PathBuf {
            let path = self.root.join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&path, bytes).unwrap();
            path
        }

        fn roms(&self) -> PathBuf {
            self.root.join("roms")
        }
    }

    #[test]
    fn gba_double_extension_sav_copies_to_srm_and_keeps_original() {
        let card = TempCard::new("gba");
        let rom = card.put("roms/gba/Pokemon Emerald.gba", b"rom");
        let orig = card.put("saves/gba/Pokemon Emerald.gba.sav", b"emerald-save-bytes");

        let games = vec![ShelfGame { system: "gba".into(), path: rom }];
        let report = import_from_card(&card.roms(), Some(&card.root), &games);

        assert_eq!(report, ImportReport { copied: 1, already_present: 0, failed: 0 });
        assert_eq!(fs::read(card.root.join("roms/gba/Pokemon Emerald.srm")).unwrap(), b"emerald-save-bytes");
        assert_eq!(fs::read(&orig).unwrap(), b"emerald-save-bytes", "original must stay untouched");
        assert_eq!(report.message(), "Copied 1 save. Originals stayed untouched.");
    }

    #[test]
    fn gbc_capitalized_saves_copies_sav_and_rtc() {
        let card = TempCard::new("gbc");
        let rom = card.put("roms/gbc/Pokemon Crystal.gbc", b"rom");
        let orig_sav = card.put("Saves/GBC/Pokemon Crystal.sav", b"crystal-sav");
        let orig_rtc = card.put("Saves/GBC/Pokemon Crystal.rtc", b"crystal-rtc");

        let games = vec![ShelfGame { system: "gbc".into(), path: rom }];
        let report = import_from_card(&card.roms(), Some(&card.root), &games);

        assert_eq!(report, ImportReport { copied: 2, already_present: 0, failed: 0 });
        assert_eq!(fs::read(card.root.join("roms/gbc/Pokemon Crystal.srm")).unwrap(), b"crystal-sav");
        assert_eq!(fs::read(card.root.join("roms/gbc/Pokemon Crystal.rtc")).unwrap(), b"crystal-rtc");
        assert_eq!(fs::read(&orig_sav).unwrap(), b"crystal-sav");
        assert_eq!(fs::read(&orig_rtc).unwrap(), b"crystal-rtc");
        assert_eq!(report.message(), "Copied 2 saves. Originals stayed untouched.");
    }

    #[test]
    fn nds_double_extension_sav_and_dsv_copy_to_ds_targets() {
        let card = TempCard::new("nds");
        let rom1 = card.put("roms/nds/Mario Kart DS.nds", b"rom1");
        let rom2 = card.put("roms/nds/New Super Mario Bros.nds", b"rom2");
        let orig1 = card.put("saves/nds/Mario Kart DS.nds.sav", b"mkds-save");
        let orig2 = card.put("Saves/DS/New Super Mario Bros.dsv", b"nsmb-dsv");

        let games = vec![
            ShelfGame { system: "nds".into(), path: rom1 },
            ShelfGame { system: "nds".into(), path: rom2 },
        ];
        let report = import_from_card(&card.roms(), Some(&card.root), &games);

        assert_eq!(report, ImportReport { copied: 2, already_present: 0, failed: 0 });
        assert_eq!(fs::read(card.root.join("roms/nds/Mario Kart DS.sav")).unwrap(), b"mkds-save");
        assert_eq!(fs::read(card.root.join("roms/nds/New Super Mario Bros.dsv")).unwrap(), b"nsmb-dsv");
        assert_eq!(fs::read(&orig1).unwrap(), b"mkds-save");
        assert_eq!(fs::read(&orig2).unwrap(), b"nsmb-dsv");
    }

    #[test]
    fn psp_savedata_copies_only_missing_files_and_keeps_existing() {
        let card = TempCard::new("psp");
        let rom = card.put("roms/psp/Persona 3 Portable.cso", b"rom");
        let orig_param = card.put("saves/psp/PSP/SAVEDATA/ULUS10041/PARAM.SFO", b"sfo-data");
        let orig_bin = card.put("saves/psp/PSP/SAVEDATA/ULUS10041/DATA.BIN", b"new-data-bin");
        // Pre-existing DATA.BIN must never be overwritten!
        let existing_bin = card.put("roms/psp/PSP/SAVEDATA/ULUS10041/DATA.BIN", b"existing-player-save");

        let games = vec![ShelfGame { system: "psp".into(), path: rom }];
        let report = import_from_card(&card.roms(), Some(&card.root), &games);

        assert_eq!(report, ImportReport { copied: 1, already_present: 1, failed: 0 });
        assert_eq!(fs::read(card.root.join("roms/psp/PSP/SAVEDATA/ULUS10041/PARAM.SFO")).unwrap(), b"sfo-data");
        assert_eq!(fs::read(&existing_bin).unwrap(), b"existing-player-save", "existing PSP file must never be overwritten");
        assert_eq!(fs::read(&orig_param).unwrap(), b"sfo-data");
        assert_eq!(fs::read(&orig_bin).unwrap(), b"new-data-bin");
    }

    #[test]
    fn existing_save_beside_rom_is_never_overwritten() {
        let card = TempCard::new("no-overwrite");
        let rom = card.put("roms/gba/Metroid Fusion.gba", b"rom");
        let existing = card.put("roms/gba/Metroid Fusion.srm", b"MY-PRECIOUS-SAVE-DO-NOT-TOUCH");
        let external = card.put("saves/gba/Metroid Fusion.sav", b"older-card-save");

        let games = vec![ShelfGame { system: "gba".into(), path: rom }];
        let report = import_from_card(&card.roms(), Some(&card.root), &games);

        assert_eq!(report, ImportReport { copied: 0, already_present: 1, failed: 0 });
        assert_eq!(fs::read(&existing).unwrap(), b"MY-PRECIOUS-SAVE-DO-NOT-TOUCH");
        assert_eq!(fs::read(&external).unwrap(), b"older-card-save");
        assert_eq!(report.message(), "All card saves are already next to your games.");
    }

    #[test]
    fn nested_profile_core_folder_and_regional_aliases_match() {
        let card = TempCard::new("nested-core");
        let gba_rom = card.put("roms/gba/Minish Cap.gba", b"rom");
        let md_rom = card.put("roms/megadrive/Sonic 2.md", b"rom");
        let psx_rom = card.put("roms/psx/Symphony of the Night.chd", b"rom");

        card.put("Saves/CurrentProfile/saves/mGBA/Minish Cap.srm", b"minish");
        card.put("saves/genesis/Sonic 2.sav", b"sonic");
        card.put("saves/PS1/Symphony of the Night.mcr", b"alucard");

        let games = vec![
            ShelfGame { system: "gba".into(), path: gba_rom },
            ShelfGame { system: "megadrive".into(), path: md_rom },
            ShelfGame { system: "psx".into(), path: psx_rom },
        ];
        let report = import_from_card(&card.roms(), Some(&card.root), &games);

        assert_eq!(report, ImportReport { copied: 3, already_present: 0, failed: 0 });
        assert_eq!(fs::read(card.root.join("roms/gba/Minish Cap.srm")).unwrap(), b"minish");
        assert_eq!(fs::read(card.root.join("roms/megadrive/Sonic 2.srm")).unwrap(), b"sonic");
        assert_eq!(fs::read(card.root.join("roms/psx/Symphony of the Night.srm")).unwrap(), b"alucard");
    }

    #[test]
    fn self_match_is_ignored_and_empty_card_reports_none() {
        let card = TempCard::new("self-match");
        let rom = card.put("roms/gba/Advance Wars.gba", b"rom");
        card.put("roms/gba/Advance Wars.srm", b"already-here");

        let games = vec![ShelfGame { system: "gba".into(), path: rom }];
        let plan = scan(&card.roms(), Some(&card.root), &games);
        assert!(plan.to_copy.is_empty());
        assert_eq!(plan.already_present, 0);

        let report = apply(&plan);
        assert_eq!(report.message(), "No extra saves found on the card.");
    }

    #[test]
    fn save_made_while_the_copy_runs_is_never_replaced() {
        let card = TempCard::new("race");
        let rom = card.put("roms/gba/Minish Cap.gba", b"rom");
        card.put("saves/gba/Minish Cap.sav", b"older-card-save");
        let dst = card.root.join("roms/gba/Minish Cap.srm");

        let games = vec![ShelfGame { system: "gba".into(), path: rom }];
        let plan = scan(&card.roms(), Some(&card.root), &games);
        assert_eq!(plan.to_copy.len(), 1);
        // The player saves in game (or a sync writes the save) after the copy is made and before it is published.
        let racing = dst.clone();
        BEFORE_PUBLISH.with(|h| *h.borrow_mut() = Some(Box::new(move || fs::write(&racing, b"FRESH-IN-GAME-SAVE").unwrap())));
        let report = apply(&plan);

        assert_eq!(report, ImportReport { copied: 0, already_present: 1, failed: 0 });
        assert_eq!(fs::read(&dst).unwrap(), b"FRESH-IN-GAME-SAVE", "the newer save must survive the import");
        let litter: Vec<_> = fs::read_dir(card.root.join("roms/gba")).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().ends_with(".tmp")).collect();
        assert!(litter.is_empty(), "no temporary copy may stay behind: {litter:?}");
    }

    #[test]
    fn empty_save_file_never_takes_the_place_of_a_real_one() {
        let card = TempCard::new("empty");
        let rom = card.put("roms/gba/Advance Wars.gba", b"rom");
        // `.srm` outranks `.sav`, but this one is an interrupted copy with no bytes.
        card.put("saves/gba/Advance Wars.srm", b"");
        card.put("Saves/GBA/Advance Wars.sav", b"real-campaign");

        let games = vec![ShelfGame { system: "gba".into(), path: rom }];
        let report = import_from_card(&card.roms(), Some(&card.root), &games);

        assert_eq!(report, ImportReport { copied: 1, already_present: 0, failed: 0 });
        assert_eq!(fs::read(card.root.join("roms/gba/Advance Wars.srm")).unwrap(), b"real-campaign");
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_and_directory_loops_are_never_followed() {
        use std::os::unix::fs::symlink;

        let card = TempCard::new("symlink");
        let outside = TempCard::new("outside");
        let secret = outside.put("secret.sav", b"secret-outside-data");
        let rom = card.put("roms/gba/Golden Sun.gba", b"rom");
        fs::create_dir_all(card.root.join("saves/gba")).unwrap();

        // File symlink pointing outside the card.
        symlink(&secret, card.root.join("saves/gba/Golden Sun.sav")).unwrap();
        // Directory symlink loop back to saves root.
        symlink(card.root.join("saves"), card.root.join("saves/loop")).unwrap();
        // Directory symlink to outside directory.
        symlink(&outside.root, card.root.join("saves/escape")).unwrap();

        let games = vec![ShelfGame { system: "gba".into(), path: rom }];
        let report = import_from_card(&card.roms(), Some(&card.root), &games);

        assert_eq!(report, ImportReport { copied: 0, already_present: 0, failed: 0 });
        assert!(!card.root.join("roms/gba/Golden Sun.srm").exists(), "symlinked file must never be copied");
    }
}
