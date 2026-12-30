//! Zero-risk Android battery-save importer (All-Files & SAF -> app-private + `pocket-ui/` mirror).
//!
//! On Android, pocket-ui's built-in player keeps live battery saves inside app-private storage
//! (`<app_files>/saves/<game_key>/<stem>.<ext>`) and mirrors them atomically to visible
//! `pocket-ui/` via [`crate::android_save_mirror`]. Players switching from existing ROM/save
//! folders (`ROMs/<sys>/*.srm`, `saves/<sys>/`, `RetroArch/saves/<core>/`, or SAF-picked folders)
//! need their battery saves brought into `<app_files>/saves/<game_key>/` and mirrored safely.
//!
//! Hard safety invariants:
//! 1. Original files on shared storage, SD cards, or SAF trees are strictly read-only and never
//!    moved, modified, or deleted.
//! 2. Existing app-private saves are NEVER overwritten (`RENAME_NOREPLACE` + sibling checks).
//! 3. Mirror priority: when an existing `pocket-ui/mirror.json` already holds saves for a game,
//!    the `pocket-ui` mirror wins and older external saves are never imported over it.
//! 4. `SRAM + RTC` pairs are published atomically together (or neither is published).
//! 5. Every local directory walk uses `DirFd` with `O_NOFOLLOW` (symlinks are skipped).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::android_handheld::picked;
use crate::android_save_mirror::{self, MANIFEST as MIRROR_MANIFEST};
use crate::card_save_import::{
    self, copy_save_pair_in_dir, copy_single_file_in_dir, is_ds_system, sibling_save_names,
    source_priority, FileCopyOutcome, GameIndex, MatchResult, PairCopyOutcome, ShelfGame,
    MAX_SAVE_BYTES, SKIP_DIRS,
};
use crate::fsutil::dirfd::{sync_dirs_checked, DirFd, EntryKind, PublishNoReplace};
use crate::save_transfer::Known;

const BATTERY_EXTS: &[&str] = &["srm", "sav", "rtc", "dsv", "mcr"];
const MAX_SCAN_DEPTH: usize = 4;

/// A shelf game on Android with its resolved player `game_key`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AndroidGame {
    pub system: String,
    pub path: PathBuf,
    pub game_key: String,
    pub saf_tree: Option<String>,
    pub saf_relative: Option<String>,
}

impl AndroidGame {
    pub fn shelf_game(&self) -> ShelfGame {
        ShelfGame {
            system: self.system.clone(),
            path: self.path.clone(),
        }
    }

    pub fn stem(&self) -> Option<&str> {
        self.path.file_stem().and_then(|s| s.to_str())
    }
}

/// Destination layout for Android battery-save import.
#[derive(Clone, Debug)]
pub struct AndroidSaveTarget {
    /// App-private files directory (`getFilesDir()`): live saves go in `<app_files>/saves/<key>/`.
    pub app_files: PathBuf,
    /// Handheld view data directory (`<app_files>/handheld/`).
    pub view_data: PathBuf,
    /// Optional visible `pocket-ui/` mirror directory.
    pub mirror_dir: Option<PathBuf>,
    /// Storage / ROM roots to inspect under All-Files access.
    pub scan_roots: Vec<PathBuf>,
}

/// One planned non-destructive Android battery-save file copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedAndroidSave {
    pub system: String,
    pub game_key: String,
    pub src_root: PathBuf,
    pub src_rel: PathBuf,
    pub dst_rel_name: String,
    pub bytes: u64,
    pub saf_tree: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AndroidSaveUnit {
    Single {
        save: PlannedAndroidSave,
        siblings: Vec<String>,
    },
    Pair {
        sram: PlannedAndroidSave,
        rtc: PlannedAndroidSave,
        stem: String,
        siblings: Vec<String>,
    },
}

/// Read-only scan result for Android battery saves.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AndroidScanResult {
    pub to_copy: Vec<PlannedAndroidSave>,
    pub already_present: usize,
    pub mirror_priority_kept: usize,
    pub ambiguous: usize,
    pub(crate) units: Vec<AndroidSaveUnit>,
}

/// Outcome of executing an [`AndroidScanResult`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AndroidImportReport {
    pub copied: usize,
    pub already_present: usize,
    pub mirror_priority_kept: usize,
    pub failed: usize,
    pub mirrored: bool,
    /// The player stopped it: what is counted here is whole, the rest was left out.
    pub stopped: bool,
}

impl AndroidImportReport {
    pub fn message(&self) -> String {
        if self.copied == 1 {
            "Imported 1 save safely. Originals stayed untouched.".to_string()
        } else if self.copied > 1 {
            format!("Imported {} saves safely. Originals stayed untouched.", self.copied)
        } else if self.failed > 0 {
            "Could not import saves. Check free space and storage access.".to_string()
        } else if self.mirror_priority_kept > 0 {
            "Your existing pocket-ui saves stayed untouched.".to_string()
        } else if self.already_present > 0 {
            "All found saves are already in pocket-ui.".to_string()
        } else {
            "No extra battery saves found.".to_string()
        }
    }
}

/// Complete Android battery-save migration payload carried from background scan to apply
/// (used by both first-start `Step::Migrate` and Settings › Import existing library).
#[derive(Clone, Debug)]
pub struct AndroidMigrationPlan {
    pub scan: AndroidScanResult,
    pub target: AndroidSaveTarget,
    pub games: Vec<AndroidGame>,
}

/// Resolves shelf games into [`AndroidGame`] entries with exact player `game_key`s and SAF tree
/// coordinates from `picked.json`.
pub fn build_android_games(
    view_data: &Path,
    app_files: &Path,
    shelf_games: &[ShelfGame],
) -> Vec<AndroidGame> {
    let picked_index = picked::Index::load(view_data);
    let gambatte = fs::read_to_string(app_files.join("launcher.json"))
        .ok()
        .is_some_and(|j| crate::play_route::gambatte_from_json(&j));
    let mut games = Vec::new();
    for g in shelf_games {
        let own_sys = g.system.as_str();
        let picked_doc = picked::document(view_data, &picked_index, &g.path);
        let (key, saf_tree, saf_rel) = if let Some((_, rel, _, doc_id)) = picked_doc {
            let k = crate::android_handheld::document_key(&doc_id, own_sys, gambatte);
            let tree = picked_index
                .folders
                .iter()
                .find(|f| f.documents && f.files.values().any(|d| d.id == doc_id))
                .map(|f| f.tree.clone());
            (Some(k), tree, Some(rel))
        } else {
            (
                crate::android_handheld::game_key(&g.path, own_sys, gambatte),
                None,
                None,
            )
        };
        if let Some(game_key) = key {
            games.push(AndroidGame {
                system: own_sys.to_string(),
                path: g.path.clone(),
                game_key,
                saf_tree,
                saf_relative: saf_rel,
            });
        }
    }
    games
}

/// One battery save entry discovered inside a SAF-picked folder tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SafSaveEntry {
    pub tree_uri: String,
    pub relative_path: String,
    pub bytes: u64,
}

/// Abstraction over Java `SaveCopy.readPickedSave(...)` so host tests can verify SAF imports.
pub trait SafSaveReader: Send + Sync {
    /// Reads the SAF document at `(tree_uri, relative_path)` up to `max_bytes`.
    fn read_bytes(&self, tree_uri: &str, relative_path: &str, max_bytes: u64) -> io::Result<Vec<u8>>;
}

