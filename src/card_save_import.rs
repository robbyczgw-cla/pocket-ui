//! One-button safe save importer for external SD cards (`Settings > Games > Import saves`).
//!
//! Players moving a games card from another handheld setup often have in-game saves in a separate
//! folder (`saves/<system>/`, `Saves/<system>/`, `Saves/.../<core>/`, or `PSP/SAVEDATA`) while
//! pocket-ui reads battery saves right beside each ROM (`<game>.srm`, `<game>.rtc`, `<game>.sav`
//! or `<game>.dsv` for Nintendo DS, and `roms/psp/PSP/SAVEDATA/<ID>/...` for PSP).
//!
//! Hard safety invariants:
//! 1. Never overwrite or mix save generations: SRAM+RTC pairs and DS `.sav`/`.dsv` siblings are
//!    planned and published as one unit, and PSP `SAVEDATA/<ID>` folders are staged and published
//!    atomically per Save-ID directory via no-replace rename.
//! 2. Never delete or move originals: strictly read-only copy via an exclusive temp file, fsync,
//!    read-back verification, and handle-bound atomic no-replace rename.
//! 3. Never follow symlinks in any component or allow path traversal outside authorized roots.
//! 4. Never self-match files that already sit beside the ROM or in the target `PSP/SAVEDATA`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::fsutil::DirId;

#[cfg(unix)]
use crate::fsutil::dirfd::{
    anchor_dst_dir, drop_page_cache, is_plain_relative, open_verified_roots, sync_dirs_checked,
    DirFd, EntryKind, FileId, PublishNoReplace,
};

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

/// One PSP Save-ID folder planned as an atomic directory unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PspSaveUnit {
    pub save_id: String,
    pub src_dir: PathBuf,
    pub dst_savedata: PathBuf,
    pub files: Vec<PlannedCopy>,
    /// True when the destination Save-ID already exists (or could not be inspected cleanly).
    pub occupied: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PlannedUnit {
    Single {
        copy: PlannedCopy,
        src_base: PathBuf,
        src_base_id: DirId,
        src_rel: PathBuf,
        src_dir_id: DirId,
        dst_root: PathBuf,
        dst_root_id: DirId,
        dst_rel: PathBuf,
        dst_dir_id: Option<DirId>,
        dst_existing_ancestor: Option<(PathBuf, DirId)>,
        stem: String,
        siblings: Vec<String>,
    },
    SavePair {
        sram: PlannedCopy,
        sram_base: PathBuf,
        sram_base_id: DirId,
        sram_rel: PathBuf,
        sram_dir_id: DirId,
        rtc: PlannedCopy,
        rtc_base: PathBuf,
        rtc_base_id: DirId,
        rtc_rel: PathBuf,
        rtc_dir_id: DirId,
        dst_root: PathBuf,
        dst_root_id: DirId,
        dst_dir_rel: PathBuf,
        dst_dir_id: Option<DirId>,
        dst_existing_ancestor: Option<(PathBuf, DirId)>,
        stem: String,
        siblings: Vec<String>,
    },
    PspDir {
        save_id: String,
        src_base: PathBuf,
        src_base_id: DirId,
        src_dir_rel: PathBuf,
        src_dir_id: DirId,
        dst_root: PathBuf,
        dst_root_id: DirId,
        dst_savedata_rel: PathBuf,
        dst_savedata_id: Option<DirId>,
        dst_existing_ancestor: Option<(PathBuf, DirId)>,
        files: Vec<(PathBuf, PlannedCopy)>,
    },
}

impl PlannedUnit {
    pub(crate) fn target_key(&self) -> Option<(PathBuf, String)> {
        match self {
            Self::Single { copy, stem, .. } => {
                Some((copy.dst.parent()?.to_path_buf(), stem.to_ascii_lowercase()))
            }
            Self::SavePair { sram, stem, .. } => {
                Some((sram.dst.parent()?.to_path_buf(), stem.to_ascii_lowercase()))
            }
            Self::PspDir { .. } => None,
        }
    }

    pub(crate) fn is_pair(&self) -> bool {
        matches!(self, Self::SavePair { .. })
    }

    pub(crate) fn planned_copies(&self) -> Vec<PlannedCopy> {
        match self {
            Self::Single { copy, .. } => vec![copy.clone()],
            Self::SavePair { sram, rtc, .. } => vec![sram.clone(), rtc.clone()],
            Self::PspDir { files, .. } => files.iter().map(|(_, c)| c.clone()).collect(),
        }
    }

    pub(crate) fn sram_dst_name(&self) -> Option<&OsStr> {
        match self {
            Self::Single { copy, .. } => copy.dst.file_name(),
            Self::SavePair { sram, .. } => sram.dst.file_name(),
            Self::PspDir { .. } => None,
        }
    }

    #[cfg(unix)]
    pub(crate) fn open_sram_verified(&self) -> io::Result<(File, FileId)> {
        match self {
            Self::Single { src_base, src_base_id, src_rel, src_dir_id, .. } => {
                let parent = src_rel.parent().unwrap_or_else(|| Path::new(""));
                let fname = src_rel
                    .file_name()
                    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing source filename"))?;
                let dir = DirFd::open_verified_subdir(src_base, *src_base_id, parent, *src_dir_id, true)?;
                dir.open_file_read(fname)
            }
            Self::SavePair { sram_base, sram_base_id, sram_rel, sram_dir_id, .. } => {
                let parent = sram_rel.parent().unwrap_or_else(|| Path::new(""));
                let fname = sram_rel
                    .file_name()
                    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing SRAM filename"))?;
                let dir = DirFd::open_verified_subdir(sram_base, *sram_base_id, parent, *sram_dir_id, true)?;
                dir.open_file_read(fname)
            }
            Self::PspDir { .. } => Err(io::Error::new(io::ErrorKind::InvalidInput, "PSP unit has no SRAM")),
        }
    }

    #[cfg(unix)]
    pub(crate) fn open_rtc_verified(&self) -> Option<io::Result<(File, FileId)>> {
        match self {
            Self::SavePair { rtc_base, rtc_base_id, rtc_rel, rtc_dir_id, .. } => {
                let res = (|| {
                    let parent = rtc_rel.parent().unwrap_or_else(|| Path::new(""));
                    let fname = rtc_rel
                        .file_name()
                        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing RTC filename"))?;
                    let dir = DirFd::open_verified_subdir(rtc_base, *rtc_base_id, parent, *rtc_dir_id, true)?;
                    dir.open_file_read(fname)
                })();
                Some(res)
            }
            _ => None,
        }
    }
}

/// What a scan of separate save folders on the card found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanResult {
    /// Saves that can be safely copied (destination unit does not exist yet).
    pub to_copy: Vec<PlannedCopy>,
    /// Matched saves whose destination unit already exists next to the ROM.
    pub already_present: usize,
    /// Those saves: the destination path (`dst`) and the card's save that matched it (`src`), so a
    /// caller can tell an equal copy from a different save. Never copied.
    pub present: Vec<PlannedCopy>,
    /// Saves that matched more than one ROM and were skipped rather than guessing.
    pub ambiguous: Vec<PlannedCopy>,
    /// PSP Save-ID directories discovered (both fresh and already occupied).
    pub psp_units: Vec<PspSaveUnit>,
    pub(crate) units: Vec<PlannedUnit>,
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
/// Maximum size of a pair journal file read during recovery.
const MAX_JOURNAL_BYTES: u64 = 16 << 10;
/// Folder names under a saves/roms root that are pocket-ui backups or sync copies, never import sources.
pub(crate) const SKIP_DIRS: &[&str] = &["backup", "backups", "sync-backups", "savestates", "states"];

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
    ("nodosumi", &["dreamcast"]),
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
    &["segacd", "megacd", "megacdjp"],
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

/// The largest save file the importer copies. Battery saves, memory cards and PSP save folders stay far below; anything
/// larger on a card is not a save this importer understands.
pub(crate) const MAX_SAVE_BYTES: u64 = 64 << 20;

fn plain(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

pub(crate) fn is_ds_system(system: &str) -> bool {
    matches!(system.to_ascii_lowercase().as_str(), "nds" | "ds")
}

/// All destination sibling save filenames belonging to `game`'s save unit.
pub(crate) fn sibling_save_names(game: &ShelfGame) -> Vec<String> {
    let Some(stem) = game.path.file_stem().and_then(|s| s.to_str()) else { return Vec::new() };
    if is_ds_system(&game.system) {
        vec![format!("{stem}.sav"), format!("{stem}.dsv"), format!("{stem}.rtc")]
    } else {
        vec![format!("{stem}.srm"), format!("{stem}.rtc")]
    }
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

    for id in crate::layouts::system_ids(name) {
        push(id);
    }
    for (folder_alias, ids) in CORE_FOLDERS {
        if *folder_alias == key {
            for id in *ids {
                push(id);
            }
        }
    }
    push(&key);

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

/// Determine the destination save path next to `game.path`, and an optional alternate existing
/// save path that also means the game already has a save (bidirectional for DS `.sav` / `.dsv`).
pub(crate) fn target_for_save(game: &ShelfGame, src_ext: &str) -> Option<(PathBuf, Option<PathBuf>)> {
    let dir = game.path.parent()?;
    let stem = game.path.file_stem()?.to_str()?;
    let ds = is_ds_system(&game.system);

    match src_ext {
        "rtc" => Some((dir.join(format!("{stem}.rtc")), None)),
        "dsv" if ds => Some((dir.join(format!("{stem}.dsv")), Some(dir.join(format!("{stem}.sav"))))),
        "sav" | "srm" if ds => Some((dir.join(format!("{stem}.sav")), Some(dir.join(format!("{stem}.dsv"))))),
        "sav" | "srm" | "mcr" if !ds => Some((dir.join(format!("{stem}.srm")), None)),
        _ => None,
    }
}

/// Priority when two different source saves map to the same destination (higher wins).
pub(crate) fn source_priority(src_ext: &str, ds: bool) -> u8 {
    if ds {
        match src_ext {
            "sav" => 3,
            "srm" => 2,
            "dsv" => 1,
            "rtc" => 3,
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

pub(crate) enum MatchResult<'a> {
    Unique(&'a ShelfGame),
    Ambiguous,
    None,
}

/// Indexed game lookup per system for unambiguous stem/filename matching.
pub(crate) struct GameIndex<'a> {
    by_filename: HashMap<(String, String), Vec<&'a ShelfGame>>,
    by_stem: HashMap<(String, String), Vec<&'a ShelfGame>>,
    psp_dir: Option<PathBuf>,
}

impl<'a> GameIndex<'a> {
    pub(crate) fn build(roms_root: &Path, games: &'a [ShelfGame]) -> Self {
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
            if let Some(existing) = find_child_dir_ci_safe(roms_root, "psp") {
                psp_dir = Some(existing);
            }
        }

        Self { by_filename, by_stem, psp_dir }
    }

    fn collect_tier<'b>(
        map: &HashMap<(String, String), Vec<&'b ShelfGame>>,
        systems: &[String],
        key: &str,
    ) -> MatchResult<'b> {
        let mut found: Vec<&'b ShelfGame> = Vec::new();
        for sys in systems {
            if let Some(list) = map.get(&(sys.clone(), key.to_string())) {
                for &g in list {
                    if !found.iter().any(|prev| prev.path == g.path) {
                        found.push(g);
                    }
                }
            }
        }
        match found.len() {
            0 => MatchResult::None,
            1 => MatchResult::Unique(found[0]),
            _ => MatchResult::Ambiguous,
        }
    }

    pub(crate) fn find_game(&self, systems: &[String], save_base: &str) -> MatchResult<'a> {
        let base_lower = save_base.to_ascii_lowercase();

        // 1. Exact filename match (e.g. `Pokemon Emerald.gba` from `Pokemon Emerald.gba.sav`).
        match Self::collect_tier(&self.by_filename, systems, &base_lower) {
            MatchResult::None => {}
            other => return other,
        }

        // 2. Exact stem match (e.g. `Pokemon Emerald` from `Pokemon Emerald.sav`).
        match Self::collect_tier(&self.by_stem, systems, &base_lower) {
            MatchResult::None => {}
            other => return other,
        }

        // 3. Double-extension fallback when the ROM is zipped or has a different extension.
        if let Some((inner_stem, inner_ext)) = base_lower.rsplit_once('.') {
            if ROM_EXTENSIONS.contains(&inner_ext) && !inner_stem.is_empty() {
                return Self::collect_tier(&self.by_stem, systems, inner_stem);
            }
        }

        MatchResult::None
    }
}

#[cfg(unix)]
fn find_child_dir_ci_safe(parent: &Path, target: &str) -> Option<PathBuf> {
    let dir = DirFd::open_root_allow_mount(parent).ok()?;
    let entries = dir.read_entries().ok()?;
    for entry in entries {
        if entry.kind != EntryKind::Dir {
            continue;
        }
        if entry.name.to_str().is_some_and(|n| n.eq_ignore_ascii_case(target)) {
            return Some(parent.join(entry.name));
        }
    }
    None
}

#[cfg(not(unix))]
fn find_child_dir_ci_safe(parent: &Path, target: &str) -> Option<PathBuf> {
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

// ---- shared low-level verified copy, streaming compare, pair journal, and PSP dir publish ------------------------------

pub(crate) fn read_full_file(f: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut at = 0;
    while at < buf.len() {
        match f.read(&mut buf[at..]) {
            Ok(0) => break,
            Ok(n) => at += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(at)
}

pub(crate) fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Minimum file size eligible for the persistent content-digest cache (smaller files stream directly).
#[cfg(unix)]
pub(crate) const DIGEST_CACHE_MIN_BYTES: u64 = 256 << 10;
#[cfg(unix)]
const EDGE_SAMPLE_LEN: usize = 4096;

#[cfg(unix)]
fn edge_windows(size: u64) -> [(u64, usize); 3] {
    let mid = (size / 2).saturating_sub((EDGE_SAMPLE_LEN / 2) as u64);
    let tail = size.saturating_sub(EDGE_SAMPLE_LEN as u64);
    [(0, EDGE_SAMPLE_LEN), (mid, EDGE_SAMPLE_LEN), (tail, EDGE_SAMPLE_LEN)]
}

/// Captures the exact same three 4 KiB windows (head, middle, tail) during a single sequential pass
/// so [`stage_file_in_dir`] can compute the edge fingerprint with zero extra reads.
#[cfg(unix)]
pub(crate) struct EdgeSampler {
    size: u64,
    windows: [(u64, usize); 3],
    bufs: [[u8; EDGE_SAMPLE_LEN]; 3],
    filled: [usize; 3],
}

#[cfg(unix)]
impl EdgeSampler {
    pub(crate) fn new(size: u64) -> Option<Self> {
        if size < DIGEST_CACHE_MIN_BYTES {
            return None;
        }
        Some(Self {
            size,
            windows: edge_windows(size),
            bufs: [[0u8; EDGE_SAMPLE_LEN]; 3],
            filled: [0; 3],
        })
    }

    pub(crate) fn feed(&mut self, offset: u64, chunk: &[u8]) {
        let chunk_end = offset.saturating_add(chunk.len() as u64);
        for (i, &(w_start, w_len)) in self.windows.iter().enumerate() {
            let w_end = w_start.saturating_add(w_len as u64);
            let ov_start = offset.max(w_start);
            let ov_end = chunk_end.min(w_end);
            if ov_start < ov_end {
                let src_off = (ov_start - offset) as usize;
                let dst_off = (ov_start - w_start) as usize;
                let len = (ov_end - ov_start) as usize;
                self.bufs[i][dst_off..dst_off + len].copy_from_slice(&chunk[src_off..src_off + len]);
                self.filled[i] = self.filled[i].saturating_add(len);
            }
        }
    }

    pub(crate) fn finish(self) -> Option<String> {
        if self.filled != [EDGE_SAMPLE_LEN; 3] {
            return None;
        }
        let mut sha = Sha256::new();
        sha.update(self.size.to_le_bytes());
        for b in &self.bufs {
            sha.update(b);
        }
        Some(hex_lower(&sha.finalize()))
    }
}

/// Computes the 3-point edge fingerprint (head 4 KiB + middle 4 KiB + tail 4 KiB) of an open
/// regular file (`size >= DIGEST_CACHE_MIN_BYTES`) and rewinds the descriptor back to offset 0.
#[cfg(unix)]
pub(crate) fn edge_sha256_open_file(f: &mut File, size: u64) -> io::Result<String> {
    use std::io::{Seek, SeekFrom};
    if size < DIGEST_CACHE_MIN_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "file below edge sample size"));
    }
    let windows = edge_windows(size);
    let mut sha = Sha256::new();
    sha.update(size.to_le_bytes());
    let mut buf = [0u8; EDGE_SAMPLE_LEN];
    for (start, len) in windows {
        f.seek(SeekFrom::Start(start))?;
        let n = read_full_file(f, &mut buf[..len])?;
        if n != len {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "short edge read"));
        }
        sha.update(&buf[..n]);
    }
    f.seek(SeekFrom::Start(0))?;
    Ok(hex_lower(&sha.finalize()))
}

#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CompareOutcome {
    /// Files match byte-for-byte; carries the verified full SHA-256 hex digest.
    Same(String),
    Different,
    Aborted,
}

/// Streams two already-open regular files in full, checking `stop` between 256 KiB chunks, and
/// returns `CompareOutcome::Same(sha256)` only if every byte matches and neither file changed.
#[cfg(unix)]
pub(crate) fn same_open_files_cancellable(
    mut a: File,
    id_a: FileId,
    mut b: File,
    id_b: FileId,
    stop: &dyn Fn() -> bool,
) -> CompareOutcome {
    if id_a.size != id_b.size {
        return CompareOutcome::Different;
    }
    let (mut ba, mut bb) = (vec![0u8; 256 << 10], vec![0u8; 256 << 10]);
    let mut sha = Sha256::new();
    let mut total = 0u64;
    loop {
        if stop() {
            return CompareOutcome::Aborted;
        }
        let Ok(n) = read_full_file(&mut a, &mut ba) else { return CompareOutcome::Different };
        let Ok(m) = read_full_file(&mut b, &mut bb) else { return CompareOutcome::Different };
        if n != m || ba[..n] != bb[..m] {
            return CompareOutcome::Different;
        }
        if n == 0 {
            break;
        }
        sha.update(&ba[..n]);
        total = total.saturating_add(n as u64);
    }
    if total != id_a.size {
        return CompareOutcome::Different;
    }
    let Ok(after_a) = FileId::from_file(&a) else { return CompareOutcome::Different };
    let Ok(after_b) = FileId::from_file(&b) else { return CompareOutcome::Different };
    if after_a == id_a && after_b == id_b {
        CompareOutcome::Same(hex_lower(&sha.finalize()))
    } else {
        CompareOutcome::Different
    }
}

/// Streams two already-open regular files in full and returns true only if every byte matches and
/// neither file changed during the read.
#[cfg(unix)]
pub(crate) fn same_open_files(a: File, id_a: FileId, b: File, id_b: FileId) -> bool {
    matches!(same_open_files_cancellable(a, id_a, b, id_b, &|| false), CompareOutcome::Same(_))
}

#[cfg(unix)]
pub(crate) fn hash_open_file_cancellable(
    f: &mut File,
    expected_id: FileId,
    stop: &dyn Fn() -> bool,
) -> io::Result<Option<String>> {
    let mut sha = Sha256::new();
    let mut buf = vec![0u8; 256 << 10];
    let mut total = 0u64;
    loop {
        if stop() {
            return Ok(None);
        }
        let n = read_full_file(f, &mut buf)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > expected_id.size {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "file grew during hash"));
        }
        sha.update(&buf[..n]);
    }
    if total != expected_id.size || FileId::from_file(f)? != expected_id {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "file changed during hash"));
    }
    Ok(Some(hex_lower(&sha.finalize())))
}

#[cfg(unix)]
pub(crate) fn hash_open_file(f: &mut File, max_bytes: Option<u64>) -> io::Result<(u64, u32, String)> {
    let mut crc = crc32fast::Hasher::new();
    let mut sha = Sha256::new();
    let mut buf = vec![0u8; 256 << 10];
    let mut total = 0u64;
    loop {
        let n = read_full_file(f, &mut buf)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if let Some(lim) = max_bytes {
            if total > lim {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "file exceeds size limit"));
            }
        }
        crc.update(&buf[..n]);
        sha.update(&buf[..n]);
    }
    Ok((total, crc.finalize(), hex_lower(&sha.finalize())))
}

/// Result of publishing one verified file inside a verified directory descriptor.
#[cfg(unix)]
#[derive(Debug)]
pub(crate) struct PublishedFile {
    pub file_id: FileId,
    pub src_file_id: FileId,
    #[allow(dead_code)]
    pub bytes: u64,
    pub crc: u32,
    pub sha256: String,
    pub edge_sha256: Option<String>,
    pub durable: bool,
}

#[cfg(unix)]
#[derive(Debug)]
pub(crate) enum FileCopyOutcome {
    Copied(PublishedFile),
    Same,
    Kept,
    Failed(io::Error),
}

#[cfg(test)]
thread_local! {
    /// Tests: runs once after a copy is staged/synced and before it is published.
    static BEFORE_PUBLISH: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Tests: runs between publishing `.srm` and `.rtc` in a pair (return `true` to abort/simulate power cut).
    static BEFORE_PAIR_SECOND: std::cell::RefCell<Option<Box<dyn FnOnce() -> bool>>> = const { std::cell::RefCell::new(None) };
    /// Tests: flips a byte in the staged temp copy before read-back verification.
    static SPOIL_STAGED_COPY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Tests: simulates `ENOSPC` during staged file write.
    static FORCE_WRITE_ENOSPC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn set_before_publish_hook(hook: Option<Box<dyn FnOnce()>>) {
    BEFORE_PUBLISH.with(|h| *h.borrow_mut() = hook);
}

#[cfg(test)]
pub(crate) fn set_before_pair_second_hook(hook: Option<Box<dyn FnOnce() -> bool>>) {
    BEFORE_PAIR_SECOND.with(|h| *h.borrow_mut() = hook);
}

#[cfg(test)]
pub(crate) fn set_spoil_staged_copy(on: bool) {
    SPOIL_STAGED_COPY.set(on);
}

#[cfg(test)]
pub(crate) fn set_force_write_enospc(on: bool) {
    FORCE_WRITE_ENOSPC.set(on);
}

/// Copies an open source file into an exclusive temporary file in `dst_dir`, checking that the
/// source file did not change during the copy, syncing the temp file, and optionally reading it
/// back from disk (`POSIX_FADV_DONTNEED`) to verify CRC-32 and SHA-256.
#[cfg(unix)]
pub(crate) fn stage_file_in_dir(
    reader: &mut File,
    src_id: FileId,
    dst_dir: &DirFd,
    temp_prefix: &str,
    verified: bool,
) -> io::Result<(String, FileId, u32, String, Option<String>)> {
    let (tmp_name, mut writer, tmp_id) = dst_dir.create_temp_file(temp_prefix, 0o644)?;
    let staged = (|| -> io::Result<(u32, String, Option<String>)> {
        let mut crc = crc32fast::Hasher::new();
        let mut sha = Sha256::new();
        let mut edge = EdgeSampler::new(src_id.size);
        let mut buf = vec![0u8; 256 << 10];
        let mut total = 0u64;
        loop {
            let n = read_full_file(reader, &mut buf)?;
            if n == 0 {
                break;
            }
            #[cfg(test)]
            if FORCE_WRITE_ENOSPC.with(|f| f.replace(false)) {
                return Err(io::Error::from_raw_os_error(libc::ENOSPC));
            }
            if let Some(ref mut sampler) = edge {
                sampler.feed(total, &buf[..n]);
            }
            crc.update(&buf[..n]);
            sha.update(&buf[..n]);
            writer.write_all(&buf[..n])?;
            total = total.saturating_add(n as u64);
        }
        if total != src_id.size {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "source file size changed during copy"));
        }
        let after_src = FileId::from_file(reader)?;
        if after_src != src_id {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "source file changed during copy"));
        }
        writer.sync_all()?;
        let crc = crc.finalize();
        let sha256 = hex_lower(&sha.finalize());
        let edge_sha256 = edge.and_then(EdgeSampler::finish);
        #[cfg(test)]
        if SPOIL_STAGED_COPY.with(|s| s.replace(false)) {
            use std::io::{Seek, SeekFrom};
            writer.seek(SeekFrom::Start(0))?;
            writer.write_all(&[buf[0] ^ 0xff])?;
            writer.sync_all()?;
        }
        drop(writer);
        if verified {
            let (mut check_file, check_id) = dst_dir.open_file_read(OsStr::new(&tmp_name))?;
            if !check_id.same_inode(&tmp_id) || check_id.size != src_id.size {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "staged copy identity mismatch"));
            }
            drop_page_cache(&check_file);
            let (rb_len, rb_crc, rb_sha) = hash_open_file(&mut check_file, Some(src_id.size))?;
            if rb_len != src_id.size || rb_crc != crc || rb_sha != sha256 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "staged copy read-back mismatch"));
            }
        }
        Ok((crc, sha256, edge_sha256))
    })();
    match staged {
        Ok((crc, sha256, edge_sha256)) => {
            let final_tmp_st = dst_dir.stat_entry(OsStr::new(&tmp_name))?;
            let final_tmp_id = FileId::from_stat(&final_tmp_st);
            Ok((tmp_name, final_tmp_id, crc, sha256, edge_sha256))
        }
        Err(e) => {
            let _ = dst_dir.unlink_file(OsStr::new(&tmp_name));
            Err(e)
        }
    }
}

/// Copies one file from `src_root / src_rel` into `dst_dir / dst_name` without replacing anything.
#[cfg(unix)]
pub(crate) fn copy_single_file_in_dir(
    src_root: &DirFd,
    src_rel: &Path,
    expected_bytes: u64,
    dst_dir: &DirFd,
    created_ancestors: &[DirFd],
    dst_name: &OsStr,
    temp_prefix: &str,
    verified: bool,
    sibling_names: &[String],
) -> FileCopyOutcome {
    let (mut reader, src_id) = match src_root.open_rel_file_read(src_rel) {
        Ok(v) => v,
        Err(e) => return FileCopyOutcome::Failed(e),
    };
    if src_id.size != expected_bytes {
        return FileCopyOutcome::Failed(io::Error::new(io::ErrorKind::InvalidData, "source file length changed"));
    }
    // Check sibling save units (e.g. DS .sav/.dsv or .rtc) before staging/publishing.
    for sib in sibling_names {
        let sib_os = OsStr::new(sib);
        if sib_os.to_str().is_some_and(|s| dst_name.to_str().is_some_and(|d| s.eq_ignore_ascii_case(d))) {
            continue;
        }
        match dst_dir.find_entry_ci(sib_os) {
            Ok(Some(_)) => return FileCopyOutcome::Kept,
            Ok(None) => {}
            Err(e) => return FileCopyOutcome::Failed(e),
        }
    }
    let (tmp_name, tmp_id, crc, sha256, edge_sha256) = match stage_file_in_dir(&mut reader, src_id, dst_dir, temp_prefix, verified) {
        Ok(v) => v,
        Err(e) => return FileCopyOutcome::Failed(e),
    };
    #[cfg(test)]
    if let Some(hook) = BEFORE_PUBLISH.with(|h| h.borrow_mut().take()) {
        hook();
    }
    // Re-check sibling save names right before publishing so a concurrent sibling arrival is never mixed.
    for sib in sibling_names {
        let sib_os = OsStr::new(sib);
        if sib_os.to_str().is_some_and(|s| dst_name.to_str().is_some_and(|d| s.eq_ignore_ascii_case(d))) {
            continue;
        }
        match dst_dir.find_entry_ci(sib_os) {
            Ok(Some(_)) => {
                let _ = dst_dir.unlink_file(OsStr::new(&tmp_name));
                return FileCopyOutcome::Kept;
            }
            Ok(None) => {}
            Err(e) => {
                let _ = dst_dir.unlink_file(OsStr::new(&tmp_name));
                return FileCopyOutcome::Failed(e);
            }
        }
    }
    match dst_dir.rename_no_replace_within(OsStr::new(&tmp_name), dst_name) {
        Ok(PublishNoReplace::Published) => {
            let durable = sync_dirs_checked(dst_dir, created_ancestors).is_ok();
            let file_id = dst_dir.stat_entry(dst_name).map(|s| FileId::from_stat(&s)).unwrap_or(tmp_id);
            FileCopyOutcome::Copied(PublishedFile {
                file_id,
                src_file_id: src_id,
                bytes: expected_bytes,
                crc,
                sha256,
                edge_sha256,
                durable,
            })
        }
        Ok(PublishNoReplace::PublishedTempLeftBehind(_)) => {
            let _ = sync_dirs_checked(dst_dir, created_ancestors);
            let file_id = dst_dir.stat_entry(dst_name).map(|s| FileId::from_stat(&s)).unwrap_or(tmp_id);
            FileCopyOutcome::Copied(PublishedFile {
                file_id,
                src_file_id: src_id,
                bytes: expected_bytes,
                crc,
                sha256,
                edge_sha256,
                durable: false,
            })
        }
        Ok(PublishNoReplace::AlreadyExists) => {
            let _ = dst_dir.unlink_file(OsStr::new(&tmp_name));
            // Compare existing destination against source via open handles (no path re-resolution).
            if let Ok(Some(existing)) = dst_dir.find_entry_ci(dst_name) {
                if existing.kind == EntryKind::File {
                    if let (Ok((src_f, src_fid)), Ok((dst_f, dst_fid))) = (
                        src_root.open_rel_file_read(src_rel),
                        dst_dir.open_file_read(&existing.name),
                    ) {
                        if same_open_files(src_f, src_fid, dst_f, dst_fid) {
                            return FileCopyOutcome::Same;
                        }
                    }
                }
            }
            FileCopyOutcome::Kept
        }
        Err(e) => {
            let _ = dst_dir.unlink_file(OsStr::new(&tmp_name));
            FileCopyOutcome::Failed(e)
        }
    }
}