/// Extracts SAF battery-save entries from a `PocketBase.scanLibrary` document listing.
pub fn saf_entries_from_documents(
    tree_uri: &str,
    docs: &[crate::document_library::Document],
) -> Vec<SafSaveEntry> {
    let mut out = Vec::new();
    for d in docs {
        if d.size == 0 {
            continue;
        }
        let norm = d.relative.replace('\\', "/");
        let p = Path::new(&norm);
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else { continue };
        let Some((_, ext_raw)) = fname.rsplit_once('.') else { continue };
        let ext = ext_raw.to_ascii_lowercase();
        if !BATTERY_EXTS.contains(&ext.as_str()) {
            continue;
        }
        if p.components().any(|c| {
            c.as_os_str()
                .to_str()
                .is_some_and(|s| SKIP_DIRS.contains(&s.to_ascii_lowercase().as_str()))
        }) {
            continue;
        }
        let bytes = if d.size > 0 { d.size as u64 } else { 1 };
        if bytes > MAX_SAVE_BYTES {
            continue;
        }
        out.push(SafSaveEntry {
            tree_uri: tree_uri.to_string(),
            relative_path: norm,
            bytes,
        });
    }
    out
}

/// Extracts cached SAF battery-save entries from `picked.json`.
pub fn saf_entries_from_picked(index: &picked::Index) -> Vec<SafSaveEntry> {
    let mut out = Vec::new();
    for folder in index.folders.iter().filter(|f| f.documents) {
        for sv in &folder.saves {
            if sv.size == 0 {
                continue;
            }
            let bytes = if sv.size > 0 { sv.size as u64 } else { 1 };
            if bytes > MAX_SAVE_BYTES {
                continue;
            }
            out.push(SafSaveEntry {
                tree_uri: folder.tree.clone(),
                relative_path: sv.relative.clone(),
                bytes,
            });
        }
    }
    out
}

/// Discovers SAF battery-save documents across all document-mode picked folders.
/// On Android, queries `PocketBase.scanLibrary` live per picked tree and falls back to the
/// cached listing in `picked.json` if a tree is temporarily unreachable.
pub fn discover_saf_entries(view_data: &Path) -> Vec<SafSaveEntry> {
    let index = picked::Index::load(view_data);
    #[cfg(target_os = "android")]
    {
        let mut out = Vec::new();
        for folder in index.folders.iter().filter(|f| f.documents) {
            let live = crate::platform::android::strings("scanLibrary", &[&folder.tree])
                .ok()
                .and_then(|json| serde_json::from_str::<Vec<crate::document_library::Document>>(&json).ok())
                .map(|docs| saf_entries_from_documents(&folder.tree, &docs));
            if let Some(entries) = live {
                out.extend(entries);
            } else {
                for sv in &folder.saves {
                    if sv.size == 0 {
                        continue;
                    }
                    let bytes = if sv.size > 0 { sv.size as u64 } else { 1 };
                    if bytes <= MAX_SAVE_BYTES {
                        out.push(SafSaveEntry {
                            tree_uri: folder.tree.clone(),
                            relative_path: sv.relative.clone(),
                            bytes,
                        });
                    }
                }
            }
        }
        out
    }
    #[cfg(not(target_os = "android"))]
    {
        saf_entries_from_picked(&index)
    }
}

/// Production JNI reader backed by `PocketBase.readPickedSave` -> `SaveCopy.readPickedSave`.
pub struct JniSafSaveReader {
    stage_dir: PathBuf,
}

impl JniSafSaveReader {
    pub fn new(app_files: &Path) -> Self {
        Self {
            stage_dir: app_files.join("saves").join(".saf-stage"),
        }
    }
}

/// Executes the exact `SaveCopy.readPickedSave` staging protocol: reserves a fresh non-existent
/// staging path under `stage_dir`, invokes `bridge(tree_uri, relative_path, local_path, max_bytes)`,
/// parses the status string, reads back bounded bytes via `DirFd` (`O_NOFOLLOW`), and always removes
/// the temporary staging file.
pub fn read_via_bridge(
    stage_dir: &Path,
    tree_uri: &str,
    relative_path: &str,
    max_bytes: u64,
    bridge: impl FnOnce(&str, &str, &str, u64) -> Result<String, String>,
) -> io::Result<Vec<u8>> {
    static STAGE_SEQ: AtomicU64 = AtomicU64::new(0);
    fs::create_dir_all(stage_dir)?;
    let dir_fd = DirFd::open_root_allow_mount(stage_dir)?;
    let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    let fname = format!("saf-{}-{seq}.bin", std::process::id());
    let local_path = stage_dir.join(&fname);
    let local_str = local_path
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid staging path"))?;

    struct Cleanup<'a> {
        dir: &'a DirFd,
        name: &'a str,
    }
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            let _ = self.dir.unlink_file(OsStr::new(self.name));
        }
    }
    let _cleanup = Cleanup {
        dir: &dir_fd,
        name: &fname,
    };

    let resp = bridge(tree_uri, relative_path, local_str, max_bytes)
        .map_err(|e| io::Error::other(format!("SAF read bridge failed: {e}")))?;
    match resp.as_str() {
        "ok" => {
            let bytes = dir_fd.read_file_bounded(OsStr::new(&fname), max_bytes)?;
            if bytes.is_empty() {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "empty SAF save"));
            }
            Ok(bytes)
        }
        "gone" => Err(io::Error::new(io::ErrorKind::NotFound, "SAF save not found")),
        "no-access" => Err(io::Error::new(io::ErrorKind::PermissionDenied, "SAF permission lost")),
        "too-large" => Err(io::Error::new(io::ErrorKind::InvalidData, "SAF save too large")),
        "kept" => Err(io::Error::new(io::ErrorKind::AlreadyExists, "staging target already existed")),
        other => Err(io::Error::other(format!("SAF read failed: {other}"))),
    }
}

impl SafSaveReader for JniSafSaveReader {
    fn read_bytes(&self, tree_uri: &str, relative_path: &str, max_bytes: u64) -> io::Result<Vec<u8>> {
        #[cfg(target_os = "android")]
        {
            read_via_bridge(&self.stage_dir, tree_uri, relative_path, max_bytes, |tree, rel, local, limit| {
                let limit_str = limit.to_string();
                crate::platform::android::strings("readPickedSave", &[tree, rel, local, &limit_str])
            })
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = (tree_uri, relative_path, max_bytes, &self.stage_dir);
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Android JNI SAF reader is unavailable on this platform",
            ))
        }
    }
}

/// Destination save filename in `<app_files>/saves/<game_key>/` for a source save extension.
fn dst_save_name(game: &AndroidGame, src_ext: &str) -> Option<String> {
    let stem = game.stem()?;
    let ds = is_ds_system(&game.system);
    match src_ext {
        "rtc" => Some(format!("{stem}.rtc")),
        "dsv" if ds => Some(format!("{stem}.dsv")),
        "sav" | "srm" if ds => Some(format!("{stem}.sav")),
        "sav" | "srm" | "mcr" if !ds => Some(format!("{stem}.srm")),
        _ => None,
    }
}