// ---- durable SRAM + RTC pair journal & recovery -------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct PairJournal {
    version: u32,
    sram_name: String,
    sram_tmp: String,
    sram_sha256: String,
    sram_bytes: u64,
    rtc_name: String,
    rtc_tmp: String,
    rtc_sha256: String,
    rtc_bytes: u64,
}

fn pair_journal_name(stem: &str) -> String {
    format!(".{stem}.pocket-pair-journal.json")
}

fn valid_journal_entry(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains('/') && !name.contains('\0')
}

/// Outcome of recovering a pending SRAM+RTC import pair journal before game start or apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairRecovery {
    None,
    Completed,
    RecoveredForward,
    RolledBack,
    CleanedUp,
    LeftPlayerFile,
}

/// Read-only preview of a pending SRAM+RTC pair journal in a destination directory.
/// Never creates, renames, unlinks, or syncs any file.
#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PairJournalPreview {
    None,
    /// One half-published file exists (matching journal SHA-256) and its staged partner temp is
    /// missing or mismatched, so `apply` will roll back this exact filename before copying.
    WillRollBack(String),
    /// One half-published file exists (matching journal SHA-256) and its staged partner temp is
    /// intact (matching SHA-256), so `apply` (or game launch) will recover the pair forward.
    WillRecoverForward(String),
    /// Both halves exist, an unowned player file exists, neither half exists, or the journal is
    /// corrupt/unreadable.
    Other,
}

#[cfg(unix)]
fn file_matches_sha256(dir: &DirFd, name: &OsStr, expected_bytes: u64, expected_sha: &str) -> io::Result<Option<FileId>> {
    let (mut f, fid) = match dir.open_file_read(name) {
        Ok(v) => v,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if fid.size != expected_bytes {
        return Ok(None);
    }
    drop_page_cache(&f);
    let (len, _, sha) = hash_open_file(&mut f, Some(expected_bytes))?;
    if len == expected_bytes && sha == expected_sha {
        Ok(Some(fid))
    } else {
        Ok(None)
    }
}

/// Strictly read-only inspection of any pending SRAM+RTC pair journal in `dir` for `stem`.
/// Used during preview/scan so zero files are ever renamed or deleted before user confirmation.
#[cfg(unix)]
pub(crate) fn inspect_pair_journal_in_dir(dir: &DirFd, stem: &str) -> PairJournalPreview {
    let jname = pair_journal_name(stem);
    let (mut jf, jid) = match dir.open_file_read(OsStr::new(&jname)) {
        Ok(v) => v,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return PairJournalPreview::None,
        Err(_) => return PairJournalPreview::Other,
    };
    if jid.size == 0 || jid.size > MAX_JOURNAL_BYTES {
        return PairJournalPreview::Other;
    }
    let mut text = String::new();
    if io::Read::take(&mut jf, MAX_JOURNAL_BYTES).read_to_string(&mut text).is_err() {
        return PairJournalPreview::Other;
    }
    let Ok(j) = serde_json::from_str::<PairJournal>(&text) else {
        return PairJournalPreview::Other;
    };
    if j.version != 1
        || !valid_journal_entry(&j.sram_name)
        || !valid_journal_entry(&j.sram_tmp)
        || !valid_journal_entry(&j.rtc_name)
        || !valid_journal_entry(&j.rtc_tmp)
    {
        return PairJournalPreview::Other;
    }

    let sram_os = OsStr::new(&j.sram_name);
    let rtc_os = OsStr::new(&j.rtc_name);
    let sram_tmp_os = OsStr::new(&j.sram_tmp);
    let rtc_tmp_os = OsStr::new(&j.rtc_tmp);

    let sram_present = dir.stat_entry(sram_os).is_ok();
    let rtc_present = dir.stat_entry(rtc_os).is_ok();

    if sram_present && !rtc_present {
        let Ok(Some(_)) = file_matches_sha256(dir, sram_os, j.sram_bytes, &j.sram_sha256) else {
            return PairJournalPreview::Other;
        };
        if matches!(file_matches_sha256(dir, rtc_tmp_os, j.rtc_bytes, &j.rtc_sha256), Ok(Some(_))) {
            return PairJournalPreview::WillRecoverForward(j.sram_name);
        }
        return PairJournalPreview::WillRollBack(j.sram_name);
    }

    if rtc_present && !sram_present {
        let Ok(Some(_)) = file_matches_sha256(dir, rtc_os, j.rtc_bytes, &j.rtc_sha256) else {
            return PairJournalPreview::Other;
        };
        if matches!(file_matches_sha256(dir, sram_tmp_os, j.sram_bytes, &j.sram_sha256), Ok(Some(_))) {
            return PairJournalPreview::WillRecoverForward(j.rtc_name);
        }
        return PairJournalPreview::WillRollBack(j.rtc_name);
    }

    PairJournalPreview::Other
}

/// Recovers an interrupted SRAM+RTC pair import in `save_dir` for `stem` before any game reads
/// SRAM/RTC or an import writes to the directory.
#[cfg(unix)]
pub(crate) fn recover_pair_journal_in_dir(dir: &DirFd, stem: &str) -> io::Result<PairRecovery> {
    let jname = pair_journal_name(stem);
    let jname_os = OsStr::new(&jname);
    let (mut jf, jid) = match dir.open_file_read(jname_os) {
        Ok(v) => v,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(PairRecovery::None),
        Err(e) => return Err(e),
    };
    if jid.size == 0 || jid.size > MAX_JOURNAL_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid pair journal size"));
    }
    let mut text = String::new();
    io::Read::take(&mut jf, MAX_JOURNAL_BYTES).read_to_string(&mut text)?;
    let j: PairJournal = serde_json::from_str(&text)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("corrupt pair journal: {e}")))?;
    if j.version != 1
        || !valid_journal_entry(&j.sram_name)
        || !valid_journal_entry(&j.sram_tmp)
        || !valid_journal_entry(&j.rtc_name)
        || !valid_journal_entry(&j.rtc_tmp)
    {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid pair journal fields"));
    }

    let sram_os = OsStr::new(&j.sram_name);
    let rtc_os = OsStr::new(&j.rtc_name);
    let sram_tmp_os = OsStr::new(&j.sram_tmp);
    let rtc_tmp_os = OsStr::new(&j.rtc_tmp);

    let sram_present = dir.stat_entry(sram_os).is_ok();
    let rtc_present = dir.stat_entry(rtc_os).is_ok();

    let cleanup = |dir: &DirFd| {
        let _ = dir.unlink_file(sram_tmp_os);
        let _ = dir.unlink_file(rtc_tmp_os);
        let _ = dir.unlink_file(jname_os);
        let _ = dir.sync_checked();
    };

    if sram_present && rtc_present {
        cleanup(dir);
        return Ok(PairRecovery::Completed);
    }
    if !sram_present && !rtc_present {
        cleanup(dir);
        return Ok(PairRecovery::CleanedUp);
    }

    if sram_present && !rtc_present {
        let Some(sram_fid) = file_matches_sha256(dir, sram_os, j.sram_bytes, &j.sram_sha256)? else {
            cleanup(dir);
            return Ok(PairRecovery::LeftPlayerFile);
        };
        if file_matches_sha256(dir, rtc_tmp_os, j.rtc_bytes, &j.rtc_sha256)?.is_some() {
            match dir.rename_no_replace_within(rtc_tmp_os, rtc_os)? {
                PublishNoReplace::Published | PublishNoReplace::PublishedTempLeftBehind(_) => {
                    dir.sync_checked()?;
                    cleanup(dir);
                    return Ok(PairRecovery::RecoveredForward);
                }
                PublishNoReplace::AlreadyExists => {
                    cleanup(dir);
                    return Ok(PairRecovery::Completed);
                }
            }
        }
        // Cannot complete pair: roll back the half-published SRAM only if its identity still matches.
        if let Ok(st) = dir.stat_entry(sram_os) {
            if FileId::from_stat(&st) == sram_fid {
                dir.unlink_file(sram_os)?;
            }
        }
        cleanup(dir);
        return Ok(PairRecovery::RolledBack);
    }

    // rtc_present && !sram_present
    let Some(rtc_fid) = file_matches_sha256(dir, rtc_os, j.rtc_bytes, &j.rtc_sha256)? else {
        cleanup(dir);
        return Ok(PairRecovery::LeftPlayerFile);
    };
    if file_matches_sha256(dir, sram_tmp_os, j.sram_bytes, &j.sram_sha256)?.is_some() {
        match dir.rename_no_replace_within(sram_tmp_os, sram_os)? {
            PublishNoReplace::Published | PublishNoReplace::PublishedTempLeftBehind(_) => {
                dir.sync_checked()?;
                cleanup(dir);
                return Ok(PairRecovery::RecoveredForward);
            }
            PublishNoReplace::AlreadyExists => {
                cleanup(dir);
                return Ok(PairRecovery::Completed);
            }
        }
    }
    if let Ok(st) = dir.stat_entry(rtc_os) {
        if FileId::from_stat(&st) == rtc_fid {
            dir.unlink_file(rtc_os)?;
        }
    }
    cleanup(dir);
    Ok(PairRecovery::RolledBack)
}

/// Recovers any pending SRAM+RTC import pair journal beside `sram_path` before a core loads saves.
pub fn recover_pair_journal(sram_path: &Path, _rtc_path: &Path) -> io::Result<PairRecovery> {
    #[cfg(unix)]
    {
        let Some(parent) = sram_path.parent() else { return Ok(PairRecovery::None) };
        let Some(stem) = sram_path.file_stem().and_then(|s| s.to_str()) else { return Ok(PairRecovery::None) };
        let dir = match DirFd::open_root_no_follow(parent) {
            Ok(d) => d,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(PairRecovery::None),
            Err(e) => return Err(e),
        };
        recover_pair_journal_in_dir(&dir, stem)
    }
    #[cfg(not(unix))]
    {
        let _ = (sram_path, _rtc_path);
        Ok(PairRecovery::None)
    }
}

/// Recovers any `.pocket-pair-journal.json` files present in `dir`.
#[cfg(unix)]
pub(crate) fn recover_all_pair_journals_in_dir(dir: &DirFd) {
    let Ok(entries) = dir.read_entries() else { return };
    for entry in entries {
        if entry.kind != EntryKind::File {
            continue;
        }
        let Some(name) = entry.name.to_str() else { continue };
        if let Some(stem) = name.strip_prefix('.').and_then(|s| s.strip_suffix(".pocket-pair-journal.json")) {
            let _ = recover_pair_journal_in_dir(dir, stem);
        }
    }
}

#[cfg(unix)]
#[derive(Debug)]
pub(crate) enum PairCopyOutcome {
    Copied { sram: PublishedFile, rtc: PublishedFile },
    Same,
    Kept,
    Failed(io::Error),
}