/// Reads the set of `game_key`s that already have battery saves in an existing `pocket-ui/mirror.json`
/// so mirror restore ALWAYS takes priority over older foreign saves.
pub fn mirror_protected_keys(mirror_dir: Option<&Path>) -> HashSet<String> {
    let mut keys = HashSet::new();
    let Some(dir) = mirror_dir else { return keys };
    let Ok(fd) = DirFd::open_root_allow_mount(dir) else { return keys };
    if let Ok((mut f, id)) = fd.open_file_read(OsStr::new(MIRROR_MANIFEST)) {
        if id.size > 0 && id.size <= (16 << 20) {
            let mut text = String::new();
            if io::Read::take(&mut f, 16 << 20)
                .read_to_string(&mut text)
                .is_ok()
            {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                    // Check `files` map ("saves/<key>/..." or "games/<key>/saves/...") or `games` map.
                    if let Some(files) = val.get("files").and_then(|v| v.as_object()) {
                        for rel in files.keys() {
                            if let Some(key) = extract_mirror_save_key(rel) {
                                keys.insert(key);
                            }
                        }
                    }
                    if let Some(games) = val.get("games").and_then(|v| v.as_object()) {
                        for (k, v) in games {
                            let has_saves = v
                                .get("saves")
                                .and_then(|s| s.as_object())
                                .is_some_and(|m| !m.is_empty())
                                || v
                                    .get("saves")
                                    .and_then(|s| s.as_array())
                                    .is_some_and(|a| !a.is_empty());
                            if has_saves {
                                keys.insert(k.clone());
                            }
                        }
                    }
                }
            }
        }
    }
    // Also inspect visible `<mirror_dir>/saves/<key>/` directory directly (read-only O_NOFOLLOW)
    // in case a mirror folder exists alongside `mirror.json`.
    if let Ok(saves_fd) = fd.open_subdir(OsStr::new("saves")) {
        if let Ok(entries) = saves_fd.read_entries() {
            for e in entries {
                if e.kind == EntryKind::Dir {
                    if let Some(key) = e.name.to_str() {
                        if let Ok(kfd) = saves_fd.open_subdir(&e.name) {
                            if kfd
                                .read_entries()
                                .ok()
                                .is_some_and(|es| es.iter().any(|fe| fe.kind == EntryKind::File && fe.size > 0))
                            {
                                keys.insert(key.to_string());
                            }
                        }
                    }
                }
            }
        }
    }
    keys
}

fn extract_mirror_save_key(rel: &str) -> Option<String> {
    let norm = rel.replace('\\', "/");
    let parts: Vec<&str> = norm.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() >= 3 && parts[0].eq_ignore_ascii_case("saves") {
        return Some(parts[1].to_string());
    }
    if parts.len() >= 4 && parts[0].eq_ignore_ascii_case("games") && parts[2].eq_ignore_ascii_case("saves") {
        return Some(parts[1].to_string());
    }
    None
}

/// Checks if `<app_files>/saves/<game_key>/` already holds any sibling save for `game`.
fn app_save_exists(app_files: &Path, game: &AndroidGame) -> bool {
    let Ok(root_fd) = DirFd::open_root_allow_mount(app_files) else { return false };
    let Ok(saves_fd) = root_fd.open_subdir(OsStr::new("saves")) else { return false };
    let Ok(game_fd) = saves_fd.open_subdir(OsStr::new(&game.game_key)) else { return false };
    let siblings = sibling_save_names(&game.shelf_game());
    siblings.iter().any(|sib| {
        game_fd
            .find_entry_ci(OsStr::new(sib))
            .ok()
            .flatten()
            .is_some()
    })
}

struct CandidateBucket {
    game_idx: usize,
    sram: Option<(u8, PlannedAndroidSave)>,
    rtc: Option<(u8, PlannedAndroidSave)>,
}

/// Read-only All-Files scan across ROM directories and separate save folders (`saves/`, `Saves/`,
/// `RetroArch/saves/`, `SaveFile/`).
pub fn scan(target: &AndroidSaveTarget, games: &[AndroidGame]) -> AndroidScanResult {
    let mut result = AndroidScanResult::default();
    if games.is_empty() {
        return result;
    }

    let shelf_games: Vec<ShelfGame> = games.iter().map(AndroidGame::shelf_game).collect();
    let roms_anchor = target
        .scan_roots
        .first()
        .cloned()
        .unwrap_or_else(|| PathBuf::from("/storage/emulated/0"));
    let index = GameIndex::build(&roms_anchor, &shelf_games);
    let path_to_idx: HashMap<&Path, usize> = games
        .iter()
        .enumerate()
        .map(|(i, g)| (g.path.as_path(), i))
        .collect();
    let mirror_keys = mirror_protected_keys(target.mirror_dir.as_deref());

    let mut buckets: BTreeMap<usize, CandidateBucket> = BTreeMap::new();
    let mut visited_files: HashSet<(u64, u64)> = HashSet::new();

    // Helper to record a discovered battery save candidate for `game_idx`.
    let mut record = |game_idx: usize,
                      src_root: &Path,
                      src_rel: PathBuf,
                      ext: &str,
                      bytes: u64,
                      prefer_bonus: u8| {
        let game = &games[game_idx];
        let Some(dst_name) = dst_save_name(game, ext) else { return };
        let ds = is_ds_system(&game.system);
        let prio = source_priority(ext, ds).saturating_add(prefer_bonus);
        let item = PlannedAndroidSave {
            system: game.system.clone(),
            game_key: game.game_key.clone(),
            src_root: src_root.to_path_buf(),
            src_rel,
            dst_rel_name: dst_name,
            bytes,
            saf_tree: None,
        };
        let bucket = buckets.entry(game_idx).or_insert_with(|| CandidateBucket {
            game_idx,
            sram: None,
            rtc: None,
        });
        if ext == "rtc" {
            if bucket.rtc.as_ref().is_none_or(|(p, _)| prio > *p) {
                bucket.rtc = Some((prio, item));
            }
        } else if bucket.sram.as_ref().is_none_or(|(p, _)| prio > *p) {
            bucket.sram = Some((prio, item));
        }
    };

    // 1. Battery saves sitting directly beside each ROM (highest priority bonus = 10).
    let mut rom_dir_fds: HashMap<PathBuf, Vec<(String, u64, u64, u64)>> = HashMap::new();
    for (idx, g) in games.iter().enumerate() {
        let Some(parent) = g.path.parent() else { continue };
        let Some(stem) = g.stem() else { continue };
        let stem_low = stem.to_ascii_lowercase();
        let entries = rom_dir_fds.entry(parent.to_path_buf()).or_insert_with(|| {
            let mut list = Vec::new();
            if let Ok(fd) = DirFd::open_root_allow_mount(parent) {
                if let Ok(es) = fd.read_entries() {
                    for e in es {
                        if e.kind == EntryKind::File && e.size > 0 && e.size <= MAX_SAVE_BYTES {
                            if let Some(n) = e.name.to_str() {
                                if let Ok(st) = fd.stat_entry(&e.name) {
                                    list.push((n.to_string(), e.size, st.st_dev as u64, st.st_ino as u64));
                                }
                            }
                        }
                    }
                }
            }
            list
        });
        for (fname, size, dev, ino) in entries.iter() {
            let Some((base, ext_raw)) = fname.rsplit_once('.') else { continue };
            let ext = ext_raw.to_ascii_lowercase();
            if !BATTERY_EXTS.contains(&ext.as_str()) {
                continue;
            }
            if base.eq_ignore_ascii_case(&stem_low)
                || g.path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|full| base.eq_ignore_ascii_case(full))
            {
                if visited_files.insert((*dev, *ino)) {
                    record(idx, parent, PathBuf::from(fname), &ext, *size, 10);
                }
            }
        }
    }

    // 2. Separate save folders under scan_roots (`saves/`, `Saves/`, `RetroArch/saves/`, `SaveFile/`).
    let mut visited_dirs: HashSet<(u64, u64)> = HashSet::new();
    for root in &target.scan_roots {
        let Ok(root_fd) = DirFd::open_root_allow_mount(root) else { continue };
        let Ok(entries) = root_fd.read_entries() else { continue };
        for entry in entries {
            if entry.kind != EntryKind::Dir {
                continue;
            }
            let Some(name) = entry.name.to_str() else { continue };
            let low = name.to_ascii_lowercase();
            let sub_dirs: Vec<(PathBuf, DirFd)> = if matches!(low.as_str(), "saves" | "savefile") {
                root_fd
                    .open_subdir(&entry.name)
                    .ok()
                    .map(|fd| vec![(root.join(&entry.name), fd)])
                    .unwrap_or_default()
            } else if low == "retroarch" {
                root_fd
                    .open_subdir(&entry.name)
                    .ok()
                    .and_then(|ra_fd| {
                        ra_fd.find_entry_ci(OsStr::new("saves")).ok().flatten().and_then(|se| {
                            if se.kind == EntryKind::Dir {
                                ra_fd
                                    .open_subdir(&se.name)
                                    .ok()
                                    .map(|fd| vec![(root.join(&entry.name).join(&se.name), fd)])
                            } else {
                                None
                            }
                        })
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            for (sroot, sfd) in sub_dirs {
                walk_android_save_root(
                    &sroot,
                    &sfd,
                    Path::new(""),
                    0,
                    &[],
                    &index,
                    &path_to_idx,
                    &mut visited_dirs,
                    &mut visited_files,
                    &mut result.ambiguous,
                    &mut record,
                );
            }
        }
    }

    finalize_buckets(target, games, &mirror_keys, buckets, &mut result);
    result
}

#[allow(clippy::too_many_arguments)]
fn walk_android_save_root<F>(
    src_root: &Path,
    dir: &DirFd,
    rel: &Path,
    depth: usize,
    inherited_systems: &[String],
    index: &GameIndex<'_>,
    path_to_idx: &HashMap<&Path, usize>,
    visited_dirs: &mut HashSet<(u64, u64)>,
    visited_files: &mut HashSet<(u64, u64)>,
    ambiguous: &mut usize,
    record: &mut F,
) where
    F: FnMut(usize, &Path, PathBuf, &str, u64, u8),
{
    if depth > MAX_SCAN_DEPTH {
        return;
    }
    let Ok(id) = dir.identity() else { return };
    if !visited_dirs.insert((id.dev, id.ino)) {
        return;
    }
    let Ok(entries) = dir.read_entries() else { return };
    for entry in entries {
        if entry.kind == EntryKind::Symlink {
            continue;
        }
        let Some(name) = entry.name.to_str() else { continue };
        let child_rel = if rel.as_os_str().is_empty() {
            PathBuf::from(name)
        } else {
            rel.join(name)
        };
        match entry.kind {
            EntryKind::Dir => {
                let low = name.to_ascii_lowercase();
                if SKIP_DIRS.contains(&low.as_str()) {
                    continue;
                }
                let mapped = card_save_import::systems_for_folder(name);
                let next_systems = if mapped.is_empty() {
                    inherited_systems.to_vec()
                } else {
                    mapped
                };
                if let Ok(sub) = dir.open_subdir(&entry.name) {
                    walk_android_save_root(
                        src_root,
                        &sub,
                        &child_rel,
                        depth + 1,
                        &next_systems,
                        index,
                        path_to_idx,
                        visited_dirs,
                        visited_files,
                        ambiguous,
                        record,
                    );
                }
            }
            EntryKind::File => {
                if entry.size == 0 || entry.size > MAX_SAVE_BYTES || inherited_systems.is_empty() {
                    continue;
                }
                let Some((base, ext_raw)) = name.rsplit_once('.') else { continue };
                let ext = ext_raw.to_ascii_lowercase();
                if !BATTERY_EXTS.contains(&ext.as_str()) {
                    continue;
                }
                match index.find_game(inherited_systems, base) {
                    MatchResult::Unique(g) => {
                        if let Some(&idx) = path_to_idx.get(g.path.as_path()) {
                            if let Ok(st) = dir.stat_entry(&entry.name) {
                                if visited_files.insert((st.st_dev as u64, st.st_ino as u64)) {
                                    record(idx, src_root, child_rel, &ext, entry.size, 0);
                                }
                            }
                        }
                    }
                    MatchResult::Ambiguous => *ambiguous += 1,
                    MatchResult::None => {}
                }
            }
            _ => {}
        }
    }
}

/// Plans battery-save imports from SAF (`picked.json`) document listings, honoring the exact
/// same `game_key`, `SRAM+RTC` pairing, and `pocket-ui/mirror.json` priority rules.
pub fn plan_saf_saves(
    target: &AndroidSaveTarget,
    games: &[AndroidGame],
    saf_entries: &[SafSaveEntry],
) -> AndroidScanResult {
    let mut result = AndroidScanResult::default();
    if games.is_empty() || saf_entries.is_empty() {
        return result;
    }

    let shelf_games: Vec<ShelfGame> = games.iter().map(AndroidGame::shelf_game).collect();
    let index = GameIndex::build(Path::new("/"), &shelf_games);
    let path_to_idx: HashMap<&Path, usize> = games
        .iter()
        .enumerate()
        .map(|(i, g)| (g.path.as_path(), i))
        .collect();
    let mirror_keys = mirror_protected_keys(target.mirror_dir.as_deref());
    let mut buckets: BTreeMap<usize, CandidateBucket> = BTreeMap::new();

    for entry in saf_entries {
        if entry.bytes == 0 || entry.bytes > MAX_SAVE_BYTES {
            continue;
        }
        let norm = entry.relative_path.replace('\\', "/");
        let p = Path::new(&norm);
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else { continue };
        let Some((base, ext_raw)) = fname.rsplit_once('.') else { continue };
        let ext = ext_raw.to_ascii_lowercase();
        if !BATTERY_EXTS.contains(&ext.as_str()) {
            continue;
        }
        // Skip state/backup folders inside SAF tree.
        if p.components().any(|c| {
            c.as_os_str()
                .to_str()
                .is_some_and(|s| SKIP_DIRS.contains(&s.to_ascii_lowercase().as_str()))
        }) {
            continue;
        }
        let mut sys_candidates: Vec<String> = Vec::new();
        for comp in p.parent().into_iter().flat_map(|par| par.components()) {
            if let Some(s) = comp.as_os_str().to_str() {
                let mapped = card_save_import::systems_for_folder(s);
                if !mapped.is_empty() {
                    sys_candidates = mapped;
                }
            }
        }
        // Single-system picked folder (e.g. `primary:ROMs/gba` where saves sit at top level):
        // infer the system from the picked tree's folder name.
        if sys_candidates.is_empty() {
            if let Some((_, doc_id)) = picked::tree_id(&entry.tree_uri) {
                if let Some(root_name) = doc_id.rsplit(['/', ':']).find(|s| !s.is_empty()) {
                    let mapped = card_save_import::systems_for_folder(root_name);
                    if !mapped.is_empty() {
                        sys_candidates = mapped;
                    }
                }
            }
        }
        let matched_idx: Option<usize> = if !sys_candidates.is_empty() {
            match index.find_game(&sys_candidates, base) {
                MatchResult::Unique(g) => path_to_idx.get(g.path.as_path()).copied(),
                MatchResult::Ambiguous => {
                    result.ambiguous += 1;
                    None
                }
                MatchResult::None => None,
            }
        } else {
            // Loose picked folder without a system folder name: match a unique game in the same
            // SAF tree and parent directory with the same stem.
            let entry_dir = p.parent().and_then(|d| d.to_str()).unwrap_or("");
            let matches: Vec<usize> = games
                .iter()
                .enumerate()
                .filter(|(_, g)| {
                    g.saf_tree.as_deref() == Some(entry.tree_uri.as_str())
                        && g.saf_relative
                            .as_deref()
                            .and_then(|r| Path::new(r).parent().and_then(|d| d.to_str()))
                            .unwrap_or("")
                            .eq_ignore_ascii_case(entry_dir)
                        && (g.stem().is_some_and(|st| st.eq_ignore_ascii_case(base))
                            || g.path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .is_some_and(|f| f.eq_ignore_ascii_case(base)))
                })
                .map(|(i, _)| i)
                .collect();
            if matches.len() == 1 {
                Some(matches[0])
            } else {
                if matches.len() > 1 {
                    result.ambiguous += 1;
                }
                None
            }
        };
        if let Some(idx) = matched_idx {
            let game = &games[idx];
            let Some(dst_name) = dst_save_name(game, &ext) else { continue };
            let ds = is_ds_system(&game.system);
            let prio = source_priority(&ext, ds);
            let item = PlannedAndroidSave {
                system: game.system.clone(),
                game_key: game.game_key.clone(),
                src_root: PathBuf::from(&entry.tree_uri),
                src_rel: PathBuf::from(&entry.relative_path),
                dst_rel_name: dst_name,
                bytes: entry.bytes,
                saf_tree: Some(entry.tree_uri.clone()),
            };
            let bucket = buckets.entry(idx).or_insert_with(|| CandidateBucket {
                game_idx: idx,
                sram: None,
                rtc: None,
            });
            if ext == "rtc" {
                if bucket.rtc.as_ref().is_none_or(|(p, _)| prio > *p) {
                    bucket.rtc = Some((prio, item));
                }
            } else if bucket.sram.as_ref().is_none_or(|(p, _)| prio > *p) {
                bucket.sram = Some((prio, item));
            }
        }
    }

    finalize_buckets(target, games, &mirror_keys, buckets, &mut result);
    result
}

/// Runs both All-Files filesystem scanning and SAF document planning without duplicating any game.
pub fn scan_all(
    target: &AndroidSaveTarget,
    games: &[AndroidGame],
    saf_entries: &[SafSaveEntry],
) -> AndroidScanResult {
    let mut combined = scan(target, games);
    if saf_entries.is_empty() {
        return combined;
    }
    let saf_plan = plan_saf_saves(target, games, saf_entries);
    if combined.units.is_empty()
        && combined.already_present == 0
        && combined.mirror_priority_kept == 0
    {
        return saf_plan;
    }
    let planned_keys: HashSet<String> = combined
        .to_copy
        .iter()
        .map(|s| s.game_key.clone())
        .collect();
    for unit in saf_plan.units {
        let key = match &unit {
            AndroidSaveUnit::Single { save, .. } => &save.game_key,
            AndroidSaveUnit::Pair { sram, .. } => &sram.game_key,
        };
        if planned_keys.contains(key) {
            continue;
        }
        match &unit {
            AndroidSaveUnit::Single { save, .. } => combined.to_copy.push(save.clone()),
            AndroidSaveUnit::Pair { sram, rtc, .. } => {
                combined.to_copy.push(sram.clone());
                combined.to_copy.push(rtc.clone());
            }
        }
        combined.units.push(unit);
    }
    combined.ambiguous += saf_plan.ambiguous;
    combined.already_present = combined.already_present.max(saf_plan.already_present);
    combined.mirror_priority_kept = combined
        .mirror_priority_kept
        .max(saf_plan.mirror_priority_kept);
    combined
}

/// Product-path Android scan: combines All-Files folders and SAF documents discovered via
/// `picked.json` (and live `PocketBase.scanLibrary` on Android).
pub fn scan_with_picked(target: &AndroidSaveTarget, games: &[AndroidGame]) -> AndroidScanResult {
    let saf_entries = discover_saf_entries(&target.view_data);
    scan_all(target, games, &saf_entries)
}

fn finalize_buckets(
    target: &AndroidSaveTarget,
    games: &[AndroidGame],
    mirror_keys: &HashSet<String>,
    buckets: BTreeMap<usize, CandidateBucket>,
    result: &mut AndroidScanResult,
) {
    for (_, bucket) in buckets {
        let game = &games[bucket.game_idx];
        // Priority 1: existing pocket-ui/mirror.json wins over external saves!
        if mirror_keys.contains(&game.game_key) {
            result.mirror_priority_kept += 1;
            continue;
        }
        // Priority 2: existing app-private save is never overwritten!
        if app_save_exists(&target.app_files, game) {
            result.already_present += 1;
            continue;
        }
        let siblings = sibling_save_names(&game.shelf_game());
        match (bucket.sram, bucket.rtc) {
            (Some((_, sram)), Some((_, rtc))) => {
                let stem = game.stem().unwrap_or("save").to_string();
                result.to_copy.push(sram.clone());
                result.to_copy.push(rtc.clone());
                result.units.push(AndroidSaveUnit::Pair {
                    sram,
                    rtc,
                    stem,
                    siblings,
                });
            }
            (Some((_, save)), None) | (None, Some((_, save))) => {
                result.to_copy.push(save.clone());
                result.units.push(AndroidSaveUnit::Single { save, siblings });
            }
            (None, None) => {}
        }
    }
}

/// Applies an All-Files [`AndroidScanResult`] into `<app_files>/saves/<game_key>/` via `DirFd`
/// (`O_NOFOLLOW`, `fsync`, read-back verification, `RENAME_NOREPLACE`) and atomically syncs
/// newly imported saves into `pocket-ui/` mirror when configured.
pub fn apply(plan: &AndroidScanResult, target: &AndroidSaveTarget, games: &[AndroidGame]) -> AndroidImportReport {
    apply_inner(plan, target, games, true, &AtomicBool::new(false))
}

fn apply_inner(
    plan: &AndroidScanResult,
    target: &AndroidSaveTarget,
    games: &[AndroidGame],
    sync_mirror: bool,
    stop: &AtomicBool,
) -> AndroidImportReport {
    let mut report = AndroidImportReport {
        already_present: plan.already_present,
        mirror_priority_kept: plan.mirror_priority_kept,
        ..Default::default()
    };
    if plan.units.is_empty() {
        return report;
    }

    let _ = fs::create_dir_all(target.app_files.join("saves"));
    let Ok(app_fd) = DirFd::open_root_allow_mount(&target.app_files) else {
        report.failed = plan.to_copy.len();
        return report;
    };

    let mirror_keys = mirror_protected_keys(target.mirror_dir.as_deref());

    for unit in &plan.units {
        if stop.load(Ordering::Relaxed) {
            report.stopped = true;
            break;
        }
        match unit {
            AndroidSaveUnit::Single { save, siblings } => {
                if mirror_keys.contains(&save.game_key) {
                    report.mirror_priority_kept += 1;
                    continue;
                }
                let dst_rel_dir = PathBuf::from("saves").join(&save.game_key);
                let res = (|| -> io::Result<FileCopyOutcome> {
                    let src_fd = DirFd::open_root_allow_mount(&save.src_root)?;
                    let (dst_dir, created) = app_fd.ensure_rel_dir(&dst_rel_dir)?;
                    Ok(copy_single_file_in_dir(
                        &src_fd,
                        &save.src_rel,
                        save.bytes,
                        &dst_dir,
                        &created,
                        OsStr::new(&save.dst_rel_name),
                        ".pocket-android-import",
                        true,
                        siblings,
                    ))
                })();
                match res {
                    Ok(FileCopyOutcome::Copied(_)) => report.copied += 1,
                    Ok(FileCopyOutcome::Same | FileCopyOutcome::Kept) => report.already_present += 1,
                    Ok(FileCopyOutcome::Failed(_)) | Err(_) => report.failed += 1,
                }
            }
            AndroidSaveUnit::Pair {
                sram,
                rtc,
                stem,
                siblings,
            } => {
                if mirror_keys.contains(&sram.game_key) {
                    report.mirror_priority_kept += 1;
                    continue;
                }
                let dst_rel_dir = PathBuf::from("saves").join(&sram.game_key);
                let res = (|| -> io::Result<PairCopyOutcome> {
                    let sram_src_fd = DirFd::open_root_allow_mount(&sram.src_root)?;
                    let rtc_src_fd = DirFd::open_root_allow_mount(&rtc.src_root)?;
                    let (dst_dir, created) = app_fd.ensure_rel_dir(&dst_rel_dir)?;
                    Ok(copy_save_pair_in_dir(
                        &sram_src_fd,
                        &sram.src_rel,
                        sram.bytes,
                        &rtc_src_fd,
                        &rtc.src_rel,
                        rtc.bytes,
                        &dst_dir,
                        &created,
                        OsStr::new(&sram.dst_rel_name),
                        OsStr::new(&rtc.dst_rel_name),
                        stem,
                        siblings,
                        ".pocket-android-import",
                    ))
                })();
                match res {
                    Ok(PairCopyOutcome::Copied { .. }) => report.copied += 2,
                    Ok(PairCopyOutcome::Same | PairCopyOutcome::Kept) => report.already_present += 2,
                    Ok(PairCopyOutcome::Failed(_)) | Err(_) => {
                        report.failed += 2;
                    }
                }
            }
        }
    }

    if sync_mirror && report.copied > 0 {
        report.mirrored = sync_mirror_after_import(target, games);
    }

    report
}

/// Applies a SAF-planned [`AndroidScanResult`] via `reader`, staging each file through an
/// exclusive temp file + `fsync` + `RENAME_NOREPLACE` (and atomic pair publishing for SRAM+RTC),
/// then syncing to the `pocket-ui/` mirror when configured.
pub fn apply_saf(
    plan: &AndroidScanResult,
    target: &AndroidSaveTarget,
    games: &[AndroidGame],
    reader: &dyn SafSaveReader,
) -> AndroidImportReport {
    apply_saf_inner(plan, target, games, reader, true, &AtomicBool::new(false))
}

fn apply_saf_inner(
    plan: &AndroidScanResult,
    target: &AndroidSaveTarget,
    games: &[AndroidGame],
    reader: &dyn SafSaveReader,
    sync_mirror: bool,
    stop: &AtomicBool,
) -> AndroidImportReport {
    let mut report = AndroidImportReport {
        already_present: plan.already_present,
        mirror_priority_kept: plan.mirror_priority_kept,
        ..Default::default()
    };
    if plan.units.is_empty() {
        return report;
    }

    let _ = fs::create_dir_all(target.app_files.join("saves"));
    let Ok(app_fd) = DirFd::open_root_allow_mount(&target.app_files) else {
        report.failed = plan.to_copy.len();
        return report;
    };
    let mirror_keys = mirror_protected_keys(target.mirror_dir.as_deref());
    // Reading through Android may take seconds a file: stopped after a read, what was read is dropped and nothing of that
    // game is written.
    let stopped = || stop.load(Ordering::Relaxed);

    for unit in &plan.units {
        if stopped() {
            report.stopped = true;
            break;
        }
        match unit {
            AndroidSaveUnit::Single { save, siblings } => {
                if mirror_keys.contains(&save.game_key) {
                    report.mirror_priority_kept += 1;
                    continue;
                }
                let Some(tree) = save.saf_tree.as_deref() else {
                    report.failed += 1;
                    continue;
                };
                let rel_str = save.src_rel.to_string_lossy();
                let read = reader.read_bytes(tree, &rel_str, MAX_SAVE_BYTES);
                if stopped() {
                    report.stopped = true;
                    break;
                }
                match read {
                    Ok(bytes) if !bytes.is_empty() => {
                        match publish_bytes_no_replace(
                            &app_fd,
                            &save.game_key,
                            &save.dst_rel_name,
                            &bytes,
                            siblings,
                        ) {
                            Ok(true) => report.copied += 1,
                            Ok(false) => report.already_present += 1,
                            Err(_) => report.failed += 1,
                        }
                    }
                    _ => report.failed += 1,
                }
            }
            AndroidSaveUnit::Pair {
                sram,
                rtc,
                siblings,
                ..
            } => {
                if mirror_keys.contains(&sram.game_key) {
                    report.mirror_priority_kept += 1;
                    continue;
                }
                let (Some(sram_tree), Some(rtc_tree)) = (sram.saf_tree.as_deref(), rtc.saf_tree.as_deref()) else {
                    report.failed += 2;
                    continue;
                };
                // Read BOTH files before publishing either so a failing read never leaves half a pair.
                let sram_bytes = reader.read_bytes(sram_tree, &sram.src_rel.to_string_lossy(), MAX_SAVE_BYTES);
                if stopped() {
                    report.stopped = true;
                    break;
                }
                let rtc_bytes = reader.read_bytes(rtc_tree, &rtc.src_rel.to_string_lossy(), MAX_SAVE_BYTES);
                if stopped() {
                    report.stopped = true;
                    break;
                }
                match (sram_bytes, rtc_bytes) {
                    (Ok(sb), Ok(rb)) if !sb.is_empty() && !rb.is_empty() => {
                        match publish_pair_bytes_no_replace(
                            &app_fd,
                            &sram.game_key,
                            &sram.dst_rel_name,
                            &sb,
                            &rtc.dst_rel_name,
                            &rb,
                            siblings,
                        ) {
                            Ok(true) => report.copied += 2,
                            Ok(false) => report.already_present += 2,
                            Err(_) => report.failed += 2,
                        }
                    }
                    _ => report.failed += 2,
                }
            }
        }
    }

    if sync_mirror && report.copied > 0 {
        report.mirrored = sync_mirror_after_import(target, games);
    }

    report
}

/// Product-path apply for a combined All-Files + SAF [`AndroidScanResult`].
/// Every save is written exclusively to `<app_files>/saves/<game_key>/` (never beside ROMs),
/// using `saf_reader` (or the live [`JniSafSaveReader`] when `None`) for SAF units, then synced
/// once to `pocket-ui/` mirror when configured.
pub fn apply_all(
    plan: &AndroidScanResult,
    target: &AndroidSaveTarget,
    games: &[AndroidGame],
    saf_reader: Option<&dyn SafSaveReader>,
) -> AndroidImportReport {
    apply_all_until(plan, target, games, saf_reader, &AtomicBool::new(false))
}

/// [`apply_all`], which ends early once `stop` is set: a save (an SRAM and RTC pair as one) is imported whole or not at all,
/// so nothing half is left behind. The mirror is then left to its next pass, after the next game.
pub fn apply_all_until(
    plan: &AndroidScanResult,
    target: &AndroidSaveTarget,
    games: &[AndroidGame],
    saf_reader: Option<&dyn SafSaveReader>,
    stop: &AtomicBool,
) -> AndroidImportReport {
    let mut report = AndroidImportReport {
        already_present: plan.already_present,
        mirror_priority_kept: plan.mirror_priority_kept,
        ..Default::default()
    };
    if plan.units.is_empty() {
        return report;
    }

    let mut fs_plan = AndroidScanResult::default();
    let mut saf_plan = AndroidScanResult::default();
    for unit in &plan.units {
        let is_saf = match unit {
            AndroidSaveUnit::Single { save, .. } => save.saf_tree.is_some(),
            AndroidSaveUnit::Pair { sram, rtc, .. } => sram.saf_tree.is_some() || rtc.saf_tree.is_some(),
        };
        let dst = if is_saf { &mut saf_plan } else { &mut fs_plan };
        match unit {
            AndroidSaveUnit::Single { save, .. } => dst.to_copy.push(save.clone()),
            AndroidSaveUnit::Pair { sram, rtc, .. } => {
                dst.to_copy.push(sram.clone());
                dst.to_copy.push(rtc.clone());
            }
        }
        dst.units.push(unit.clone());
    }

    if !fs_plan.units.is_empty() {
        let rep = apply_inner(&fs_plan, target, games, false, stop);
        report.copied += rep.copied;
        report.already_present += rep.already_present;
        report.mirror_priority_kept += rep.mirror_priority_kept;
        report.failed += rep.failed;
        report.stopped |= rep.stopped;
    }

    if !saf_plan.units.is_empty() {
        let jni_reader = JniSafSaveReader::new(&target.app_files);
        let reader: &dyn SafSaveReader = saf_reader.unwrap_or(&jni_reader);
        let rep = apply_saf_inner(&saf_plan, target, games, reader, false, stop);
        report.copied += rep.copied;
        report.already_present += rep.already_present;
        report.mirror_priority_kept += rep.mirror_priority_kept;
        report.failed += rep.failed;
        report.stopped |= rep.stopped;
    }

    if report.copied > 0 && !stop.load(Ordering::Relaxed) {
        report.mirrored = sync_mirror_after_import(target, games);
    }

    report
}

/// Applies a combined All-Files + SAF [`AndroidScanResult`] using the default production
/// [`JniSafSaveReader`] for SAF units.
pub fn apply_with_default_reader(
    plan: &AndroidScanResult,
    target: &AndroidSaveTarget,
    games: &[AndroidGame],
) -> AndroidImportReport {
    apply_all(plan, target, games, None)
}

/// The Android saves' turn in a library's import (the first start's and Settings'): `plan` imported ([`apply_all_until`]) and
/// counted in `report`. Stopped before or during it, the report says so.
pub fn import_into_report(
    report: &mut crate::migration::MigrationReport,
    plan: &AndroidScanResult,
    target: &AndroidSaveTarget,
    games: &[AndroidGame],
    saf_reader: Option<&dyn SafSaveReader>,
    stop: &AtomicBool,
) {
    let rep = apply_all_until(plan, target, games, saf_reader, stop);
    report.saves_copied += rep.copied;
    report.saves_kept += rep.already_present + rep.mirror_priority_kept;
    report.saves_failed += rep.failed;
    report.stopped |= rep.stopped;
}

fn publish_bytes_no_replace(
    app_fd: &DirFd,
    game_key: &str,
    dst_name: &str,
    bytes: &[u8],
    siblings: &[String],
) -> io::Result<bool> {
    let dst_rel_dir = PathBuf::from("saves").join(game_key);
    let (dst_dir, created) = app_fd.ensure_rel_dir(&dst_rel_dir)?;
    for sib in siblings {
        if dst_dir.find_entry_ci(OsStr::new(sib))?.is_some() {
            return Ok(false);
        }
    }
    let (tmp_name, mut f, _) = dst_dir.create_temp_file(".pocket-saf-import", 0o644)?;
    let write_res = (|| -> io::Result<()> {
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    drop(f);
    if let Err(e) = write_res {
        let _ = dst_dir.unlink_file(OsStr::new(&tmp_name));
        return Err(e);
    }
    match dst_dir.rename_no_replace_within(OsStr::new(&tmp_name), OsStr::new(dst_name)) {
        Ok(PublishNoReplace::Published | PublishNoReplace::PublishedTempLeftBehind(_)) => {
            let _ = sync_dirs_checked(&dst_dir, &created);
            Ok(true)
        }
        Ok(PublishNoReplace::AlreadyExists) => {
            let _ = dst_dir.unlink_file(OsStr::new(&tmp_name));
            Ok(false)
        }
        Err(e) => {
            let _ = dst_dir.unlink_file(OsStr::new(&tmp_name));
            Err(e)
        }
    }
}

fn publish_pair_bytes_no_replace(
    app_fd: &DirFd,
    game_key: &str,
    sram_name: &str,
    sram_bytes: &[u8],
    rtc_name: &str,
    rtc_bytes: &[u8],
    siblings: &[String],
) -> io::Result<bool> {
    let dst_rel_dir = PathBuf::from("saves").join(game_key);
    let (dst_dir, created) = app_fd.ensure_rel_dir(&dst_rel_dir)?;
    for sib in siblings {
        if dst_dir.find_entry_ci(OsStr::new(sib))?.is_some() {
            return Ok(false);
        }
    }
    let (tmp_sram, mut fs1, _) = dst_dir.create_temp_file(".pocket-saf-sram", 0o644)?;
    let (tmp_rtc, mut fs2, _) = match dst_dir.create_temp_file(".pocket-saf-rtc", 0o644) {
        Ok(v) => v,
        Err(e) => {
            drop(fs1);
            let _ = dst_dir.unlink_file(OsStr::new(&tmp_sram));
            return Err(e);
        }
    };
    let staged = (|| -> io::Result<()> {
        fs1.write_all(sram_bytes)?;
        fs1.sync_all()?;
        fs2.write_all(rtc_bytes)?;
        fs2.sync_all()?;
        Ok(())
    })();
    drop(fs1);
    drop(fs2);
    if let Err(e) = staged {
        let _ = dst_dir.unlink_file(OsStr::new(&tmp_sram));
        let _ = dst_dir.unlink_file(OsStr::new(&tmp_rtc));
        return Err(e);
    }
    match dst_dir.rename_no_replace_within(OsStr::new(&tmp_sram), OsStr::new(sram_name)) {
        Ok(PublishNoReplace::Published | PublishNoReplace::PublishedTempLeftBehind(_)) => {}
        Ok(PublishNoReplace::AlreadyExists) => {
            let _ = dst_dir.unlink_file(OsStr::new(&tmp_sram));
            let _ = dst_dir.unlink_file(OsStr::new(&tmp_rtc));
            return Ok(false);
        }
        Err(e) => {
            let _ = dst_dir.unlink_file(OsStr::new(&tmp_sram));
            let _ = dst_dir.unlink_file(OsStr::new(&tmp_rtc));
            return Err(e);
        }
    }
    match dst_dir.rename_no_replace_within(OsStr::new(&tmp_rtc), OsStr::new(rtc_name)) {
        Ok(PublishNoReplace::Published | PublishNoReplace::PublishedTempLeftBehind(_)) => {
            let _ = sync_dirs_checked(&dst_dir, &created);
            Ok(true)
        }
        Ok(PublishNoReplace::AlreadyExists) | Err(_) => {
            let _ = dst_dir.unlink_file(OsStr::new(&tmp_rtc));
            let _ = dst_dir.unlink_file(OsStr::new(sram_name));
            Err(io::Error::new(io::ErrorKind::AlreadyExists, "pair publish aborted"))
        }
    }
}

fn sync_mirror_after_import(target: &AndroidSaveTarget, games: &[AndroidGame]) -> bool {
    let Some(mirror_dir) = target.mirror_dir.as_deref() else { return false };
    let known: Vec<Known> = games
        .iter()
        .map(|g| Known {
            key: g.game_key.clone(),
            system: g.system.clone(),
            file: g
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("game")
                .to_string(),
            title: g.stem().unwrap_or("Game").to_string(),
            core: String::new(),
        })
        .collect();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let rep = android_save_mirror::mirror_now(
        &target.app_files,
        &target.view_data,
        mirror_dir,
        &[],
        false,
        &known,
        now,
    );
    rep.failed == 0
}

#[cfg(test)]
mod stop_tests {
    use super::*;
    use std::sync::Mutex;

    const TREE: &str = "content://com.android.externalstorage.documents/tree/primary%3AROMs";

    /// A phone's folder of three games, "B" with a clock beside its save, whose reader stops the import during read `at`
    /// (from 1; 0: never).
    struct Phone<'a> {
        stop: &'a AtomicBool,
        at: usize,
        read: Mutex<Vec<String>>,
    }

    impl SafSaveReader for Phone<'_> {
        fn read_bytes(&self, _: &str, rel: &str, _: u64) -> io::Result<Vec<u8>> {
            let mut read = self.read.lock().unwrap();
            read.push(rel.to_string());
            if read.len() == self.at {
                self.stop.store(true, Ordering::SeqCst);
            }
            Ok(format!("save of {rel}").into_bytes())
        }
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.path().is_dir() {
                out.extend(files(&e.path()));
            } else {
                out.push(e.file_name().to_string_lossy().into_owned());
            }
        }
        out.sort();
        out
    }

    /// B while the saves come over: the import ends with the save it is on, each save here is whole, a clock never comes
    /// without its save, no temporary file stays, and a second import brings the rest.
    #[test]
    fn a_stopped_import_leaves_whole_saves_and_nothing_half() {
        let all = ["A.srm", "B.rtc", "B.srm", "C.srm"];
        for from_folder in [false, true] {
            for at in 0..=5 {
                let dir = tempfile::Builder::new().prefix("android-import-stop-").tempdir().unwrap();
                let (app_files, roms, mirror) = (dir.path().join("files"), dir.path().join("ROMs"), dir.path().join("pocket-ui"));
                fs::create_dir_all(&app_files).unwrap();
                fs::create_dir_all(roms.join("gba")).unwrap();
                fs::create_dir_all(&mirror).unwrap();
                let games: Vec<AndroidGame> = ["A", "B", "C"].iter().map(|n| AndroidGame {
                    system: "gba".into(),
                    path: roms.join(format!("gba/{n}.gba")),
                    game_key: format!("key-{n}"),
                    saf_tree: (!from_folder).then(|| TREE.to_string()),
                    saf_relative: (!from_folder).then(|| format!("gba/{n}.gba")),
                }).collect();
                let target = AndroidSaveTarget { app_files: app_files.clone(), view_data: app_files.join("handheld"), mirror_dir: Some(mirror.clone()), scan_roots: vec![roms.clone()] };
                let plan = if from_folder {
                    for n in all {
                        fs::write(roms.join("gba").join(n), format!("save of gba/{n}")).unwrap();
                    }
                    scan(&target, &games)
                } else {
                    plan_saf_saves(&target, &games, &all.map(|n| SafSaveEntry { tree_uri: TREE.into(), relative_path: format!("gba/{n}"), bytes: 32 }))
                };
                assert_eq!(plan.to_copy.len(), 4, "{plan:?}");
                // A folder read by path is copied without the reader: there B came before the saves' turn.
                let stop = AtomicBool::new(from_folder && at > 0);
                let phone = Phone { stop: &stop, at: if from_folder { 0 } else { at }, read: Mutex::default() };
                let rep = apply_all_until(&plan, &target, &games, Some(&phone), &stop);
                let here = files(&app_files.join("saves"));
                let stopped = at > 0 && (from_folder || at <= 4);
                assert_eq!(rep.stopped, stopped, "at {at}: {rep:?}");
                assert_eq!(rep.failed, 0, "stopping is no failure: {rep:?}");
                assert_eq!(here.len(), rep.copied, "at {at}: counted what is here, no temporary file: {here:?}");
                if stopped {
                    assert!(here.len() < 4 && phone.read.lock().unwrap().len() == phone.at, "at {at}: nothing more is read or written: {here:?}");
                    assert!(files(&mirror).is_empty(), "at {at}: the copy outside the app is left to its next pass");
                }
                assert_eq!(here.contains(&"B.srm".to_string()), here.contains(&"B.rtc".to_string()), "at {at}: a pair comes as one: {here:?}");
                // Again, without B: the rest comes, whole.
                stop.store(false, Ordering::SeqCst);
                let again = Phone { stop: &stop, at: 0, read: Mutex::default() };
                let rest = if from_folder { scan(&target, &games) } else { plan_saf_saves(&target, &games, &all.map(|n| SafSaveEntry { tree_uri: TREE.into(), relative_path: format!("gba/{n}"), bytes: 32 })) };
                assert!(!apply_all_until(&rest, &target, &games, Some(&again), &stop).stopped);
                assert_eq!(files(&app_files.join("saves")), all, "at {at}");
                for n in all {
                    assert_eq!(fs::read_to_string(app_files.join(format!("saves/key-{}/{n}", &n[..1]))).unwrap(), format!("save of gba/{n}"), "at {at}");
                }
            }
        }
    }
}