/// Atomically publishes an SRAM + RTC pair using a durable journal in `dst_dir`.
/// Either both files are published from the same generation, or neither is left half-published.
#[cfg(unix)]
pub(crate) fn copy_save_pair_in_dir(
    sram_src_root: &DirFd,
    sram_src_rel: &Path,
    sram_bytes: u64,
    rtc_src_root: &DirFd,
    rtc_src_rel: &Path,
    rtc_bytes: u64,
    dst_dir: &DirFd,
    created_ancestors: &[DirFd],
    sram_dst_name: &OsStr,
    rtc_dst_name: &OsStr,
    stem: &str,
    siblings: &[String],
    temp_prefix: &str,
) -> PairCopyOutcome {
    // First recover any stale journal for this stem before checking occupancy.
    let _ = recover_pair_journal_in_dir(dst_dir, stem);

    // Check if ANY sibling already exists (exact or case-insensitive) or has an unclear stat error.
    let mut any_existing = false;
    for sib in siblings {
        match dst_dir.find_entry_ci(OsStr::new(sib)) {
            Ok(Some(_)) => any_existing = true,
            Ok(None) => {}
            Err(e) => return PairCopyOutcome::Failed(e),
        }
    }
    if any_existing {
        // Only classify as Same if BOTH target files exist with identical content and no extra conflicting sibling.
        let sram_eq = dst_dir
            .find_entry_ci(sram_dst_name)
            .ok()
            .flatten()
            .filter(|e| e.kind == EntryKind::File)
            .and_then(|e| {
                let (sf, sid) = sram_src_root.open_rel_file_read(sram_src_rel).ok()?;
                let (df, did) = dst_dir.open_file_read(&e.name).ok()?;
                Some(same_open_files(sf, sid, df, did))
            })
            .unwrap_or(false);
        let rtc_eq = dst_dir
            .find_entry_ci(rtc_dst_name)
            .ok()
            .flatten()
            .filter(|e| e.kind == EntryKind::File)
            .and_then(|e| {
                let (sf, sid) = rtc_src_root.open_rel_file_read(rtc_src_rel).ok()?;
                let (df, did) = dst_dir.open_file_read(&e.name).ok()?;
                Some(same_open_files(sf, sid, df, did))
            })
            .unwrap_or(false);
        return if sram_eq && rtc_eq { PairCopyOutcome::Same } else { PairCopyOutcome::Kept };
    }

    let (mut sram_reader, sram_id) = match sram_src_root.open_rel_file_read(sram_src_rel) {
        Ok(v) => v,
        Err(e) => return PairCopyOutcome::Failed(e),
    };
    let (mut rtc_reader, rtc_id) = match rtc_src_root.open_rel_file_read(rtc_src_rel) {
        Ok(v) => v,
        Err(e) => return PairCopyOutcome::Failed(e),
    };
    if sram_id.size != sram_bytes || rtc_id.size != rtc_bytes {
        return PairCopyOutcome::Failed(io::Error::new(io::ErrorKind::InvalidData, "save pair length changed"));
    }

    let (sram_tmp, sram_tmp_id, sram_crc, sram_sha, sram_edge) = match stage_file_in_dir(&mut sram_reader, sram_id, dst_dir, temp_prefix, true) {
        Ok(v) => v,
        Err(e) => return PairCopyOutcome::Failed(e),
    };
    let (rtc_tmp, rtc_tmp_id, rtc_crc, rtc_sha, rtc_edge) = match stage_file_in_dir(&mut rtc_reader, rtc_id, dst_dir, temp_prefix, true) {
        Ok(v) => v,
        Err(e) => {
            let _ = dst_dir.unlink_file(OsStr::new(&sram_tmp));
            return PairCopyOutcome::Failed(e);
        }
    };

    let (Some(sram_name_str), Some(rtc_name_str)) = (sram_dst_name.to_str(), rtc_dst_name.to_str()) else {
        let _ = dst_dir.unlink_file(OsStr::new(&sram_tmp));
        let _ = dst_dir.unlink_file(OsStr::new(&rtc_tmp));
        return PairCopyOutcome::Failed(io::Error::new(io::ErrorKind::InvalidInput, "non-UTF8 save name"));
    };

    // Persist durable pair journal BEFORE publishing either final filename.
    let journal = PairJournal {
        version: 1,
        sram_name: sram_name_str.to_string(),
        sram_tmp: sram_tmp.clone(),
        sram_sha256: sram_sha.clone(),
        sram_bytes,
        rtc_name: rtc_name_str.to_string(),
        rtc_tmp: rtc_tmp.clone(),
        rtc_sha256: rtc_sha.clone(),
        rtc_bytes,
    };
    let jname = pair_journal_name(stem);
    let jbytes = match serde_json::to_vec(&journal) {
        Ok(b) => b,
        Err(e) => {
            let _ = dst_dir.unlink_file(OsStr::new(&sram_tmp));
            let _ = dst_dir.unlink_file(OsStr::new(&rtc_tmp));
            return PairCopyOutcome::Failed(io::Error::other(e));
        }
    };
    let (jtmp, mut jfile, _) = match dst_dir.create_temp_file(".pocket-pair-j", 0o644) {
        Ok(v) => v,
        Err(e) => {
            let _ = dst_dir.unlink_file(OsStr::new(&sram_tmp));
            let _ = dst_dir.unlink_file(OsStr::new(&rtc_tmp));
            return PairCopyOutcome::Failed(e);
        }
    };
    let jwrite = (|| -> io::Result<()> {
        jfile.write_all(&jbytes)?;
        jfile.sync_all()?;
        drop(jfile);
        match dst_dir.rename_no_replace_within(OsStr::new(&jtmp), OsStr::new(&jname))? {
            PublishNoReplace::Published | PublishNoReplace::PublishedTempLeftBehind(_) => Ok(()),
            PublishNoReplace::AlreadyExists => Err(io::Error::from(io::ErrorKind::AlreadyExists)),
        }
    })();
    if let Err(e) = jwrite {
        let _ = dst_dir.unlink_file(OsStr::new(&jtmp));
        let _ = dst_dir.unlink_file(OsStr::new(&sram_tmp));
        let _ = dst_dir.unlink_file(OsStr::new(&rtc_tmp));
        return PairCopyOutcome::Failed(e);
    }
    if let Err(e) = sync_dirs_checked(dst_dir, created_ancestors) {
        let _ = dst_dir.unlink_file(OsStr::new(&jname));
        let _ = dst_dir.unlink_file(OsStr::new(&sram_tmp));
        let _ = dst_dir.unlink_file(OsStr::new(&rtc_tmp));
        return PairCopyOutcome::Failed(e);
    }

    #[cfg(test)]
    if let Some(hook) = BEFORE_PUBLISH.with(|h| h.borrow_mut().take()) {
        hook();
    }

    // Re-check all siblings right before first rename.
    for sib in siblings {
        match dst_dir.find_entry_ci(OsStr::new(sib)) {
            Ok(Some(_)) => {
                let _ = dst_dir.unlink_file(OsStr::new(&sram_tmp));
                let _ = dst_dir.unlink_file(OsStr::new(&rtc_tmp));
                let _ = dst_dir.unlink_file(OsStr::new(&jname));
                return PairCopyOutcome::Kept;
            }
            Ok(None) => {}
            Err(e) => {
                let _ = dst_dir.unlink_file(OsStr::new(&sram_tmp));
                let _ = dst_dir.unlink_file(OsStr::new(&rtc_tmp));
                let _ = dst_dir.unlink_file(OsStr::new(&jname));
                return PairCopyOutcome::Failed(e);
            }
        }
    }

    // 1. Publish SRAM.
    let sram_clean = match dst_dir.rename_no_replace_within(OsStr::new(&sram_tmp), sram_dst_name) {
        Ok(PublishNoReplace::Published) => true,
        Ok(PublishNoReplace::PublishedTempLeftBehind(_)) => false,
        Ok(PublishNoReplace::AlreadyExists) => {
            let _ = dst_dir.unlink_file(OsStr::new(&sram_tmp));
            let _ = dst_dir.unlink_file(OsStr::new(&rtc_tmp));
            let _ = dst_dir.unlink_file(OsStr::new(&jname));
            return PairCopyOutcome::Kept;
        }
        Err(e) => {
            let _ = dst_dir.unlink_file(OsStr::new(&sram_tmp));
            let _ = dst_dir.unlink_file(OsStr::new(&rtc_tmp));
            let _ = dst_dir.unlink_file(OsStr::new(&jname));
            return PairCopyOutcome::Failed(e);
        }
    };

    #[cfg(test)]
    if let Some(hook) = BEFORE_PAIR_SECOND.with(|h| h.borrow_mut().take()) {
        if hook() {
            // Simulate abrupt power cut: leave journal + sram + rtc_tmp on disk for recovery.
            return PairCopyOutcome::Failed(io::Error::new(io::ErrorKind::Interrupted, "simulated crash between pair publish"));
        }
    }

    // 2. Publish RTC.
    let rtc_clean = match dst_dir.rename_no_replace_within(OsStr::new(&rtc_tmp), rtc_dst_name) {
        Ok(PublishNoReplace::Published) => true,
        Ok(PublishNoReplace::PublishedTempLeftBehind(_)) => false,
        Ok(PublishNoReplace::AlreadyExists) => {
            // Roll back our SRAM only if it still matches our exact inode & SHA-256.
            if let Ok(Some(fid)) = file_matches_sha256(dst_dir, sram_dst_name, sram_bytes, &sram_sha) {
                if fid.same_inode(&sram_tmp_id) {
                    let _ = dst_dir.unlink_file(sram_dst_name);
                }
            }
            let _ = dst_dir.unlink_file(OsStr::new(&rtc_tmp));
            let _ = dst_dir.unlink_file(OsStr::new(&jname));
            let _ = dst_dir.sync_checked();
            return PairCopyOutcome::Kept;
        }
        Err(e) => {
            if let Ok(Some(fid)) = file_matches_sha256(dst_dir, sram_dst_name, sram_bytes, &sram_sha) {
                if fid.same_inode(&sram_tmp_id) {
                    let _ = dst_dir.unlink_file(sram_dst_name);
                }
            }
            let _ = dst_dir.unlink_file(OsStr::new(&rtc_tmp));
            let _ = dst_dir.unlink_file(OsStr::new(&jname));
            let _ = dst_dir.sync_checked();
            return PairCopyOutcome::Failed(e);
        }
    };

    let dir_synced = sync_dirs_checked(dst_dir, created_ancestors).is_ok();
    let _ = dst_dir.unlink_file(OsStr::new(&jname));
    let _ = dst_dir.sync_checked();

    let sram_fid = dst_dir.stat_entry(sram_dst_name).map(|s| FileId::from_stat(&s)).unwrap_or(sram_tmp_id);
    let rtc_fid = dst_dir.stat_entry(rtc_dst_name).map(|s| FileId::from_stat(&s)).unwrap_or(rtc_tmp_id);
    PairCopyOutcome::Copied {
        sram: PublishedFile {
            file_id: sram_fid,
            src_file_id: sram_id,
            bytes: sram_bytes,
            crc: sram_crc,
            sha256: sram_sha,
            edge_sha256: sram_edge,
            durable: dir_synced && sram_clean,
        },
        rtc: PublishedFile {
            file_id: rtc_fid,
            src_file_id: rtc_id,
            bytes: rtc_bytes,
            crc: rtc_crc,
            sha256: rtc_sha,
            edge_sha256: rtc_edge,
            durable: dir_synced && rtc_clean,
        },
    }
}

// ---- atomic PSP Save-ID directory publisher -----------------------------------------------------------------------------

#[cfg(unix)]
#[derive(Debug)]
pub(crate) enum PspDirCopyOutcome {
    Copied { files: Vec<(PathBuf, PublishedFile)> },
    AlreadyPresent,
    Failed(io::Error),
}

/// Stages an entire PSP `SAVEDATA/<ID>` folder into an exclusive temp directory, fsyncs and
/// Verifies that the PSP save slot on disk currently contains the exact planned file set
/// (exact paths, sizes, and — when `copied_ids` is supplied — unchanged `FileId` metadata for every copied file,
/// with no added, missing, unreadable, symlinked, or oversized entries since scanning).
#[cfg(unix)]
fn verify_psp_slot_complete(
    src_save_dir: &DirFd,
    expected: &[(PathBuf, u64)],
    copied_ids: Option<&[(PathBuf, FileId)]>,
) -> io::Result<()> {
    fn walk(
        dir: &DirFd,
        rel: &Path,
        depth: usize,
        visited: &mut HashSet<(u64, u64)>,
        found: &mut std::collections::BTreeMap<PathBuf, (u64, FileId)>,
    ) -> io::Result<()> {
        if depth > MAX_PSP_DEPTH {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "PSP save slot too deep"));
        }
        for entry in dir.read_all_entries()? {
            let Some(name) = entry.name.to_str() else {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 entry in PSP save slot"));
            };
            if crate::library::computer_litter(name) || name.starts_with('.') {
                continue;
            }
            let child_rel = rel.join(&entry.name);
            if entry.kind == EntryKind::Dir {
                let sub_fd = dir.open_subdir(&entry.name)?;
                if let Some(id) = dir_dev_ino(&sub_fd) {
                    if !visited.insert(id) {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "PSP save slot directory loop"));
                    }
                }
                walk(&sub_fd, &child_rel, depth + 1, visited, found)?;
            } else if entry.kind == EntryKind::File && entry.size <= MAX_SAVE_BYTES {
                let (_, id) = dir.open_file_read(&entry.name)?;
                if id.size > MAX_SAVE_BYTES {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "unsupported entry in PSP save slot"));
                }
                found.insert(child_rel, (id.size, id));
            } else {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "unsupported entry in PSP save slot"));
            }
        }
        Ok(())
    }

    let mut visited = HashSet::new();
    if let Some(id) = dir_dev_ino(src_save_dir) {
        visited.insert(id);
    }
    let mut found = std::collections::BTreeMap::new();
    walk(src_save_dir, Path::new(""), 0, &mut visited, &mut found)?;
    let want: std::collections::BTreeMap<PathBuf, u64> = expected.iter().map(|(p, sz)| (p.clone(), *sz)).collect();
    if found.len() != want.len() || found.iter().any(|(p, (sz, _))| want.get(p) != Some(sz)) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "PSP save slot changed since scan"));
    }
    if let Some(ids) = copied_ids {
        for (p, src_id) in ids {
            if found.get(p).map(|(_, id)| id) != Some(src_id) {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "PSP save slot changed since scan"));
            }
        }
    }
    Ok(())
}

/// verifies every file on disk, and publishes the whole Save-ID directory atomically via
/// `RENAME_NOREPLACE`. Never merges files into an existing Save-ID directory.
#[cfg(unix)]
pub(crate) fn copy_psp_savedir_in_dir(
    src_save_dir: &DirFd,
    dst_savedata_dir: &DirFd,
    created_ancestors: &[DirFd],
    save_id: &OsStr,
    rel_files: &[(PathBuf, u64)],
    temp_prefix: &str,
) -> PspDirCopyOutcome {
    match dst_savedata_dir.find_entry_ci(save_id) {
        Ok(Some(_)) => return PspDirCopyOutcome::AlreadyPresent,
        Ok(None) => {}
        Err(e) => return PspDirCopyOutcome::Failed(e),
    }

    let (stage_name, stage_dir) = match dst_savedata_dir.create_temp_dir(temp_prefix) {
        Ok(v) => v,
        Err(e) => return PspDirCopyOutcome::Failed(e),
    };

    let staged = (|| -> io::Result<Vec<(PathBuf, FileId, u64, u32, String, Option<String>)>> {
        verify_psp_slot_complete(src_save_dir, rel_files, None)?;
        let mut out = Vec::with_capacity(rel_files.len());
        let mut subdirs_to_sync: Vec<DirFd> = Vec::new();
        for (rel, expected_bytes) in rel_files {
            if !is_plain_relative(rel) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid PSP relative file"));
            }
            let (mut reader, src_id) = src_save_dir.open_rel_file_read(rel)?;
            if src_id.size != *expected_bytes || src_id.size > MAX_SAVE_BYTES {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "PSP save file size mismatch"));
            }
            let parent_rel = rel.parent().unwrap_or_else(|| Path::new(""));
            let file_name = rel.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing name"))?;
            let (target_sub, made) = stage_dir.ensure_rel_dir(parent_rel)?;
            subdirs_to_sync.extend(made);
            let (tmp_name, _tmp_id, crc, sha, edge) = stage_file_in_dir(&mut reader, src_id, &target_sub, ".psp-f", true)?;
            match target_sub.rename_no_replace_within(OsStr::new(&tmp_name), file_name)? {
                PublishNoReplace::Published | PublishNoReplace::PublishedTempLeftBehind(_) => {}
                PublishNoReplace::AlreadyExists => {
                    let _ = target_sub.unlink_file(OsStr::new(&tmp_name));
                    return Err(io::Error::from(io::ErrorKind::AlreadyExists));
                }
            }
            subdirs_to_sync.push(target_sub);
            out.push((rel.clone(), src_id, *expected_bytes, crc, sha, edge));
        }
        sync_dirs_checked(&stage_dir, &subdirs_to_sync)?;
        let copied_ids: Vec<(PathBuf, FileId)> = out.iter().map(|(rel, id, ..)| (rel.clone(), *id)).collect();
        verify_psp_slot_complete(src_save_dir, rel_files, Some(&copied_ids))?;
        Ok(out)
    })();

    let staged_files = match staged {
        Ok(f) => f,
        Err(e) => {
            let _ = dst_savedata_dir.remove_tree_entry(OsStr::new(&stage_name));
            return PspDirCopyOutcome::Failed(e);
        }
    };
    drop(stage_dir);

    #[cfg(test)]
    if let Some(hook) = BEFORE_PUBLISH.with(|h| h.borrow_mut().take()) {
        hook();
    }

    match dst_savedata_dir.rename_no_replace_within(OsStr::new(&stage_name), save_id) {
        Ok(PublishNoReplace::Published) => {
            let durable = sync_dirs_checked(dst_savedata_dir, created_ancestors).is_ok();
            let pub_dir = dst_savedata_dir.open_subdir(save_id).ok();
            let files = staged_files
                .into_iter()
                .map(|(rel, src_file_id, bytes, crc, sha256, edge_sha256)| {
                    let file_id = pub_dir
                        .as_ref()
                        .and_then(|d| d.open_rel_file_read(&rel).ok().map(|(_, id)| id))
                        .unwrap_or(FileId { dev: 0, ino: 0, size: bytes, mtime_sec: 0, mtime_nsec: 0, ctime_sec: 0, ctime_nsec: 0 });
                    (rel, PublishedFile { file_id, src_file_id, bytes, crc, sha256, edge_sha256, durable })
                })
                .collect();
            PspDirCopyOutcome::Copied { files }
        }
        Ok(PublishNoReplace::AlreadyExists) => {
            let _ = dst_savedata_dir.remove_tree_entry(OsStr::new(&stage_name));
            PspDirCopyOutcome::AlreadyPresent
        }
        Ok(PublishNoReplace::PublishedTempLeftBehind(_)) => {
            let _ = sync_dirs_checked(dst_savedata_dir, created_ancestors);
            let files = staged_files
                .into_iter()
                .map(|(rel, src_file_id, bytes, crc, sha256, edge_sha256)| {
                    (
                        rel,
                        PublishedFile {
                            file_id: FileId { dev: 0, ino: 0, size: bytes, mtime_sec: 0, mtime_nsec: 0, ctime_sec: 0, ctime_nsec: 0 },
                            src_file_id,
                            bytes,
                            crc,
                            sha256,
                            edge_sha256,
                            durable: false,
                        },
                    )
                })
                .collect();
            PspDirCopyOutcome::Copied { files }
        }
        Err(e) => {
            let _ = dst_savedata_dir.remove_tree_entry(OsStr::new(&stage_name));
            PspDirCopyOutcome::Failed(e)
        }
    }
}

/// Checks whether two PSP Save-ID directories have the exact same set of relative regular files
/// and byte-for-byte identical contents (via `DirFd`, never following symlinks).
#[cfg(unix)]
pub(crate) fn psp_dirs_identical(src_dir: &DirFd, dst_dir: &DirFd) -> bool {
    fn collect_tree(dir: &DirFd, rel: &Path, depth: usize, out: &mut BTreeMap<PathBuf, u64>) -> bool {
        if depth > MAX_PSP_DEPTH {
            return false;
        }
        let Ok(entries) = dir.read_all_entries() else { return false };
        for e in entries {
            let Some(name) = e.name.to_str() else { return false };
            if crate::library::computer_litter(name) || name.starts_with('.') {
                continue;
            }
            let child_rel = rel.join(&e.name);
            match e.kind {
                EntryKind::Symlink | EntryKind::Other => return false,
                EntryKind::Dir => {
                    let Ok(sub) = dir.open_subdir(&e.name) else { return false };
                    if !collect_tree(&sub, &child_rel, depth + 1, out) {
                        return false;
                    }
                }
                EntryKind::File => {
                    out.insert(child_rel, e.size);
                }
            }
        }
        true
    }
    let (mut src_files, mut dst_files) = (BTreeMap::new(), BTreeMap::new());
    if !collect_tree(src_dir, Path::new(""), 0, &mut src_files) || !collect_tree(dst_dir, Path::new(""), 0, &mut dst_files) {
        return false;
    }
    if src_files != dst_files {
        return false;
    }
    for rel in src_files.keys() {
        let Ok((sf, sid)) = src_dir.open_rel_file_read(rel) else { return false };
        let Ok((df, did)) = dst_dir.open_rel_file_read(rel) else { return false };
        if !same_open_files(sf, sid, df, did) {
            return false;
        }
    }
    true
}

// ---- scanning separate save folders via DirFd ---------------------------------------------------------------------------

#[cfg(unix)]
struct CandidateSave {
    prio: u8,
    copy: PlannedCopy,
    src_base: PathBuf,
    src_base_id: DirId,
    src_rel: PathBuf,
    src_dir_id: DirId,
}

#[cfg(unix)]
#[derive(Default)]
struct SourceFolderCandidates {
    srams: Vec<CandidateSave>,
    rtcs: Vec<CandidateSave>,
}

#[cfg(unix)]
struct SaveUnitBucket {
    game: ShelfGame,
    dst_dir: PathBuf,
    stem: String,
    /// Candidates grouped strictly by their source directory `(src_base, src_dir_rel)` so SRAM
    /// and RTC are never paired across different source directories and duplicate differing saves
    /// are always surfaced as conflicts rather than silently dropped.
    folders: BTreeMap<(PathBuf, PathBuf), SourceFolderCandidates>,
}

#[cfg(unix)]
fn same_candidate_files(a: &CandidateSave, b: &CandidateSave) -> bool {
    let (Some(fa_name), Some(fb_name)) = (a.src_rel.file_name(), b.src_rel.file_name()) else {
        return false;
    };
    let Ok(dir_a) = DirFd::open_verified_subdir(
        &a.src_base,
        a.src_base_id,
        a.src_rel.parent().unwrap_or_else(|| Path::new("")),
        a.src_dir_id,
        true,
    ) else {
        return false;
    };
    let Ok(dir_b) = DirFd::open_verified_subdir(
        &b.src_base,
        b.src_base_id,
        b.src_rel.parent().unwrap_or_else(|| Path::new("")),
        b.src_dir_id,
        true,
    ) else {
        return false;
    };
    let Ok((fa, ida)) = dir_a.open_file_read(fa_name) else { return false };
    let Ok((fb, idb)) = dir_b.open_file_read(fb_name) else { return false };
    same_open_files(fa, ida, fb, idb)
}

#[cfg(unix)]
fn same_dst_name(a: &Path, b: &Path) -> bool {
    match (a.file_name().and_then(|n| n.to_str()), b.file_name().and_then(|n| n.to_str())) {
        (Some(x), Some(y)) => x.eq_ignore_ascii_case(y),
        _ => a.file_name() == b.file_name(),
    }
}

/// Resolves all candidates in one source folder for a single role (SRAM or RTC). Returns
/// `Ok(None)` when empty, `Ok(Some(chosen))` when all candidates are byte-for-byte identical, or
/// `Err(())` when two candidates differ.
#[cfg(unix)]
fn resolve_single_role(mut cands: Vec<CandidateSave>) -> Result<Option<CandidateSave>, Vec<CandidateSave>> {
    if cands.is_empty() {
        return Ok(None);
    }
    if cands.len() == 1 {
        return Ok(cands.pop());
    }
    for other in &cands[1..] {
        if !same_dst_name(&cands[0].copy.dst, &other.copy.dst) || !same_candidate_files(&cands[0], other) {
            return Err(cands);
        }
    }
    cands.sort_by(|a, b| b.prio.cmp(&a.prio).then_with(|| a.copy.src.cmp(&b.copy.src)));
    Ok(Some(cands.remove(0)))
}

#[cfg(unix)]
fn resolve_source_unit(
    folders: BTreeMap<(PathBuf, PathBuf), SourceFolderCandidates>,
) -> Result<(Option<CandidateSave>, Option<CandidateSave>), Vec<PlannedCopy>> {
    let mut all_copies: Vec<PlannedCopy> = Vec::new();
    let mut resolved_units: Vec<(Option<CandidateSave>, Option<CandidateSave>)> = Vec::new();
    let mut conflict = false;

    for folder in folders.into_values() {
        for c in folder.srams.iter().chain(folder.rtcs.iter()) {
            all_copies.push(c.copy.clone());
        }
        let sram = match resolve_single_role(folder.srams) {
            Ok(v) => v,
            Err(_) => {
                conflict = true;
                None
            }
        };
        let rtc = match resolve_single_role(folder.rtcs) {
            Ok(v) => v,
            Err(_) => {
                conflict = true;
                None
            }
        };
        if sram.is_some() || rtc.is_some() {
            resolved_units.push((sram, rtc));
        }
    }

    if conflict {
        return Err(all_copies);
    }
    if resolved_units.is_empty() {
        return Ok((None, None));
    }
    if resolved_units.len() > 1 {
        let any_sram = resolved_units.iter().any(|(s, _)| s.is_some());
        if any_sram && resolved_units.iter().any(|(s, r)| s.is_none() && r.is_some()) {
            // Never pair an orphan RTC from one folder with an SRAM from another folder.
            return Err(all_copies);
        }
        let sram_ref = resolved_units.iter().find_map(|(s, _)| s.as_ref());
        let rtc_ref = resolved_units.iter().find_map(|(_, r)| r.as_ref());
        for (other_sram, other_rtc) in &resolved_units {
            if let (Some(a), Some(b)) = (sram_ref, other_sram.as_ref()) {
                if !same_dst_name(&a.copy.dst, &b.copy.dst) || !same_candidate_files(a, b) {
                    return Err(all_copies);
                }
            }
            if let (Some(a), Some(b)) = (rtc_ref, other_rtc.as_ref()) {
                if !same_candidate_files(a, b) {
                    return Err(all_copies);
                }
            }
        }
        // Prefer a folder that holds the complete SRAM+RTC pair over a lone identical SRAM.
        if let Some(pos) = resolved_units.iter().position(|(s, r)| s.is_some() && r.is_some()) {
            return Ok(resolved_units.remove(pos));
        }
    }
    Ok(resolved_units.remove(0))
}

/// Scan separate save folders on the card and build a non-destructive copy plan.
pub fn scan(roms_root: &Path, card_root: Option<&Path>, games: &[ShelfGame]) -> ScanResult {
    let mut bases: Vec<PathBuf> = Vec::new();
    let mut extra_dst_roots: Vec<PathBuf> = Vec::new();
    if let Some(card) = card_root {
        bases.push(card.to_path_buf());
        extra_dst_roots.push(card.to_path_buf());
    }
    if let Some(parent) = roms_root.parent() {
        if !bases.contains(&parent.to_path_buf()) {
            bases.push(parent.to_path_buf());
        }
    }
    if !bases.contains(&roms_root.to_path_buf()) {
        bases.push(roms_root.to_path_buf());
    }
    scan_in_with_dst_roots(&bases, &extra_dst_roots, roms_root, games)
}

/// [`scan`] with the folders whose `saves` and `PSP` folders are read named by the caller (`sd_import`: only the other
/// card's own folders, never what sits beside it). `roms_root` is where a PSP save folder goes when no PSP game names one.
pub fn scan_in(bases: &[PathBuf], roms_root: &Path, games: &[ShelfGame]) -> ScanResult {
    scan_in_with_dst_roots(bases, &[], roms_root, games)
}

/// [`scan_in`] with additional verified library destination roots (such as a mounted second-slot
/// games card) anchored alongside `library::library_roots(roms_root)`.
pub(crate) fn scan_in_with_dst_roots(
    bases: &[PathBuf],
    extra_dst_roots: &[PathBuf],
    roms_root: &Path,
    games: &[ShelfGame],
) -> ScanResult {
    #[cfg(not(unix))]
    {
        let _ = (bases, extra_dst_roots, roms_root, games);
        ScanResult::default()
    }
    #[cfg(unix)]
    {
        scan_in_unix(bases, extra_dst_roots, roms_root, games)
    }
}

#[cfg(unix)]
fn dir_dev_ino(dir: &DirFd) -> Option<(u64, u64)> {
    dir.stat().ok().map(|st| (st.st_dev as u64, st.st_ino as u64))
}

#[cfg(unix)]
fn same_dir_path(
    src_dir: &DirFd,
    dst_dir_path: &Path,
    known_dst_roots: &[(PathBuf, DirFd, DirId)],
) -> bool {
    let Some(anchored) = anchor_dst_dir(dst_dir_path, known_dst_roots) else { return false };
    let Some(dst_id) = anchored.dir_id else { return false };
    src_dir.dir_id().ok().is_some_and(|src_id| src_id == dst_id)
}

/// Every `SAVEDATA` folder of a `psp` folder, by its path below it. The folder is a memory stick's `PSP` itself
/// (`PSP/SAVEDATA`), or the system's games folder with the stick in it: `psp/PSP/SAVEDATA` (standalone PPSSPP and pocket-core,
/// `hostsys::psp_memory_stick`), or a whole stick in `psp/ppsspp` (dArkOS; only on another card: in this device's own games
/// folder it is the stick in use). Names in any case.
#[cfg(unix)]
fn psp_savedata_dirs(psp: &DirFd, other_card: bool) -> Vec<(PathBuf, DirFd)> {
    fn subdirs(dir: &DirFd, wanted: &str) -> Vec<(PathBuf, DirFd)> {
        let entries = dir.read_entries().unwrap_or_default();
        let named = entries.into_iter().filter(|e| e.kind == EntryKind::Dir && e.name.to_str().is_some_and(|n| n.eq_ignore_ascii_case(wanted)));
        named.filter_map(|e| Some((PathBuf::from(&e.name), dir.open_subdir(&e.name).ok()?))).collect()
    }
    let mut out = Vec::new();
    let places = [&["savedata"][..], &["psp", "savedata"], &["ppsspp", "psp", "savedata"]];
    for path in &places[..if other_card { 3 } else { 2 }] {
        let mut dirs: Vec<(PathBuf, DirFd)> = subdirs(psp, path[0]);
        for name in &path[1..] {
            dirs = dirs.iter().flat_map(|(rel, fd)| subdirs(fd, name).into_iter().map(|(n, sub)| (rel.join(n), sub))).collect();
        }
        out.extend(dirs);
    }
    out
}

#[cfg(unix)]
fn scan_in_unix(
    bases: &[PathBuf],
    extra_dst_roots: &[PathBuf],
    roms_root: &Path,
    games: &[ShelfGame],
) -> ScanResult {
    let mut dst_root_paths = crate::library::library_roots(roms_root);
    for p in extra_dst_roots {
        if !dst_root_paths.contains(p) {
            dst_root_paths.push(p.clone());
        }
    }
    let known_dst_roots = open_verified_roots(&dst_root_paths);

    let index = GameIndex::build(roms_root, games);
    let mut visited_dirs: HashSet<(u64, u64)> = HashSet::new();
    let mut seen_save_roots: HashSet<(u64, u64)> = HashSet::new();
    let mut seen_psp_roots: HashSet<(u64, u64)> = HashSet::new();

    let mut save_roots: Vec<(PathBuf, DirId, PathBuf, DirFd)> = Vec::new();
    let mut direct_psp_dirs: Vec<(PathBuf, DirId, PathBuf, DirFd)> = Vec::new();

    for base in bases {
        let Ok(base_fd) = DirFd::open_root_no_follow(base) else { continue };
        let Ok(base_id) = base_fd.dir_id() else { continue };
        let Ok(entries) = base_fd.read_entries() else { continue };
        for entry in entries {
            if entry.kind != EntryKind::Dir {
                continue;
            }
            let Some(name) = entry.name.to_str() else { continue };
            if name.eq_ignore_ascii_case("saves") {
                if let Ok(sub) = base_fd.open_subdir(&entry.name) {
                    if dir_dev_ino(&sub).is_none_or(|id| seen_save_roots.insert(id)) {
                        save_roots.push((base.clone(), base_id, PathBuf::from(&entry.name), sub));
                    }
                }
            } else if name.eq_ignore_ascii_case("psp") {
                if let Ok(psp_fd) = base_fd.open_subdir(&entry.name) {
                    for (rel, fd) in psp_savedata_dirs(&psp_fd, base != roms_root) {
                        if dir_dev_ino(&fd).is_none_or(|id| seen_psp_roots.insert(id)) {
                            direct_psp_dirs.push((base.clone(), base_id, Path::new(&entry.name).join(rel), fd));
                        }
                    }
                }
            }
        }
    }

    let mut buckets: BTreeMap<(PathBuf, String), SaveUnitBucket> = BTreeMap::new();
    let mut ambiguous: Vec<PlannedCopy> = Vec::new();
    let mut psp_units_map: BTreeMap<String, (PathBuf, DirId, PathBuf, DirId, PspSaveUnit)> = BTreeMap::new();
    let mut psp_conflicts: HashSet<String> = HashSet::new();

    for (base, base_id, rel, fd) in &save_roots {
        walk_save_tree_fd(
            base,
            *base_id,
            rel,
            fd,
            0,
            &known_dst_roots,
            &index,
            &mut visited_dirs,
            &mut buckets,
            &mut ambiguous,
            &mut psp_units_map,
            &mut psp_conflicts,
        );
    }

    for (base, base_id, rel, fd) in &direct_psp_dirs {
        if dir_dev_ino(fd).is_some_and(|id| !visited_dirs.insert(id)) {
            continue;
        }
        collect_psp_savedata_fd(
            base,
            *base_id,
            rel,
            fd,
            &known_dst_roots,
            &index,
            &mut visited_dirs,
            &mut psp_units_map,
            &mut psp_conflicts,
            &mut ambiguous,
        );
    }

    let mut result = ScanResult { ambiguous, ..Default::default() };

    // Finalize battery save units (SRAM / DS / SRAM+RTC atomically).
    for bucket in buckets.into_values() {
        let Some(anchored) = anchor_dst_dir(&bucket.dst_dir, &known_dst_roots) else { continue };
        let siblings = sibling_save_names(&bucket.game);

        let (resolved_sram, resolved_rtc) = match resolve_source_unit(bucket.folders) {
            Ok(pair) => pair,
            Err(conflicting) => {
                result.ambiguous.extend(conflicting);
                continue;
            }
        };

        // Strictly read-only inspection of any pending pair journal: never rename or delete during scan!
        let occupied_or_unclear = match anchored.dir_fd.as_ref() {
            Some(dfd) => {
                let pending_half = match inspect_pair_journal_in_dir(dfd, &bucket.stem) {
                    PairJournalPreview::WillRollBack(name)
                    | PairJournalPreview::WillRecoverForward(name) => Some(name),
                    PairJournalPreview::None | PairJournalPreview::Other => None,
                };
                let mut hit = None;
                let mut unclear = false;
                for sib in &siblings {
                    match dfd.find_entry_ci(OsStr::new(sib)) {
                        Ok(Some(found)) => {
                            let is_pending_half = pending_half.as_deref().is_some_and(|half| {
                                found
                                    .name
                                    .to_str()
                                    .is_some_and(|n| n.eq_ignore_ascii_case(half))
                            });
                            if !is_pending_half && hit.is_none() {
                                hit = Some(bucket.dst_dir.join(found.name));
                            }
                        }
                        Ok(None) => {}
                        Err(_) => {
                            unclear = true;
                            break;
                        }
                    }
                }
                if unclear {
                    Some(None)
                } else {
                    hit.map(Some)
                }
            }
            None => None,
        };

        if let Some(existing_path) = occupied_or_unclear {
            // Destination unit is already occupied or unclear: keep the whole unit untouched!
            if let Some(cand) = resolved_sram {
                let dst = existing_path.clone().unwrap_or(cand.copy.dst);
                result.present.push(PlannedCopy { src: cand.copy.src, dst, system: cand.copy.system });
                result.already_present += 1;
            }
            if let Some(cand) = resolved_rtc {
                let dst = existing_path.unwrap_or(cand.copy.dst);
                result.present.push(PlannedCopy { src: cand.copy.src, dst, system: cand.copy.system });
                result.already_present += 1;
            }
            continue;
        }

        match (resolved_sram, resolved_rtc) {
            (Some(sram), Some(rtc)) => {
                result.to_copy.push(sram.copy.clone());
                result.to_copy.push(rtc.copy.clone());
                result.units.push(PlannedUnit::SavePair {
                    sram: sram.copy,
                    sram_base: sram.src_base,
                    sram_base_id: sram.src_base_id,
                    sram_rel: sram.src_rel,
                    sram_dir_id: sram.src_dir_id,
                    rtc: rtc.copy,
                    rtc_base: rtc.src_base,
                    rtc_base_id: rtc.src_base_id,
                    rtc_rel: rtc.src_rel,
                    rtc_dir_id: rtc.src_dir_id,
                    dst_root: anchored.root,
                    dst_root_id: anchored.root_id,
                    dst_dir_rel: anchored.rel,
                    dst_dir_id: anchored.dir_id,
                    dst_existing_ancestor: anchored.existing_ancestor,
                    stem: bucket.stem,
                    siblings,
                });
            }
            (Some(sram), None) => {
                let dst_rel = anchored.rel.join(sram.copy.dst.file_name().unwrap_or_default());
                result.to_copy.push(sram.copy.clone());
                result.units.push(PlannedUnit::Single {
                    copy: sram.copy,
                    src_base: sram.src_base,
                    src_base_id: sram.src_base_id,
                    src_rel: sram.src_rel,
                    src_dir_id: sram.src_dir_id,
                    dst_root: anchored.root,
                    dst_root_id: anchored.root_id,
                    dst_rel,
                    dst_dir_id: anchored.dir_id,
                    dst_existing_ancestor: anchored.existing_ancestor,
                    stem: bucket.stem,
                    siblings,
                });
            }
            // Orphan `.rtc` without SRAM is never copied on its own.
            (None, Some(rtc)) => {
                result.present.push(rtc.copy);
                result.already_present += 1;
            }
            (None, None) => {}
        }
    }

    // Finalize PSP Save-ID directory units atomically.
    for (_, (src_base, src_base_id, src_dir_rel, src_dir_id, unit)) in psp_units_map {
        if unit.occupied {
            for f in &unit.files {
                result.present.push(f.clone());
            }
            result.already_present += 1;
            result.psp_units.push(unit);
            continue;
        }
        let Some(anchored) = anchor_dst_dir(&unit.dst_savedata, &known_dst_roots) else { continue };
        let mut rel_files = Vec::new();
        for f in &unit.files {
            if let Ok(rel) = f.src.strip_prefix(&unit.src_dir) {
                if is_plain_relative(rel) {
                    result.to_copy.push(f.clone());
                    rel_files.push((rel.to_path_buf(), f.clone()));
                }
            }
        }
        if !rel_files.is_empty() {
            result.units.push(PlannedUnit::PspDir {
                save_id: unit.save_id.clone(),
                src_base,
                src_base_id,
                src_dir_rel,
                src_dir_id,
                dst_root: anchored.root,
                dst_root_id: anchored.root_id,
                dst_savedata_rel: anchored.rel,
                dst_savedata_id: anchored.dir_id,
                dst_existing_ancestor: anchored.existing_ancestor,
                files: rel_files,
            });
            result.psp_units.push(unit);
        }
    }

    result
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
fn walk_save_tree_fd(
    base: &Path,
    base_id: DirId,
    rel: &Path,
    dir: &DirFd,
    depth: usize,
    known_dst_roots: &[(PathBuf, DirFd, DirId)],
    index: &GameIndex<'_>,
    visited_dirs: &mut HashSet<(u64, u64)>,
    buckets: &mut BTreeMap<(PathBuf, String), SaveUnitBucket>,
    ambiguous: &mut Vec<PlannedCopy>,
    psp_units: &mut BTreeMap<String, (PathBuf, DirId, PathBuf, DirId, PspSaveUnit)>,
    psp_conflicts: &mut HashSet<String>,
) {
    if depth > MAX_SAVE_ROOT_DEPTH {
        return;
    }
    if let Some(id) = dir_dev_ino(dir) {
        if !visited_dirs.insert(id) {
            return;
        }
    }

    let dir_name = rel.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let parent_name = rel.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("");

    if dir_name.eq_ignore_ascii_case("savedata") && parent_name.eq_ignore_ascii_case("psp") {
        collect_psp_savedata_fd(base, base_id, rel, dir, known_dst_roots, index, visited_dirs, psp_units, psp_conflicts, ambiguous);
        return;
    }

    let Ok(entries) = dir.read_entries() else { return };
    let mut files: Vec<(OsString, u64)> = Vec::new();
    let mut subdirs: Vec<OsString> = Vec::new();

    for entry in entries {
        if entry.kind == EntryKind::Symlink || entry.kind == EntryKind::Other {
            continue;
        }
        let Some(name) = entry.name.to_str() else { continue };
        if crate::library::computer_litter(name) || name.starts_with('.') {
            continue;
        }
        if entry.kind == EntryKind::Dir {
            if SKIP_DIRS.iter().any(|s| name.eq_ignore_ascii_case(s)) {
                continue;
            }
            subdirs.push(entry.name);
        } else if entry.kind == EntryKind::File {
            files.push((entry.name, entry.size));
        }
    }

    if depth >= 1 {
        let systems = systems_for_folder(dir_name);
        if !systems.is_empty() {
            for (fname, size) in &files {
                match_save_file_fd(base, base_id, rel, dir, fname, *size, &systems, known_dst_roots, index, buckets, ambiguous);
            }
        }
    }

    for sub in subdirs {
        if let Ok(sub_fd) = dir.open_subdir(&sub) {
            walk_save_tree_fd(base, base_id, &rel.join(&sub), &sub_fd, depth + 1, known_dst_roots, index, visited_dirs, buckets, ambiguous, psp_units, psp_conflicts);
        }
    }
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
fn match_save_file_fd(
    base: &Path,
    base_id: DirId,
    dir_rel: &Path,
    src_dir_fd: &DirFd,
    fname: &OsStr,
    size: u64,
    systems: &[String],
    known_dst_roots: &[(PathBuf, DirFd, DirId)],
    index: &GameIndex<'_>,
    buckets: &mut BTreeMap<(PathBuf, String), SaveUnitBucket>,
    ambiguous: &mut Vec<PlannedCopy>,
) {
    if size == 0 || size > MAX_SAVE_BYTES {
        return;
    }
    let Ok(src_dir_id) = src_dir_fd.dir_id() else { return };
    let src_rel = dir_rel.join(fname);
    if !is_plain_relative(&src_rel) {
        return;
    }
    let src_path = base.join(&src_rel);
    let Some(ext) = src_path.extension().and_then(|e| e.to_str()) else { return };
    let ext_lower = ext.to_ascii_lowercase();
    if !matches!(ext_lower.as_str(), "sav" | "srm" | "rtc" | "dsv" | "mcr") {
        return;
    }
    let Some(save_base) = src_path.file_stem().and_then(|s| s.to_str()) else { return };
    let game = match index.find_game(systems, save_base) {
        MatchResult::Unique(g) => g,
        MatchResult::Ambiguous => {
            ambiguous.push(PlannedCopy {
                src: src_path,
                dst: PathBuf::new(),
                system: systems.first().cloned().unwrap_or_default(),
            });
            return;
        }
        MatchResult::None => return,
    };
    let Some((dst, _)) = target_for_save(game, &ext_lower) else { return };
    let Some(dst_dir) = dst.parent() else { return };

    // Invariant 4: never self-match files that already live beside the ROM.
    if same_dir_path(src_dir_fd, dst_dir, known_dst_roots) {
        return;
    }

    let Some(stem) = game.path.file_stem().and_then(|s| s.to_str()) else { return };
    let key = (dst_dir.to_path_buf(), stem.to_ascii_lowercase());
    let bucket = buckets.entry(key).or_insert_with(|| SaveUnitBucket {
        game: game.clone(),
        dst_dir: dst_dir.to_path_buf(),
        stem: stem.to_string(),
        folders: BTreeMap::new(),
    });

    let prio = source_priority(&ext_lower, is_ds_system(&game.system));
    let cand = CandidateSave {
        prio,
        copy: PlannedCopy { src: src_path, dst, system: game.system.clone() },
        src_base: base.to_path_buf(),
        src_base_id: base_id,
        src_rel,
        src_dir_id,
    };
    let folder = bucket.folders.entry((base.to_path_buf(), dir_rel.to_path_buf())).or_default();
    if ext_lower == "rtc" {
        folder.rtcs.push(cand);
    } else {
        folder.srams.push(cand);
    }
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
fn collect_psp_savedata_fd(
    base: &Path,
    base_id: DirId,
    rel: &Path,
    src_savedata_fd: &DirFd,
    known_dst_roots: &[(PathBuf, DirFd, DirId)],
    index: &GameIndex<'_>,
    visited_dirs: &mut HashSet<(u64, u64)>,
    psp_units: &mut BTreeMap<String, (PathBuf, DirId, PathBuf, DirId, PspSaveUnit)>,
    psp_conflicts: &mut HashSet<String>,
    ambiguous: &mut Vec<PlannedCopy>,
) {
    let Some(psp_dir) = &index.psp_dir else { return };
    let dst_savedata = psp_dir.join("PSP").join("SAVEDATA");

    if same_dir_path(src_savedata_fd, &dst_savedata, known_dst_roots) {
        return;
    }

    let dst_savedata_anchored = anchor_dst_dir(&dst_savedata, known_dst_roots);

    let Ok(entries) = src_savedata_fd.read_entries() else { return };
    for entry in entries {
        if entry.kind != EntryKind::Dir {
            continue;
        }
        let Some(save_id) = entry.name.to_str() else { continue };
        if crate::library::computer_litter(save_id) || save_id.starts_with('.') {
            continue;
        }
        let Ok(slot_fd) = src_savedata_fd.open_subdir(&entry.name) else { continue };
        let Ok(slot_dir_id) = slot_fd.dir_id() else { continue };
        if !visited_dirs.insert((slot_dir_id.dev, slot_dir_id.ino)) {
            continue;
        }
        let save_id_key = save_id.to_ascii_lowercase();

        let src_slot_rel = rel.join(&entry.name);
        let src_slot_path = base.join(&src_slot_rel);
        let dst_slot_path = dst_savedata.join(save_id);

        let mut files = Vec::new();
        let whole = collect_psp_slot_files(&slot_fd, Path::new(""), &src_slot_path, &dst_slot_path, 1, visited_dirs, &mut files);
        if files.is_empty() {
            continue;
        }
        // A slot that can't be read whole is left where it is: half of one here would be a broken save, and the slot would
        // count as taken for every later import.
        if !whole {
            eprintln!("save import: {} can't be read whole, left out", src_slot_path.display());
            ambiguous.extend(files);
            continue;
        }

        if psp_conflicts.contains(&save_id_key) {
            ambiguous.extend(files);
            continue;
        }
        if let Some((prev_base, prev_base_id, prev_rel, prev_dir_id, _)) = psp_units.get(&save_id_key) {
            let identical = DirFd::open_verified_subdir(prev_base, *prev_base_id, prev_rel, *prev_dir_id, true)
                .ok()
                .is_some_and(|prev_fd| psp_dirs_identical(&prev_fd, &slot_fd));
            if !identical {
                psp_conflicts.insert(save_id_key.clone());
                if let Some((_, _, _, _, prev_unit)) = psp_units.remove(&save_id_key) {
                    ambiguous.extend(prev_unit.files);
                }
                ambiguous.extend(files);
            }
            continue;
        }

        let occupied = match &dst_savedata_anchored {
            Some(a) => match a.dir_fd.as_ref() {
                Some(dfd) => match dfd.find_entry_ci(&entry.name) {
                    Ok(Some(_)) => true,
                    Ok(None) => false,
                    Err(_) => true,
                },
                None => false,
            },
            // Destination ancestor is a symlink or unreadable -> treat as occupied/blocked!
            None => true,
        };

        psp_units.insert(
            save_id_key,
            (
                base.to_path_buf(),
                base_id,
                src_slot_rel,
                slot_dir_id,
                PspSaveUnit {
                    save_id: save_id.to_string(),
                    src_dir: src_slot_path,
                    dst_savedata: dst_savedata.clone(),
                    files,
                    occupied,
                },
            ),
        );
    }
}

/// The files of a PSP save's slot folder. False when one of them can't be taken along (unreadable, a link, too large, too
/// deep): then the slot is not whole. What a computer leaves in a folder is no part of the save.
#[cfg(unix)]
fn collect_psp_slot_files(
    dir: &DirFd,
    rel: &Path,
    src_slot_root: &Path,
    dst_slot_root: &Path,
    depth: usize,
    visited_dirs: &mut HashSet<(u64, u64)>,
    out: &mut Vec<PlannedCopy>,
) -> bool {
    if depth > MAX_PSP_DEPTH {
        return false;
    }
    let Ok(entries) = dir.read_all_entries() else { return false };
    let mut whole = true;
    for entry in entries {
        let Some(name) = entry.name.to_str() else {
            whole = false;
            continue;
        };
        if crate::library::computer_litter(name) || name.starts_with('.') {
            continue;
        }
        let child_rel = rel.join(&entry.name);
        if entry.kind == EntryKind::Dir {
            whole &= dir.open_subdir(&entry.name).is_ok_and(|sub_fd| {
                dir_dev_ino(&sub_fd).is_none_or(|id| visited_dirs.insert(id))
                    && collect_psp_slot_files(&sub_fd, &child_rel, src_slot_root, dst_slot_root, depth + 1, visited_dirs, out)
            });
        } else if entry.kind == EntryKind::File && entry.size <= MAX_SAVE_BYTES && dir.open_file_read(&entry.name).is_ok() {
            out.push(PlannedCopy {
                src: src_slot_root.join(&child_rel),
                dst: dst_slot_root.join(&child_rel),
                system: "psp".to_string(),
            });
        } else {
            whole = false;
        }
    }
    whole
}

/// Apply a copy plan safely: strictly copy (never move/delete originals), handle-relative without
/// following symlinks, atomic per unit (SRAM+RTC journaled pair, PSP Save-ID directory publish),
/// and never overwrite any existing file or mix generations.
pub fn apply(plan: &ScanResult) -> ImportReport {
    #[cfg(not(unix))]
    {
        let _ = plan;
        ImportReport { copied: 0, already_present: plan.already_present, failed: 0 }
    }
    #[cfg(unix)]
    {
        apply_unix(plan)
    }
}

#[cfg(unix)]
fn apply_unix(plan: &ScanResult) -> ImportReport {
    let mut report = ImportReport {
        copied: 0,
        already_present: plan.already_present,
        failed: 0,
    };

    for unit in &plan.units {
        match unit {
            PlannedUnit::Single {
                copy,
                src_base,
                src_base_id,
                src_rel,
                src_dir_id,
                dst_root,
                dst_root_id,
                dst_rel,
                dst_dir_id,
                dst_existing_ancestor,
                stem,
                siblings,
            } => {
                let src_parent_rel = src_rel.parent().unwrap_or_else(|| Path::new(""));
                let Some(src_fname) = src_rel.file_name() else {
                    report.failed += 1;
                    continue;
                };
                let Ok(src_dir_fd) = DirFd::open_verified_subdir(
                    src_base,
                    *src_base_id,
                    src_parent_rel,
                    *src_dir_id,
                    true,
                ) else {
                    report.failed += 1;
                    continue;
                };
                let Some(dst_name) = dst_rel.file_name() else {
                    report.failed += 1;
                    continue;
                };
                let dst_parent_rel = dst_rel.parent().unwrap_or_else(|| Path::new(""));
                let Ok((dst_dir_fd, created)) = DirFd::open_or_ensure_verified_dst(
                    dst_root,
                    *dst_root_id,
                    dst_parent_rel,
                    *dst_dir_id,
                    dst_existing_ancestor.as_ref(),
                ) else {
                    report.failed += 1;
                    continue;
                };
                if dst_dir_fd.dir_id().ok().is_some_and(|did| did == *src_dir_id) {
                    report.already_present += 1;
                    continue;
                }
                let Ok((_, src_id)) = src_dir_fd.open_file_read(src_fname) else {
                    report.failed += 1;
                    continue;
                };
                if src_id.size == 0 || src_id.size > MAX_SAVE_BYTES {
                    report.failed += 1;
                    continue;
                }
                // Journal recovery runs only during confirmed apply, never during read-only scan.
                let _ = recover_pair_journal_in_dir(&dst_dir_fd, stem);
                match copy_single_file_in_dir(
                    &src_dir_fd,
                    Path::new(src_fname),
                    src_id.size,
                    &dst_dir_fd,
                    &created,
                    dst_name,
                    ".pocket-import",
                    true,
                    siblings,
                ) {
                    FileCopyOutcome::Copied(p) if p.durable => report.copied += 1,
                    FileCopyOutcome::Copied(_) => report.failed += 1,
                    FileCopyOutcome::Same | FileCopyOutcome::Kept => report.already_present += 1,
                    FileCopyOutcome::Failed(_) => report.failed += 1,
                }
                let _ = copy;
            }
            PlannedUnit::SavePair {
                sram,
                sram_base,
                sram_base_id,
                sram_rel,
                sram_dir_id,
                rtc,
                rtc_base,
                rtc_base_id,
                rtc_rel,
                rtc_dir_id,
                dst_root,
                dst_root_id,
                dst_dir_rel,
                dst_dir_id,
                dst_existing_ancestor,
                stem,
                siblings,
            } => {
                let sram_parent_rel = sram_rel.parent().unwrap_or_else(|| Path::new(""));
                let rtc_parent_rel = rtc_rel.parent().unwrap_or_else(|| Path::new(""));
                let (Some(sram_fname), Some(rtc_fname)) = (sram_rel.file_name(), rtc_rel.file_name()) else {
                    report.failed += 2;
                    continue;
                };
                let (Ok(sram_dir_fd), Ok(rtc_dir_fd), Ok((dst_dir_fd, created))) = (
                    DirFd::open_verified_subdir(sram_base, *sram_base_id, sram_parent_rel, *sram_dir_id, true),
                    DirFd::open_verified_subdir(rtc_base, *rtc_base_id, rtc_parent_rel, *rtc_dir_id, true),
                    DirFd::open_or_ensure_verified_dst(
                        dst_root,
                        *dst_root_id,
                        dst_dir_rel,
                        *dst_dir_id,
                        dst_existing_ancestor.as_ref(),
                    ),
                ) else {
                    report.failed += 2;
                    continue;
                };
                if dst_dir_fd
                    .dir_id()
                    .ok()
                    .is_some_and(|did| did == *sram_dir_id || did == *rtc_dir_id)
                {
                    report.already_present += 2;
                    continue;
                }
                let (Ok((_, sram_id)), Ok((_, rtc_id))) = (
                    sram_dir_fd.open_file_read(sram_fname),
                    rtc_dir_fd.open_file_read(rtc_fname),
                ) else {
                    report.failed += 2;
                    continue;
                };
                if sram_id.size == 0 || sram_id.size > MAX_SAVE_BYTES || rtc_id.size == 0 || rtc_id.size > MAX_SAVE_BYTES {
                    report.failed += 2;
                    continue;
                }
                let (Some(sram_name), Some(rtc_name)) = (sram.dst.file_name(), rtc.dst.file_name()) else {
                    report.failed += 2;
                    continue;
                };
                match copy_save_pair_in_dir(
                    &sram_dir_fd,
                    Path::new(sram_fname),
                    sram_id.size,
                    &rtc_dir_fd,
                    Path::new(rtc_fname),
                    rtc_id.size,
                    &dst_dir_fd,
                    &created,
                    sram_name,
                    rtc_name,
                    stem,
                    siblings,
                    ".pocket-import",
                ) {
                    PairCopyOutcome::Copied { sram, rtc } if sram.durable && rtc.durable => report.copied += 2,
                    PairCopyOutcome::Copied { .. } => report.failed += 2,
                    PairCopyOutcome::Same | PairCopyOutcome::Kept => report.already_present += 2,
                    PairCopyOutcome::Failed(_) => report.failed += 2,
                }
            }
            PlannedUnit::PspDir {
                save_id,
                src_base,
                src_base_id,
                src_dir_rel,
                src_dir_id,
                dst_root,
                dst_root_id,
                dst_savedata_rel,
                dst_savedata_id,
                dst_existing_ancestor,
                files,
            } => {
                let (Ok(src_slot_fd), Ok((dst_savedata_fd, created))) = (
                    DirFd::open_verified_subdir(src_base, *src_base_id, src_dir_rel, *src_dir_id, true),
                    DirFd::open_or_ensure_verified_dst(
                        dst_root,
                        *dst_root_id,
                        dst_savedata_rel,
                        *dst_savedata_id,
                        dst_existing_ancestor.as_ref(),
                    ),
                ) else {
                    report.failed += files.len();
                    continue;
                };
                if dst_savedata_fd.dir_id().ok().is_some_and(|did| did == *src_dir_id) {
                    report.already_present += 1;
                    continue;
                }
                let mut rel_sizes = Vec::with_capacity(files.len());
                // The slot is still the one the scan saw: whole, and with the same files.
                let mut now = Vec::new();
                let mut ok_sizes = collect_psp_slot_files(&src_slot_fd, Path::new(""), Path::new(""), Path::new(""), 1, &mut HashSet::new(), &mut now)
                    && now.len() == files.len()
                    && now.iter().all(|f| files.iter().any(|(rel, _)| *rel == f.src));
                for (rel, _) in files {
                    match src_slot_fd.open_rel_file_read(rel) {
                        Ok((_, id)) if id.size <= MAX_SAVE_BYTES => rel_sizes.push((rel.clone(), id.size)),
                        _ => {
                            ok_sizes = false;
                            break;
                        }
                    }
                }
                if !ok_sizes {
                    report.failed += files.len();
                    continue;
                }
                match copy_psp_savedir_in_dir(
                    &src_slot_fd,
                    &dst_savedata_fd,
                    &created,
                    OsStr::new(save_id),
                    &rel_sizes,
                    ".pocket-import-psp",
                ) {
                    PspDirCopyOutcome::Copied { files: copied_files } => {
                        if copied_files.iter().all(|(_, f)| f.durable) {
                            report.copied += copied_files.len();
                        } else {
                            report.failed += copied_files.len();
                        }
                    }
                    PspDirCopyOutcome::AlreadyPresent => report.already_present += 1,
                    PspDirCopyOutcome::Failed(_) => report.failed += files.len(),
                }
            }
        }
    }

    report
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
    use std::fs;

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
    fn existing_sram_blocks_source_rtc_from_mixing_generations() {
        let card = TempCard::new("no-mix-rtc");
        let rom = card.put("roms/gbc/Pokemon Crystal.gbc", b"rom");
        card.put("roms/gbc/Pokemon Crystal.srm", b"player-existing-sram");
        card.put("Saves/GBC/Pokemon Crystal.sav", b"card-old-sram");
        card.put("Saves/GBC/Pokemon Crystal.rtc", b"card-old-rtc");

        let games = vec![ShelfGame { system: "gbc".into(), path: rom }];
        let report = import_from_card(&card.roms(), Some(&card.root), &games);

        assert_eq!(report.copied, 0);
        assert!(report.already_present >= 1);
        assert_eq!(fs::read(card.root.join("roms/gbc/Pokemon Crystal.srm")).unwrap(), b"player-existing-sram");
        assert!(!card.root.join("roms/gbc/Pokemon Crystal.rtc").exists(), "source RTC must never be paired with existing SRAM");
    }

    #[test]
    fn existing_rtc_blocks_source_sram_from_mixing_generations() {
        let card = TempCard::new("no-mix-sram");
        let rom = card.put("roms/gbc/Pokemon Crystal.gbc", b"rom");
        card.put("roms/gbc/Pokemon Crystal.rtc", b"player-existing-rtc");
        card.put("Saves/GBC/Pokemon Crystal.sav", b"card-old-sram");

        let games = vec![ShelfGame { system: "gbc".into(), path: rom }];
        let report = import_from_card(&card.roms(), Some(&card.root), &games);

        assert_eq!(report.copied, 0);
        assert!(!card.root.join("roms/gbc/Pokemon Crystal.srm").exists(), "source SRAM must never be paired with existing RTC");
    }

    #[cfg(unix)]
    #[test]
    fn pair_journal_recovers_forward_and_rolls_back_incomplete_pair() {
        let card = TempCard::new("pair-recover");
        let rom = card.put("roms/gbc/Pokemon Crystal.gbc", b"rom");
        card.put("Saves/GBC/Pokemon Crystal.sav", b"crystal-sav");
        card.put("Saves/GBC/Pokemon Crystal.rtc", b"crystal-rtc");
        let games = vec![ShelfGame { system: "gbc".into(), path: rom }];
        let plan = scan(&card.roms(), Some(&card.root), &games);

        // Simulate abrupt power cut right after SRAM publish and before RTC publish.
        set_before_pair_second_hook(Some(Box::new(|| true)));
        let crashed = apply(&plan);
        assert_eq!(crashed.copied, 0);
        assert!(card.root.join("roms/gbc/Pokemon Crystal.srm").exists());
        assert!(!card.root.join("roms/gbc/Pokemon Crystal.rtc").exists());

        // Before game start, recovery completes the pair forward from the verified temp file!
        let rec = recover_pair_journal(
            &card.root.join("roms/gbc/Pokemon Crystal.srm"),
            &card.root.join("roms/gbc/Pokemon Crystal.rtc"),
        )
        .unwrap();
        assert_eq!(rec, PairRecovery::RecoveredForward);
        assert_eq!(fs::read(card.root.join("roms/gbc/Pokemon Crystal.srm")).unwrap(), b"crystal-sav");
        assert_eq!(fs::read(card.root.join("roms/gbc/Pokemon Crystal.rtc")).unwrap(), b"crystal-rtc");

        // Now test rollback when rtc temp is lost/damaged before recovery: half-published SRAM is removed.
        let card2 = TempCard::new("pair-rollback");
        let rom2 = card2.put("roms/gbc/Pokemon Gold.gbc", b"rom");
        card2.put("Saves/GBC/Pokemon Gold.sav", b"gold-sav");
        card2.put("Saves/GBC/Pokemon Gold.rtc", b"gold-rtc");
        let plan2 = scan(&card2.roms(), Some(&card2.root), &[ShelfGame { system: "gbc".into(), path: rom2 }]);
        set_before_pair_second_hook(Some(Box::new(|| true)));
        let _ = apply(&plan2);
        // Remove all temp files to simulate corrupted/missing rtc temp.
        for e in fs::read_dir(card2.root.join("roms/gbc")).unwrap().flatten() {
            if e.file_name().to_string_lossy().ends_with(".tmp") {
                fs::remove_file(e.path()).unwrap();
            }
        }
        let rec2 = recover_pair_journal(
            &card2.root.join("roms/gbc/Pokemon Gold.srm"),
            &card2.root.join("roms/gbc/Pokemon Gold.rtc"),
        )
        .unwrap();
        assert_eq!(rec2, PairRecovery::RolledBack);
        assert!(!card2.root.join("roms/gbc/Pokemon Gold.srm").exists());
        assert!(!card2.root.join("roms/gbc/Pokemon Gold.rtc").exists());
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
    fn ds_existing_sav_blocks_dsv_and_existing_dsv_blocks_sav() {
        let card = TempCard::new("nds-alt");
        let rom1 = card.put("roms/nds/Mario Kart DS.nds", b"rom1");
        let rom2 = card.put("roms/nds/New Super Mario Bros.nds", b"rom2");
        card.put("roms/nds/Mario Kart DS.sav", b"existing-sav");
        card.put("roms/nds/New Super Mario Bros.dsv", b"existing-dsv");
        card.put("saves/nds/Mario Kart DS.dsv", b"card-dsv");
        card.put("saves/nds/New Super Mario Bros.sav", b"card-sav");

        let games = vec![
            ShelfGame { system: "nds".into(), path: rom1 },
            ShelfGame { system: "nds".into(), path: rom2 },
        ];
        let report = import_from_card(&card.roms(), Some(&card.root), &games);

        assert_eq!(report.copied, 0);
        assert_eq!(report.already_present, 2);
        assert!(!card.root.join("roms/nds/Mario Kart DS.dsv").exists());
        assert!(!card.root.join("roms/nds/New Super Mario Bros.sav").exists());
    }

    #[test]
    fn psp_savedata_publishes_whole_slot_and_never_mixes_into_existing_slot() {
        let card = TempCard::new("psp");
        let rom = card.put("roms/psp/Persona 3 Portable.cso", b"rom");
        let orig_param = card.put("saves/psp/PSP/SAVEDATA/ULUS10041/PARAM.SFO", b"sfo-data");
        let orig_bin = card.put("saves/psp/PSP/SAVEDATA/ULUS10041/DATA.BIN", b"new-data-bin");
        // Fresh second slot ULUS10042 should copy atomically as a complete Save-ID directory.
        card.put("saves/psp/PSP/SAVEDATA/ULUS10042/PARAM.SFO", b"sfo-2");
        card.put("saves/psp/PSP/SAVEDATA/ULUS10042/DATA.BIN", b"data-2");
        // Pre-existing ULUS10041 must NEVER have files from another generation mixed into it!
        let existing_bin = card.put("roms/psp/PSP/SAVEDATA/ULUS10041/DATA.BIN", b"existing-player-save");

        let games = vec![ShelfGame { system: "psp".into(), path: rom }];
        let report = import_from_card(&card.roms(), Some(&card.root), &games);

        assert_eq!(report, ImportReport { copied: 2, already_present: 1, failed: 0 });
        assert!(!card.root.join("roms/psp/PSP/SAVEDATA/ULUS10041/PARAM.SFO").exists(), "must never mix files into an occupied PSP Save-ID");
        assert_eq!(fs::read(&existing_bin).unwrap(), b"existing-player-save");
        assert_eq!(fs::read(card.root.join("roms/psp/PSP/SAVEDATA/ULUS10042/PARAM.SFO")).unwrap(), b"sfo-2");
        assert_eq!(fs::read(card.root.join("roms/psp/PSP/SAVEDATA/ULUS10042/DATA.BIN")).unwrap(), b"data-2");
        assert_eq!(fs::read(&orig_param).unwrap(), b"sfo-data");
        assert_eq!(fs::read(&orig_bin).unwrap(), b"new-data-bin");
    }

    #[test]
    fn ambiguous_rom_match_is_never_guessed() {
        let card = TempCard::new("ambiguous");
        let rom1 = card.put("roms/gba/USA/Tetris.gba", b"rom-usa");
        let rom2 = card.put("roms/gba/JPN/Tetris.gba", b"rom-jpn");
        card.put("saves/gba/Tetris.sav", b"whose-save");

        let games = vec![
            ShelfGame { system: "gba".into(), path: rom1 },
            ShelfGame { system: "gba".into(), path: rom2 },
        ];
        let plan = scan(&card.roms(), Some(&card.root), &games);
        assert!(plan.to_copy.is_empty());
        assert_eq!(plan.ambiguous.len(), 1);
        let report = apply(&plan);
        assert_eq!(report.copied, 0);
        assert!(!card.root.join("roms/gba/USA/Tetris.srm").exists());
        assert!(!card.root.join("roms/gba/JPN/Tetris.srm").exists());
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
        let racing = dst.clone();
        set_before_publish_hook(Some(Box::new(move || fs::write(&racing, b"FRESH-IN-GAME-SAVE").unwrap())));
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

        symlink(&secret, card.root.join("saves/gba/Golden Sun.sav")).unwrap();
        symlink(card.root.join("saves"), card.root.join("saves/loop")).unwrap();
        symlink(&outside.root, card.root.join("saves/escape")).unwrap();

        let games = vec![ShelfGame { system: "gba".into(), path: rom }];
        let report = import_from_card(&card.roms(), Some(&card.root), &games);

        assert_eq!(report, ImportReport { copied: 0, already_present: 0, failed: 0 });
        assert!(!card.root.join("roms/gba/Golden Sun.srm").exists(), "symlinked file must never be copied");
    }

    #[cfg(unix)]
    #[test]
    fn destination_ancestor_symlink_cannot_escape_roms_root() {
        use std::os::unix::fs::symlink;

        let card = TempCard::new("dst-escape");
        let outside = TempCard::new("dst-outside");
        fs::create_dir_all(card.root.join("roms")).unwrap();
        fs::create_dir_all(outside.root.join("sub")).unwrap();
        symlink(&outside.root, card.root.join("roms/gba")).unwrap();
        let rom_inside_outside = outside.put("sub/Golden Sun.gba", b"rom");
        let _ = rom_inside_outside;
        card.put("saves/gba/Golden Sun.sav", b"save-bytes");

        // ROM path goes through symlinked ancestor `roms/gba` -> real child `sub`.
        let games = vec![ShelfGame { system: "gba".into(), path: card.root.join("roms/gba/sub/Golden Sun.gba") }];
        let report = import_from_card(&card.roms(), Some(&card.root), &games);

        assert_eq!(report.copied, 0);
        assert!(!outside.root.join("sub/Golden Sun.srm").exists(), "must never publish through a symlinked ancestor");
    }

    #[cfg(unix)]
    #[test]
    fn duplicate_differing_source_saves_and_cross_folder_rtc_are_refused_as_conflicts() {
        // 1. Old SRAM in saves/gbc + new SRAM & RTC in Saves/Gambatte must NEVER mix old SRAM with new RTC.
        let card = TempCard::new("dup-src-sram");
        let rom = card.put("roms/gbc/Crystal.gbc", b"rom");
        card.put("saves/gbc/Crystal.srm", b"old-sram");
        card.put("Saves/CurrentProfile/saves/Gambatte/Crystal.sav", b"new-sram");
        card.put("Saves/CurrentProfile/saves/Gambatte/Crystal.rtc", b"new-rtc");
        let games = vec![ShelfGame { system: "gbc".into(), path: rom }];
        let plan = scan(&card.roms(), Some(&card.root), &games);
        assert!(plan.to_copy.is_empty(), "conflicting duplicate source saves must not be copied: {plan:?}");
        assert_eq!(plan.ambiguous.len(), 3, "all conflicting members must be reported");
        let report = apply(&plan);
        assert_eq!(report.copied, 0);
        assert!(!card.root.join("roms/gbc/Crystal.srm").exists());
        assert!(!card.root.join("roms/gbc/Crystal.rtc").exists());

        // 2. SRAM in one folder and RTC in another folder must NEVER be paired across folders.
        let card2 = TempCard::new("cross-folder-rtc");
        let rom2 = card2.put("roms/gbc/Gold.gbc", b"rom");
        card2.put("saves/gbc/Gold.srm", b"sram-only-folder");
        card2.put("Saves/CurrentProfile/saves/Gambatte/Gold.rtc", b"rtc-only-other-folder");
        let games2 = vec![ShelfGame { system: "gbc".into(), path: rom2 }];
        let plan2 = scan(&card2.roms(), Some(&card2.root), &games2);
        assert!(plan2.to_copy.is_empty(), "SRAM and RTC from different folders must never be paired: {plan2:?}");
        assert_eq!(plan2.ambiguous.len(), 2);

        // 3. Identical duplicate source units across two folders deduplicate cleanly and copy once.
        let card3 = TempCard::new("dup-src-equal");
        let rom3 = card3.put("roms/gbc/Silver.gbc", b"rom");
        card3.put("saves/gbc/Silver.srm", b"same-sram");
        card3.put("saves/gbc/Silver.rtc", b"same-rtc");
        card3.put("Saves/CurrentProfile/saves/Gambatte/Silver.sav", b"same-sram");
        card3.put("Saves/CurrentProfile/saves/Gambatte/Silver.rtc", b"same-rtc");
        let games3 = vec![ShelfGame { system: "gbc".into(), path: rom3 }];
        let report3 = import_from_card(&card3.roms(), Some(&card3.root), &games3);
        assert_eq!(report3, ImportReport { copied: 2, already_present: 0, failed: 0 });
        assert_eq!(fs::read(card3.root.join("roms/gbc/Silver.srm")).unwrap(), b"same-sram");
        assert_eq!(fs::read(card3.root.join("roms/gbc/Silver.rtc")).unwrap(), b"same-rtc");

        // 4. Same SRAM alone in one folder + complete SRAM+RTC pair in another folder prefers the complete pair.
        let card4 = TempCard::new("dup-src-complete-pair");
        let rom4 = card4.put("roms/gbc/Emerald.gbc", b"rom");
        card4.put("saves/gbc/Emerald.srm", b"same-sram");
        card4.put("Saves/CurrentProfile/saves/Gambatte/Emerald.sav", b"same-sram");
        card4.put("Saves/CurrentProfile/saves/Gambatte/Emerald.rtc", b"pair-rtc");
        let games4 = vec![ShelfGame { system: "gbc".into(), path: rom4 }];
        let report4 = import_from_card(&card4.roms(), Some(&card4.root), &games4);
        assert_eq!(report4, ImportReport { copied: 2, already_present: 0, failed: 0 });
        assert_eq!(fs::read(card4.root.join("roms/gbc/Emerald.srm")).unwrap(), b"same-sram");
        assert_eq!(fs::read(card4.root.join("roms/gbc/Emerald.rtc")).unwrap(), b"pair-rtc");
    }

    #[cfg(unix)]
    #[test]
    fn edge_sampler_matches_file_seek_fingerprint() {
        let card = TempCard::new("edge-hash");
        for size in [DIGEST_CACHE_MIN_BYTES, DIGEST_CACHE_MIN_BYTES + 12345, (1u64 << 20) + 777] {
            let bytes: Vec<u8> = (0..size as usize).map(|i| ((i.wrapping_mul(31) ^ (i >> 8)) & 0xff) as u8).collect();
            let path = card.put(&format!("blob-{size}.bin"), &bytes);
            let mut f = File::open(&path).unwrap();
            let seek_hash = edge_sha256_open_file(&mut f, size).unwrap();

            let mut sampler = EdgeSampler::new(size).unwrap();
            let mut off = 0u64;
            for chunk in bytes.chunks(13_107) {
                sampler.feed(off, chunk);
                off += chunk.len() as u64;
            }
            let stream_hash = sampler.finish().unwrap();
            assert_eq!(stream_hash, seek_hash, "streaming edge hash must match seek hash for size {size}");
        }
    }

    /// A PSP slot of which a part can't be read or copied stays behind whole: half of one would hold its place, and the sound
    /// save could never come in later.
    #[test]
    fn a_psp_slot_comes_whole_or_not_at_all() {
        let card = TempCard::new("psp-whole");
        let rom = card.put("roms/psp/Persona 3 Portable.cso", b"rom");
        let (from, to) = ("saves/psp/PSP/SAVEDATA", card.root.join("roms/psp/PSP/SAVEDATA"));
        for slot in ["LINKED", "DEEP", "SOUND"] {
            card.put(&format!("{from}/{slot}/PARAM.SFO"), b"sfo");
        }
        let elsewhere = card.put("elsewhere", b"not the save's");
        let link = card.root.join(from).join("LINKED/DATA.BIN");
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
        card.put(&format!("{from}/DEEP/{}DATA.BIN", "d/".repeat(MAX_PSP_DEPTH + 1)), b"deep");
        card.put(&format!("{from}/SOUND/EMPTY.BIN"), b"");
        card.put(&format!("{from}/SOUND/.DS_Store"), b"litter");

        let games = vec![ShelfGame { system: "psp".into(), path: rom }];
        let report = import_from_card(&card.roms(), Some(&card.root), &games);
        assert_eq!((report.copied, report.failed), (2, 0), "{report:?}");
        assert!(!to.join("LINKED").exists() && !to.join("DEEP").exists());
        assert_eq!(fs::read(to.join("SOUND/EMPTY.BIN")).unwrap(), b"", "an empty file belongs to its save");

        // An entry the card gives no answer for is not one that isn't there.
        card.put(&format!("{from}/DAMAGED/PARAM.SFO"), b"sfo");
        card.put(&format!("{from}/DAMAGED/LOST.BIN"), b"lost");
        crate::fsutil::dirfd::stat_fails_for(Some("LOST.BIN"));
        import_from_card(&card.roms(), Some(&card.root), &games);
        crate::fsutil::dirfd::stat_fails_for(None);
        assert!(!to.join("DAMAGED").exists());
        fs::remove_dir_all(card.root.join(from).join("DAMAGED")).unwrap();

        fs::remove_file(&link).unwrap();
        fs::write(&link, b"data").unwrap();
        let report = import_from_card(&card.roms(), Some(&card.root), &games);
        assert_eq!((report.copied, report.failed), (2, 0), "mended on the card, it comes: {report:?}");
        assert_eq!(fs::read(to.join("LINKED/DATA.BIN")).unwrap(), b"data");
    }

    /// A slot that changes after it was planned is not copied in the parts that were planned.
    #[test]
    fn a_psp_slot_that_changed_since_the_scan_is_left_alone() {
        let card = TempCard::new("psp-changed");
        let rom = card.put("roms/psp/Persona 3 Portable.cso", b"rom");
        card.put("saves/psp/PSP/SAVEDATA/ULUS10041/PARAM.SFO", b"sfo");
        let plan = scan(&card.roms(), Some(&card.root), &[ShelfGame { system: "psp".into(), path: rom }]);
        assert_eq!(plan.to_copy.len(), 1);
        card.put("saves/psp/PSP/SAVEDATA/ULUS10041/DATA.BIN", b"new");
        let report = apply(&plan);
        assert_eq!((report.copied, report.failed), (0, 1), "{report:?}");
        assert!(!card.root.join("roms/psp/PSP/SAVEDATA/ULUS10041").exists());
    }
}
