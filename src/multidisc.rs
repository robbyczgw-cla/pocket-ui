//! Non-destructive 1-click multi-disc `.m3u` organizer (Settings › Help & tools › Organize multi-disc games).
//!
//! Finds loose multi-disc sets (such as `Final Fantasy VII (USA) (Disc 1).chd`, `(Disc 2).chd`, `(Disc 3).chd`)
//! in the library's ROM folders and generates clean `.m3u` playlists next to the discs without ever moving,
//! renaming or deleting ROM files or touching existing `.m3u` playlists.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::moments::outside::{base_of, Copies, Exclusion};
use crate::moments::Family;
use crate::library::{self, safe_sheet_ref, SheetRef, SysInfo};
use crate::library_names::{display_name, name_extras, sheet_references, title_case};

/// Disc image formats eligible for automatic `.m3u` grouping.
pub const DISC_EXTS: &[&str] = &["chd", "cue", "iso", "rvz", "gdi", "cdi", "pbp", "ccd"];

/// Sortable disc position extracted from a file stem.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DiscOrder {
    Number(u32),
    Letter(char),
}

/// Parsed disc identity extracted from a file stem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedDisc {
    /// Clean stem with the disc marker removed, preserving region and other tags.
    pub base_stem: String,
    /// Lowercase normalized grouping key (title + region + remaining tags).
    pub group_key: String,
    /// Sortable disc index (`1, 2, 3...` or `A, B...`).
    pub order: DiscOrder,
    /// Set size named in the marker (`Disc 1 of 3`, `Disc 2/3`), if any.
    pub total: Option<u32>,
}

/// One planned `.m3u` playlist to create in `dir`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiscGroup {
    pub system_id: String,
    pub system_name: String,
    pub dir: PathBuf,
    /// Human-friendly title for the preview list.
    pub title: String,
    /// File name of the `.m3u` to create in `dir` (never contains path separators).
    pub playlist_name: String,
    /// Full path (`dir.join(&playlist_name)`).
    pub playlist_path: PathBuf,
    /// Exact relative disc file names inside `dir`, sorted in disc order.
    pub discs: Vec<String>,
    /// The scanned system folder and, for a set one folder down, that folder's name: the playlist is written only into
    /// the very folder the preview looked at.
    pub root: PathBuf,
    pub subfolder: Option<String>,
    /// Identity (device, inode) of `root` and of `dir` at scan time; a folder swapped since then drops the group.
    pub root_id: Option<(u64, u64)>,
    pub dir_id: Option<(u64, u64)>,
    /// Saves of the first disc copied to the playlist's own name before it is written (`from`, `to`), so Continue,
    /// slots and the memory card carry on. Never moved, never replacing anything.
    pub carry: Vec<(PathBuf, PathBuf)>,
}

/// Why a set the scan found is left as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldReason {
    /// A disc is missing, doubled, or the numbers don't match the set size (`Disc 1` and `Disc 3 of 3`).
    Incomplete,
    /// A `.cue` or `.gdi` of the set names a track file that is not there (or a `.ccd` has no `.img`).
    MissingTrack,
    /// A name a playlist line can't hold as is (a leading `#`, a line break, spaces at its ends).
    UnsafeName,
    /// Several discs have saves of their own: grouping would leave all but one of them behind.
    SavesOnSeveralDiscs,
    /// Only a later disc has saves: a playlist starts at disc 1 and would not find them.
    SavesOnLaterDisc,
    /// Another game or saves already use the playlist's name.
    NameTaken,
    /// The folder holds other games, or several sets, that a single playlist there would hide.
    MixedFolder,
}

impl HoldReason {
    /// One sentence for the preview.
    pub fn text(self) -> &'static str {
        match self {
            HoldReason::Incomplete => "Not every disc of this set is here.",
            HoldReason::MissingTrack => "A disc of this set is missing a track file.",
            HoldReason::UnsafeName => "A file name of this set can't go into a playlist.",
            HoldReason::SavesOnSeveralDiscs => "More than one disc has its own saves, so the discs stay apart.",
            HoldReason::SavesOnLaterDisc => "A later disc has its own saves, so the discs stay apart.",
            HoldReason::NameTaken => "Another game or its saves already use this name.",
            HoldReason::MixedFolder => "This folder holds other games too, so its discs stay apart.",
        }
    }
}

/// A set the scan found and left as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldBack {
    pub system_name: String,
    pub title: String,
    pub reason: HoldReason,
}

/// Result of scanning ROM folders for ungrouped multi-disc sets (read-only preview).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanPlan {
    pub groups: Vec<DiscGroup>,
    pub systems_affected: usize,
    pub existing_m3u_skipped: usize,
    pub read_only_folders: usize,
    pub read_only_candidates: usize,
    /// Sets found but not offered, each with its reason.
    pub held_back: Vec<HeldBack>,
}

/// Result of writing planned `.m3u` playlists.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ApplyResult {
    pub created: usize,
    pub systems: usize,
    pub skipped_existing: usize,
    pub failed: Vec<(String, String)>,
}

/// Parses a disc marker from a file stem (without its extension).
///
/// Recognises bracketed forms like `(Disc 1)`, `(Disk A)`, `(CD 2)`, `(Side B)`, `(Disc 1 of 3)`,
/// `[Disc 1]`, and unparenthesized forms like `Game Disc 1 of 3`, `Game - Disc 2`, `Game_CD1`.
/// Keeps region and revision tags intact so USA and Europe releases never merge.
pub fn parse_disc_stem(stem: &str) -> Option<ParsedDisc> {
    if let Some(parsed) = parse_bracketed_disc(stem) {
        return Some(parsed);
    }
    parse_loose_disc(stem)
}

fn parse_bracketed_disc(stem: &str) -> Option<ParsedDisc> {
    let bytes = stem.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let close = match bytes[i] {
            b'(' => b')',
            b'[' => b']',
            _ => {
                i += 1;
                continue;
            }
        };
        let Some(rel_end) = bytes[i + 1..].iter().position(|&b| b == close) else {
            i += 1;
            continue;
        };
        let end = i + 1 + rel_end;
        let inner = stem[i + 1..end].trim();
        if let Some((order, total)) = parse_disc_tag_inner(inner, true) {
            let before = &stem[..i];
            let after = &stem[end + 1..];
            if let Some(base_stem) = join_cleaned(before, after) {
                let group_key = normalize_group_key(&base_stem);
                return Some(ParsedDisc { base_stem, group_key, order, total });
            }
        }
        i = end + 1;
    }
    None
}

fn parse_loose_disc(stem: &str) -> Option<ParsedDisc> {
    let lower = stem.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let keywords: &[(&str, bool)] = &[("disc", true), ("disk", true), ("side", true), ("cd", false)];

    // Scan from right to left so a trailing disc marker is matched first.
    let mut best: Option<(usize, usize, DiscOrder, Option<u32>)> = None;
    let mut pos = 0;
    while pos < bytes.len() {
        // Keyword must start at a separator boundary (never mid-word like "Discworld" or "Sidewinder").
        let prev_ok = pos > 0 && matches!(bytes[pos - 1], b' ' | b'-' | b'_' | b'.' | b')' | b']');
        if prev_ok {
            for &(kw, allow_letter_after_dash) in keywords {
                if lower[pos..].starts_with(kw) {
                    let after_kw = pos + kw.len();
                    if let Some((end, order, total)) = parse_index_after_keyword(stem, after_kw, kw == "cd", allow_letter_after_dash) {
                        // Ensure the match ends cleanly at end-of-stem or a separator / opening tag.
                        let end_ok = end == bytes.len()
                            || matches!(bytes[end], b' ' | b'-' | b'_' | b'.' | b'(' | b'[');
                        if end_ok {
                            best = Some((pos, end, order, total));
                        }
                    }
                }
            }
        }
        pos += 1;
    }

    let (start, end, order, total) = best?;
    let before = &stem[..start];
    let after = &stem[end..];
    let base_stem = join_cleaned(before, after)?;
    let group_key = normalize_group_key(&base_stem);
    Some(ParsedDisc { base_stem, group_key, order, total })
}

/// Parses the inside of a parenthesized/bracketed disc tag:
/// `Disc 1`, `Disk A`, `CD 2`, `CD1`, `Side B`, `Disc 1 of 3`, `Disc 2/3`.
fn parse_disc_tag_inner(inner: &str, in_brackets: bool) -> Option<(DiscOrder, Option<u32>)> {
    let lower = inner.to_ascii_lowercase();
    for kw in ["disc", "disk", "side", "cd"] {
        if let Some(rest) = lower.strip_prefix(kw) {
            let (end_offset, order, total) = parse_index_after_keyword(inner, kw.len(), kw == "cd", in_brackets)?;
            if inner[end_offset..].trim().is_empty() && !rest.is_empty() {
                return Some((order, total));
            }
        }
    }
    None
}

/// Parses the disc number or letter (and optional `of N` / `/ N`) starting right after the keyword.
fn parse_index_after_keyword(s: &str, mut idx: usize, is_cd: bool, allow_letter_dash: bool) -> Option<(usize, DiscOrder, Option<u32>)> {
    let b = s.as_bytes();
    let sep_start = idx;
    let mut saw_space_or_under = false;
    let mut saw_dash = false;
    while idx < b.len() && matches!(b[idx], b' ' | b'-' | b'_' | b'.') {
        if b[idx] == b'-' {
            saw_dash = true;
        } else {
            saw_space_or_under = true;
        }
        idx += 1;
    }
    let has_sep = idx > sep_start;
    if idx >= b.len() {
        return None;
    }

    let order = if b[idx].is_ascii_digit() {
        let d_start = idx;
        while idx < b.len() && b[idx].is_ascii_digit() {
            idx += 1;
        }
        // Reject glued trailing letters like "Disc 1st" or "CD2X" or 3+ digit years.
        if idx - d_start > 2 || (idx < b.len() && b[idx].is_ascii_alphabetic()) {
            return None;
        }
        let n: u32 = s[d_start..idx].parse().ok()?;
        if n == 0 {
            return None;
        }
        DiscOrder::Number(n)
    } else if b[idx].is_ascii_alphabetic() {
        // Letters need an explicit separator (avoid matching "Discworld", "CDROM", "Sidekick").
        // After "CD" outside brackets a dash alone is not enough.
        if !has_sep || (is_cd && saw_dash && !saw_space_or_under && !allow_letter_dash) {
            return None;
        }
        let ch = (b[idx] as char).to_ascii_uppercase();
        // "(CD-i)" is the console, not a set's ninth disc.
        if is_cd && ch == 'I' {
            return None;
        }
        idx += 1;
        if idx < b.len() && b[idx].is_ascii_alphanumeric() {
            return None;
        }
        DiscOrder::Letter(ch)
    } else {
        return None;
    };

    // Optional trailing "of N" or "/ N" (e.g. "Disc 1 of 3", "Disc 2/3").
    let after_order = idx;
    let rest = &s[idx..];
    let trimmed = rest.trim_start_matches([' ', '_', '-']);
    let trimmed_offset = idx + (rest.len() - trimmed.len());
    let rest_lower = trimmed.to_ascii_lowercase();
    let after_of = if let Some(after) = rest_lower.strip_prefix("of") {
        if after.as_bytes().first().is_some_and(|c| matches!(c, b' ' | b'_' | b'-')) {
            Some(trimmed_offset + 2)
        } else {
            None
        }
    } else if trimmed.starts_with('/') {
        Some(trimmed_offset + 1)
    } else {
        None
    };

    if let Some(mut j) = after_of {
        while j < b.len() && matches!(b[j], b' ' | b'_' | b'-') {
            j += 1;
        }
        let t_start = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        let t_len = j - t_start;
        if (1..=2).contains(&t_len) && !(j < b.len() && b[j].is_ascii_alphabetic()) {
            let total: u32 = s[t_start..j].parse().ok().unwrap_or(0);
            if total >= 2 {
                return Some((j, order, Some(total)));
            }
        }
    }

    Some((after_order, order, None))
}

/// Joins the parts before and after the stripped disc marker, collapsing whitespace and dangling separators.
fn join_cleaned(before: &str, after: &str) -> Option<String> {
    let b = before.trim_end_matches([' ', '-', '_']);
    let a = after.trim_start_matches([' ', '-', '_']);
    let joined = match (b.is_empty(), a.is_empty()) {
        (true, true) => return None,
        (true, false) => a.to_string(),
        (false, true) => b.to_string(),
        (false, false) => format!("{b} {a}"),
    };
    let clean = joined.split_whitespace().collect::<Vec<_>>().join(" ");
    if !clean.chars().any(char::is_alphanumeric) {
        return None;
    }
    if clean.starts_with('.') || clean.contains(['/', '\\', '\0']) || matches!(clean.as_str(), "." | "..") {
        return None;
    }
    Some(clean)
}

fn normalize_group_key(base_stem: &str) -> String {
    base_stem.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Whether `ext` (lowercase, without leading dot) is a supported disc format.
pub fn is_disc_ext(ext: &str) -> bool {
    DISC_EXTS.contains(&ext)
}

/// Whether `dir` is an Android SAF placeholder mirror (read-only) rather than a real ROM folder.
pub fn is_saf_placeholder(dir: &Path, data_dir: &Path) -> bool {
    crate::android_handheld::picked::is_placeholder(dir)
        || dir.starts_with(data_dir.join(crate::android_handheld::picked::DIR))
}

/// Checks if `dir` is directly writable by the current process without creating any file.
pub fn is_dir_writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let Ok(cpath) = CString::new(dir.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: `cpath` is a valid NUL-terminated path passed to POSIX `access(2)`.
        unsafe { libc::access(cpath.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(dir).is_ok_and(|m| !m.permissions().readonly())
    }
}

/// Where a game's saves are, as the organizer looks for them: the device's own places, or a test's folder.
#[derive(Clone, Debug)]
pub struct SaveLayout {
    /// pocket-ui's own folder, where the games' locks are.
    data: PathBuf,
    /// `Some(dir)`: states in `dir/<system>/<stem>`, battery saves beside the game.
    states_root: Option<PathBuf>,
}

impl SaveLayout {
    /// The places pocket-core, the Android player and the emulators keep a game's saves (`slots::base_at`,
    /// `case_knows_read::save_places`), SwanStation's own moments included.
    pub fn device(data: &Path) -> Self {
        Self { data: data.to_path_buf(), states_root: None }
    }

    #[cfg(test)]
    fn at(dir: &Path) -> Self {
        Self { data: dir.with_file_name("locks"), states_root: Some(dir.to_path_buf()) }
    }

    fn state_bases(&self, system: &str, rom: &Path) -> Vec<PathBuf> {
        let base = match &self.states_root {
            Some(root) => root.join(system).join(rom.file_stem().unwrap_or_default()),
            None => crate::slots::base_at(system, rom),
        };
        let mut out = vec![base.clone()];
        // SwanStation's moments sit apart from PCSX ReARMed's; each keeps its own place under the new name.
        if system == "psx" {
            out.push(crate::frozen_phone::swanstation_state_base(&base, crate::frozen_phone::SWANSTATION_CORE));
        }
        out
    }

    fn battery_places(&self, system: &str, rom: &Path) -> Vec<PathBuf> {
        match &self.states_root {
            Some(_) => {
                let (Some(dir), Some(stem)) = (rom.parent(), rom.file_stem().and_then(|s| s.to_str())) else { return Vec::new() };
                crate::game_files::SAVE_EXTS.iter().map(|e| dir.join(format!("{stem}.{e}"))).collect()
            }
            None => crate::case_knows_read::save_places(system, rom),
        }
    }

    /// Every save of `from` that is there, each with the place the same save of `to` has. Slots, Continue (with its
    /// earlier copies and pictures), soft-patch moments and the battery save or memory card.
    fn save_pairs(&self, system: &str, from: &Path, to: &Path) -> Vec<(PathBuf, PathBuf)> {
        let mut out: Vec<(PathBuf, PathBuf)> = Vec::new();
        for (bf, bt) in self.state_bases(system, from).into_iter().zip(self.state_bases(system, to)) {
            let (Some(df), Some(dt), Some(nf), Some(nt)) =
                (bf.parent(), bt.parent(), bf.file_name().and_then(|n| n.to_str()), bt.file_name().and_then(|n| n.to_str()))
            else {
                continue;
            };
            let prefix = format!("{nf}.");
            for e in std::fs::read_dir(df).into_iter().flatten().flatten() {
                let Some(name) = e.file_name().to_str().map(str::to_string) else { continue };
                let Some(rest) = name.strip_prefix(&prefix) else { continue };
                if !(rest.starts_with("pstate") || rest.starts_with("patch-")) || !e.file_type().is_ok_and(|t| t.is_file()) {
                    continue;
                }
                out.push((e.path(), dt.join(format!("{nt}.{rest}"))));
            }
        }
        let places_to = self.battery_places(system, to);
        for (i, place) in self.battery_places(system, from).into_iter().enumerate() {
            if let (true, Some(target)) = (place.is_file(), places_to.get(i)) {
                out.push((place, target.clone()));
            }
        }
        // A card that ignores case lists `Game.srm` and `Game.SRM` as one file: carry it once.
        let mut seen = HashSet::new();
        out.retain(|(_, to)| seen.insert(to.to_string_lossy().to_lowercase()));
        out.sort();
        out
    }

    fn has_saves(&self, system: &str, rom: &Path) -> bool {
        !self.save_pairs(system, rom, rom).is_empty()
    }
}

/// What grouping does to the saves already there: nothing to carry, the first disc's saves to copy to the playlist's
/// name, or a reason to leave the set alone. Saves are never merged, moved or replaced.
fn plan_saves(layout: &SaveLayout, system: &str, dir: &Path, discs: &[String], playlist_name: &str) -> Result<Vec<(PathBuf, PathBuf)>, HoldReason> {
    let playlist = dir.join(playlist_name);
    if layout.has_saves(system, &playlist) {
        return Err(HoldReason::NameTaken);
    }
    let holders: Vec<usize> = (0..discs.len()).filter(|&i| layout.has_saves(system, &dir.join(&discs[i]))).collect();
    match holders.as_slice() {
        [] => Ok(Vec::new()),
        [0] => Ok(layout.save_pairs(system, &dir.join(&discs[0]), &playlist)),
        [_] => Err(HoldReason::SavesOnLaterDisc),
        _ => Err(HoldReason::SavesOnSeveralDiscs),
    }
}

/// Scans every system folder in `es_systems` that accepts `.m3u` playlists and builds a read-only preview plan.
pub fn scan_catalog(es_systems: &Path, data_dir: &Path) -> Result<ScanPlan, String> {
    scan_catalog_with(es_systems, data_dir, &SaveLayout::device(data_dir))
}

/// [`scan_catalog`] looking for saves in `layout`.
pub fn scan_catalog_with(es_systems: &Path, data_dir: &Path, layout: &SaveLayout) -> Result<ScanPlan, String> {
    let catalog = library::all_systems(es_systems)?;
    let mut dirs_by_system: Vec<(String, String, PathBuf, Vec<String>)> = Vec::new();
    let mut seen_dirs: HashSet<PathBuf> = HashSet::new();

    let push_dir = |out: &mut Vec<(String, String, PathBuf, Vec<String>)>,
                    seen: &mut HashSet<PathBuf>,
                    sys: &SysInfo,
                    dir: PathBuf| {
        if !sys.extensions.iter().any(|e| e.eq_ignore_ascii_case("m3u")) {
            return;
        }
        let canon = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if seen.insert(canon) && dir.is_dir() {
            let name = crate::system_names::own_long(&sys.id)
                .map(crate::i18n::tr)
                .unwrap_or_else(|| sys.name.clone());
            out.push((sys.id.clone(), name, dir, sys.extensions.clone()));
        }
    };

    for sys in &catalog {
        push_dir(&mut dirs_by_system, &mut seen_dirs, sys, sys.path.clone());
    }
    let foreign = library::other_folders(library::roms_root(&catalog).as_deref(), &catalog);
    for (id, dir) in foreign {
        if let Some(sys) = catalog.iter().find(|s| s.id == id) {
            push_dir(&mut dirs_by_system, &mut seen_dirs, sys, dir);
        }
    }

    let mut plan = ScanPlan::default();
    for (sys_id, sys_name, dir, exts) in dirs_by_system {
        let read_only = is_saf_placeholder(&dir, data_dir) || !is_dir_writable(&dir);
        let found = scan_system_dir_inner(&sys_id, &sys_name, &dir, &exts, layout);
        plan.existing_m3u_skipped += found.existing_m3u_skipped;
        if read_only {
            plan.read_only_folders += 1;
            plan.read_only_candidates += found.groups.len();
        } else {
            plan.groups.extend(found.groups);
            plan.held_back.extend(found.held_back);
        }
    }

    disambiguate_titles(&mut plan.groups);
    plan.groups.sort_by(|a, b| {
        a.system_name
            .to_lowercase()
            .cmp(&b.system_name.to_lowercase())
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.playlist_name.to_lowercase().cmp(&b.playlist_name.to_lowercase()))
    });
    let systems: HashSet<&str> = plan.groups.iter().map(|g| g.system_id.as_str()).collect();
    plan.systems_affected = systems.len();
    Ok(plan)
}

struct DirScan {
    groups: Vec<DiscGroup>,
    held_back: Vec<HeldBack>,
    existing_m3u_skipped: usize,
}

/// Scans a system ROM folder and its safe 1-level subfolders for loose multi-disc sets.
pub fn scan_system_dir(system_id: &str, system_name: &str, dir: &Path, system_exts: &[String], layout: &SaveLayout) -> ScanPlan {
    let mut plan = ScanPlan::default();
    let res = scan_system_dir_inner(system_id, system_name, dir, system_exts, layout);
    plan.existing_m3u_skipped = res.existing_m3u_skipped;
    plan.groups = res.groups;
    plan.held_back = res.held_back;
    disambiguate_titles(&mut plan.groups);
    plan.groups.sort_by(|a, b| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then_with(|| a.playlist_name.to_lowercase().cmp(&b.playlist_name.to_lowercase()))
    });
    plan.systems_affected = usize::from(!plan.groups.is_empty());
    plan
}

/// Device and inode of what `meta` describes.
fn file_id(meta: &std::fs::Metadata) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

/// The folder a set is in: the scanned system folder, or one folder below it.
struct Place<'a> {
    root: &'a Path,
    root_id: Option<(u64, u64)>,
    sub: Option<(String, Option<(u64, u64)>)>,
}

fn scan_system_dir_inner(system_id: &str, system_name: &str, dir: &Path, system_exts: &[String], layout: &SaveLayout) -> DirScan {
    let mut out = DirScan { groups: Vec::new(), held_back: Vec::new(), existing_m3u_skipped: 0 };
    let (top_files, top_dirs) = list_entries(dir);
    let root_id = std::fs::metadata(dir).ok().as_ref().and_then(file_id);

    // Collect existing `.m3u` references in `dir`, including valid 1-level subfolder references (`Game/Disc 1.chd`).
    let (top_refs, nested_refs, top_m3u_count) = collect_existing_m3u_refs(&top_files);
    out.existing_m3u_skipped += top_m3u_count;

    let top = Place { root: dir, root_id, sub: None };
    let (groups, held) = group_loose_discs(system_id, system_name, &top, &top_files, &top_refs, system_exts, layout);
    out.groups.extend(groups);
    out.held_back.extend(held);

    // Also inspect 1-level subfolders (matching `library::scan_into`), skipping hidden / `_` / `patches` / mixed dirs.
    for sub in top_dirs {
        let folder_name = sub.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
        if folder_name.is_empty()
            || folder_name.starts_with('_')
            || library::computer_litter(&folder_name)
            || folder_name.eq_ignore_ascii_case(crate::softpatch::PATCHES_DIR)
        {
            continue;
        }
        let sub_id = std::fs::symlink_metadata(&sub).ok().filter(|m| m.is_dir()).as_ref().and_then(file_id);
        let (sub_files, _) = list_entries(&sub);
        let (mut sub_refs, _, sub_m3u_count) = collect_existing_m3u_refs(&sub_files);
        out.existing_m3u_skipped += sub_m3u_count;
        let folder_lower = folder_name.to_lowercase();
        for nref in &nested_refs {
            if let Some(file) = nref.strip_prefix(&format!("{folder_lower}/")) {
                sub_refs.insert(file.to_string());
            }
        }
        let place = Place { root: dir, root_id, sub: Some((folder_name, sub_id)) };
        let (groups, held) = group_loose_discs(system_id, system_name, &place, &sub_files, &sub_refs, system_exts, layout);
        out.groups.extend(groups);
        out.held_back.extend(held);
    }

    out
}

/// Files and folders in `dir`. A link to a file counts as that file; a link to a folder is never followed, so a playlist
/// is only ever planned for a real folder inside the system folder.
fn list_entries(dir: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (mut files, mut dirs) = (Vec::new(), Vec::new());
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (files, dirs);
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        let path = entry.path();
        if ft.is_symlink() {
            if std::fs::metadata(&path).is_ok_and(|m| m.is_file()) {
                files.push(path);
            }
        } else if ft.is_file() {
            files.push(path);
        } else if ft.is_dir() {
            dirs.push(path);
        }
    }
    (files, dirs)
}

/// Reads existing `.m3u` files safely, returning `(same_dir_refs_lower, nested_refs_lower, m3u_count)`.
/// Rejects path traversal (`..`), absolute paths and drive prefixes via [`safe_sheet_ref`].
fn collect_existing_m3u_refs(files: &[PathBuf]) -> (HashSet<String>, HashSet<String>, usize) {
    let mut same_dir = HashSet::new();
    let mut nested = HashSet::new();
    let mut m3u_count = 0;
    for p in files {
        let is_m3u = p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("m3u"));
        let hidden = p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.'));
        if !is_m3u || hidden {
            continue;
        }
        m3u_count += 1;
        let Some(text) = read_sheet(p) else { continue };
        for raw in sheet_references("m3u", &text) {
            match safe_sheet_ref(&raw) {
                Some(SheetRef::SameDir(file)) => {
                    same_dir.insert(file.to_lowercase());
                }
                Some(SheetRef::Subdir(folder, file)) => {
                    nested.insert(format!("{folder}/{file}").to_lowercase());
                }
                None => {}
            }
        }
    }
    (same_dir, nested, m3u_count)
}

/// A regular file of at most 1 MiB, as text (a real sheet is a few hundred bytes).
fn read_sheet(p: &Path) -> Option<String> {
    if !std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() <= (1 << 20)) {
        return None;
    }
    let bytes = std::fs::read(p).ok()?;
    Some(String::from_utf8(bytes).unwrap_or_else(|e| e.into_bytes().iter().map(|b| *b as char).collect()))
}

/// Whether every track a disc file needs is beside it: each file a `.cue` or `.gdi` names (as the shelf reads it), and a
/// `.ccd`'s `.img`. A sheet that can't be read or names nothing is not a disc to group.
fn tracks_present(dir: &Path, disc: &str, names_lower: &HashSet<String>) -> bool {
    let path = dir.join(disc);
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    match ext.as_str() {
        "cue" | "gdi" => {
            let Some(text) = read_sheet(&path) else { return false };
            let refs = sheet_references(&ext, &text);
            !refs.is_empty()
                && refs.iter().all(|r| match safe_sheet_ref(r) {
                    Some(SheetRef::SameDir(f)) => names_lower.contains(&f.to_lowercase()),
                    Some(SheetRef::Subdir(d, f)) => dir.join(d).join(f).is_file(),
                    None => false,
                })
        }
        "ccd" => path
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|stem| names_lower.contains(&format!("{stem}.img").to_lowercase())),
        _ => true,
    }
}

/// Whether `entries` (sorted by position) are one whole set: positions 1, 2, 3… or A, B, C… with none missing or
/// doubled, and every size a name gives (`Disc 2 of 3`) equal to the number of discs.
fn is_complete_set(entries: &[(DiscOrder, Option<u32>, String, String)]) -> bool {
    let n = entries.len();
    if n < 2 || n > 26 {
        return false;
    }
    let numbers = entries.iter().all(|e| matches!(e.0, DiscOrder::Number(_)));
    let letters = entries.iter().all(|e| matches!(e.0, DiscOrder::Letter(_)));
    if !numbers && !letters {
        return false;
    }
    let in_order = entries.iter().enumerate().all(|(i, e)| {
        e.0 == if numbers { DiscOrder::Number(i as u32 + 1) } else { DiscOrder::Letter((b'A' + i as u8) as char) }
    });
    in_order && entries.iter().all(|e| e.1.map_or(true, |t| t as usize == n))
}

/// Whether `name` comes back unchanged as one playlist entry when the shelf reads the playlist (`sheet_references`,
/// `safe_sheet_ref`): no leading `#` (a comment), no line break, no spaces or byte-order mark at its ends.
fn fits_playlist_line(name: &str) -> bool {
    is_safe_filename(name)
        && !name.starts_with('#')
        && !name.contains(['\n', '\r', '\u{feff}'])
        && name.trim() == name
        && safe_sheet_ref(name) == Some(SheetRef::SameDir(name.to_string()))
}

fn group_loose_discs(
    system_id: &str,
    system_name: &str,
    place: &Place,
    files: &[PathBuf],
    already_referenced: &HashSet<String>,
    system_exts: &[String],
    layout: &SaveLayout,
) -> (Vec<DiscGroup>, Vec<HeldBack>) {
    let dir = match &place.sub {
        Some((name, _)) => place.root.join(name),
        None => place.root.to_path_buf(),
    };
    let dir = dir.as_path();
    let is_subfolder = place.sub.is_some();
    let existing_names_lower: HashSet<String> = files
        .iter()
        .filter_map(|p| p.file_name().and_then(|n| n.to_str()))
        .map(str::to_lowercase)
        .collect();

    let allowed_exts: HashSet<String> = system_exts.iter().map(|e| e.to_ascii_lowercase()).collect();
    let exts_ref: Vec<&str> = system_exts.iter().map(String::as_str).collect();
    // Track files of the folder's sheets (a `.cue`'s `.bin`, a `.ccd`'s `.img`) are part of their game; any other file
    // the system takes, a lone playable `.bin` included, is a game of its own.
    let tracks = library::sheet_tracks_in(dir, &exts_ref);

    // Group candidates by (group_key, ext_lower).
    let mut buckets: BTreeMap<(String, String), Vec<(DiscOrder, Option<u32>, String, String)>> = BTreeMap::new();
    let mut visible_game_files: Vec<String> = Vec::new();

    for p in files {
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else { continue };
        if fname.starts_with('.') || library::computer_litter(fname) {
            continue;
        }
        let ext = p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
        if !allowed_exts.is_empty() && !allowed_exts.contains(&ext) {
            continue;
        }
        let lower = fname.to_lowercase();
        if already_referenced.contains(&lower) {
            continue;
        }
        if !tracks.contains(&lower) {
            visible_game_files.push(lower.clone());
        }
        if !is_disc_ext(&ext) {
            continue;
        }
        let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else { continue };
        let Some(parsed) = parse_disc_stem(stem) else { continue };
        buckets
            .entry((parsed.group_key, ext))
            .or_default()
            .push((parsed.order, parsed.total, parsed.base_stem, fname.to_string()));
    }

    let mut groups: Vec<DiscGroup> = Vec::new();
    let mut held: Vec<HeldBack> = Vec::new();
    let mut planned_m3u_lower: HashSet<String> = HashSet::new();
    let mut covered_files: HashSet<String> = HashSet::new();

    for ((_, _ext), mut entries) in buckets {
        if entries.len() < 2 {
            continue;
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.3.to_lowercase().cmp(&b.3.to_lowercase())));
        let base_stem = entries[0].2.clone();
        let playlist_name = format!("{base_stem}.m3u");
        let playlist_lower = playlist_name.to_lowercase();
        let title = title_case(&display_name(&base_stem));
        // An existing playlist of that name: this set is organized already.
        if existing_names_lower.contains(&playlist_lower) {
            continue;
        }
        let discs: Vec<String> = entries.iter().map(|e| e.3.clone()).collect();
        let mut hold = |reason: HoldReason| held.push(HeldBack { system_name: system_name.to_string(), title: title.clone(), reason });
        if !is_complete_set(&entries) {
            hold(HoldReason::Incomplete);
            continue;
        }
        if !fits_playlist_line(&playlist_name) || !discs.iter().all(|d| fits_playlist_line(d)) {
            hold(HoldReason::UnsafeName);
            continue;
        }
        if !discs.iter().all(|d| tracks_present(dir, d, &existing_names_lower)) {
            hold(HoldReason::MissingTrack);
            continue;
        }
        // Another planned playlist, or another game of that name (`Game.chd` beside `Game (Disc 1).chd`): on Linux both
        // would share one name for their saves.
        let same_name_game = files.iter().any(|p| {
            p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case(&base_stem))
                && !p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("m3u"))
        });
        if same_name_game || planned_m3u_lower.contains(&playlist_lower) {
            hold(HoldReason::NameTaken);
            continue;
        }
        let carry = match plan_saves(layout, system_id, dir, &discs, &playlist_name) {
            Ok(carry) => carry,
            Err(reason) => {
                hold(reason);
                continue;
            }
        };
        planned_m3u_lower.insert(playlist_lower);
        for d in &discs {
            covered_files.insert(d.to_lowercase());
        }
        groups.push(DiscGroup {
            system_id: system_id.to_string(),
            system_name: system_name.to_string(),
            dir: dir.to_path_buf(),
            title,
            playlist_path: dir.join(&playlist_name),
            playlist_name,
            discs,
            root: place.root.to_path_buf(),
            subfolder: place.sub.as_ref().map(|(n, _)| n.clone()),
            root_id: place.root_id,
            dir_id: match &place.sub {
                Some((_, id)) => *id,
                None => place.root_id,
            },
            carry,
        });
    }

    // In a 1-level subfolder, `library::scan_into` collapses the folder to a single game when there is exactly one
    // `.m3u` inside it. A new playlist there must stay the only game of the folder: no other game beside it (a lone
    // `.bin` too), no set left out, and no second planned playlist that could fail and leave the first one alone.
    if is_subfolder && !groups.is_empty() {
        let existing_m3u = files
            .iter()
            .any(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("m3u")));
        let has_unrelated = visible_game_files.iter().any(|f| !covered_files.contains(f));
        if !existing_m3u && (has_unrelated || groups.len() > 1) {
            for g in groups.drain(..) {
                held.push(HeldBack { system_name: g.system_name, title: g.title, reason: HoldReason::MixedFolder });
            }
        }
    }

    (groups, held)
}

/// Adds region/tag qualifiers when two planned playlists in the same system share a display title
/// (e.g. `Final Fantasy VII (USA)` vs `Final Fantasy VII (Europe)`).
fn disambiguate_titles(groups: &mut [DiscGroup]) {
    let mut counts: HashMap<(String, String), usize> = HashMap::new();
    for g in groups.iter() {
        *counts.entry((g.system_id.clone(), g.title.to_lowercase())).or_insert(0) += 1;
    }
    for g in groups.iter_mut() {
        if counts.get(&(g.system_id.clone(), g.title.to_lowercase())).copied().unwrap_or(0) > 1 {
            let stem = Path::new(&g.playlist_name).file_stem().and_then(|s| s.to_str()).unwrap_or(&g.title);
            let extras = name_extras(stem);
            if !extras.is_empty() {
                g.title = format!("{} {}", g.title, extras.join(" "));
            }
        }
    }
}

/// Writes every planned `.m3u` file beside its discs.
/// Never moves, renames or deletes ROM files and never replaces an existing file, not even one that appears while it writes.
pub fn apply_plan(plan: &ScanPlan, data_dir: &Path) -> ApplyResult {
    apply_plan_with(plan, &SaveLayout::device(data_dir))
}

/// [`apply_plan`] with the saves in `layout`.
pub fn apply_plan_with(plan: &ScanPlan, layout: &SaveLayout) -> ApplyResult {
    let mut out = ApplyResult::default();
    let mut systems_created: HashSet<&str> = HashSet::new();

    for group in &plan.groups {
        match apply_group(group, layout) {
            Applied::Created => {
                out.created += 1;
                systems_created.insert(group.system_id.as_str());
            }
            Applied::Skipped => out.skipped_existing += 1,
            Applied::Failed(why) => out.failed.push((group.playlist_name.clone(), why)),
        }
    }

    out.systems = systems_created.len();
    out
}

enum Applied {
    Created,
    Skipped,
    Failed(String),
}

#[cfg(test)]
thread_local! {
    /// Runs right before a playlist is published: a test puts a file there or swaps the folder at the last moment.
    static BEFORE_PUBLISH: std::cell::RefCell<Option<Box<dyn FnMut(&DiscGroup)>>> = std::cell::RefCell::new(None);
}

/// The games whose Continue is among the files to carry, by the start of their names: here and under the playlist's name.
#[cfg(unix)]
fn moment_pairs(carry: &[(PathBuf, PathBuf)]) -> Vec<(PathBuf, PathBuf)> {
    let mut pairs: Vec<_> = carry.iter().filter_map(|(from, to)| Some((base_of(from)?, base_of(to)?))).collect();
    pairs.sort();
    pairs.dedup();
    pairs
}

#[cfg(unix)]
fn apply_group(group: &DiscGroup, layout: &SaveLayout) -> Applied {
    use std::io::Write;

    if !fits_playlist_line(&group.playlist_name) || !group.discs.iter().all(|d| fits_playlist_line(d)) {
        return Applied::Failed("unsafe_filename".into());
    }
    // The very folder the preview looked at, held open: a folder swapped since then (or a link put in its place) drops
    // the group, and the playlist can only land in the folder that is held.
    let Some(dir) = pinned::open_group_dir(group) else { return Applied::Failed("folder_changed".into()) };
    // An existing file of that name, also in another case of letters, stays.
    if exists_case_insensitive(&group.dir, &group.playlist_name) {
        return Applied::Skipped;
    }
    if !group.discs.iter().all(|d| dir.is_file(d)) {
        return Applied::Failed("missing_disc".into());
    }
    let names_lower: HashSet<String> = list_entries(&group.dir)
        .0
        .iter()
        .filter_map(|p| p.file_name().and_then(|n| n.to_str()))
        .map(str::to_lowercase)
        .collect();
    if !group.discs.iter().all(|d| tracks_present(&group.dir, d, &names_lower)) {
        return Applied::Failed("missing_track".into());
    }
    // No game of these files runs from here on, and none is started until the playlist and its saves are all there.
    let bases: Vec<PathBuf> = [&group.discs[0], &group.playlist_name].into_iter().flat_map(|f| layout.state_bases(&group.system_id, &group.dir.join(f))).collect();
    let families = moment_pairs(&group.carry);
    let mut places: Vec<&Path> = bases.iter().map(PathBuf::as_path).collect();
    places.extend(families.iter().flat_map(|(a, b)| [a.as_path(), b.as_path()]));
    let locks = match crate::moments::outside::lock_all(&layout.data, &places) {
        Ok(Some(locks)) => locks,
        Ok(None) => return Applied::Failed("saves_changed".into()),
        Err(e) => return Applied::Failed(e.to_string()),
    };
    let exclusion = |base: &Path| locks.iter().map(Exclusion::of).find(|x| x.covers(base));
    // The saves are as the preview found them, or the set is left alone.
    if plan_saves(layout, &group.system_id, &group.dir, &group.discs, &group.playlist_name).as_ref() != Ok(&group.carry) {
        return Applied::Failed("saves_changed".into());
    }

    let mut content = String::new();
    for disc in &group.discs {
        content.push_str(disc);
        content.push('\n');
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let tmp = format!(".{}.{}-{nanos}.tmp", group.playlist_name, std::process::id());
    let written = (|| {
        let mut f = dir.create_new(&tmp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()
    })();
    if let Err(e) = written {
        dir.remove(&tmp);
        return Applied::Failed(e.to_string());
    }
    // Read it back as the shelf reads a playlist: exactly the planned discs, in order.
    let listed: Option<Vec<String>> = dir.read(&tmp).ok().map(|bytes| {
        let text = String::from_utf8_lossy(&bytes).into_owned();
        sheet_references("m3u", &text)
            .iter()
            .map(|r| match safe_sheet_ref(r) {
                Some(SheetRef::SameDir(f)) => f,
                _ => String::new(),
            })
            .collect()
    });
    if listed.as_ref() != Some(&group.discs) {
        dir.remove(&tmp);
        return Applied::Failed("verify".into());
    }

    // The first disc's saves under the playlist's name, before the playlist shows: copies, never replacing a file.
    let mut made: Vec<&Path> = Vec::new();
    let undo = |made: &[&Path], moments: Vec<Copies>| {
        for p in made {
            let _ = std::fs::remove_file(p);
        }
        moments.into_iter().for_each(Copies::drop_them);
    };
    // A Continue and everything that was one is copied under private names now, and gets its own once the playlist is there:
    // under those names nothing is ever taken back.
    let mut moments: Vec<Copies> = Vec::new();
    for (from, to) in &families {
        let copies = match (exclusion(from), exclusion(to)) {
            (Some(here), Some(there)) => Family::of(from).copy_for(&Family::of(to), &here, &there).map_err(|b| b.to_string()),
            _ => Err("no lock".into()),
        };
        match copies {
            Ok(c) => moments.push(c),
            Err(why) => {
                undo(&made, moments);
                dir.remove(&tmp);
                return Applied::Failed(why);
            }
        }
    }
    for (from, to) in group.carry.iter().filter(|(from, _)| base_of(from).is_none()) {
        match crate::fsutil::copy_if_absent(from, to) {
            Ok(true) => made.push(to),
            Ok(false) => {
                undo(&made, moments);
                dir.remove(&tmp);
                return Applied::Failed("saves_changed".into());
            }
            Err(e) => {
                undo(&made, moments);
                dir.remove(&tmp);
                return Applied::Failed(e.to_string());
            }
        }
    }

    #[cfg(test)]
    BEFORE_PUBLISH.with(|h| {
        if let Some(f) = h.borrow_mut().as_mut() {
            f(group);
        }
    });

    match dir.publish_no_replace(&tmp, &group.playlist_name) {
        Ok(()) => {
            dir.sync();
            for copies in moments {
                // The first disc still has every one of them.
                if let Err(why) = copies.publish() {
                    eprintln!("multi-disc: {}: the Continue stays with the first disc: {why}", group.playlist_name);
                }
            }
            Applied::Created
        }
        Err(e) => {
            dir.remove(&tmp);
            undo(&made, moments);
            match e.kind() {
                std::io::ErrorKind::AlreadyExists => Applied::Skipped,
                std::io::ErrorKind::Unsupported => Applied::Failed("unsupported_folder".into()),
                _ => Applied::Failed(e.to_string()),
            }
        }
    }
}

#[cfg(not(unix))]
fn apply_group(_group: &DiscGroup, _layout: &SaveLayout) -> Applied {
    Applied::Failed("unsupported_folder".into())
}

/// A folder held open by its descriptor, so every name below is looked up in that folder and nowhere else.
#[cfg(unix)]
mod pinned {
    use std::ffi::CString;
    use std::fs::File;
    use std::io::{self, Read};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    use super::DiscGroup;

    pub(super) struct Dir(OwnedFd);

    fn c(name: &[u8]) -> io::Result<CString> {
        CString::new(name).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
    }

    fn fd_or_err(fd: libc::c_int) -> io::Result<OwnedFd> {
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` was just returned by a successful open and is owned by nobody else.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    /// The group's folder, if it is still the one the scan saw (the system folder and the subfolder by device and inode;
    /// the subfolder never through a link).
    pub(super) fn open_group_dir(group: &DiscGroup) -> Option<Dir> {
        let expected = match &group.subfolder {
            Some(name) => group.root.join(name),
            None => group.root.clone(),
        };
        if expected != group.dir || group.root_id.is_none() || group.dir_id.is_none() {
            return None;
        }
        let root = Dir::open(&group.root).ok()?;
        if root.id().ok() != group.root_id {
            return None;
        }
        let dir = match &group.subfolder {
            Some(name) => root.child(name).ok()?,
            None => root,
        };
        (dir.id().ok() == group.dir_id).then_some(dir)
    }

    impl Dir {
        fn open(path: &Path) -> io::Result<Dir> {
            let p = c(path.as_os_str().as_bytes())?;
            // SAFETY: `p` is a NUL-terminated path that outlives the call.
            fd_or_err(unsafe { libc::open(p.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) }).map(Dir)
        }

        fn child(&self, name: &str) -> io::Result<Dir> {
            let n = c(name.as_bytes())?;
            // SAFETY: valid directory descriptor and NUL-terminated name.
            fd_or_err(unsafe {
                libc::openat(self.0.as_raw_fd(), n.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            })
            .map(Dir)
        }

        fn id(&self) -> io::Result<(u64, u64)> {
            // SAFETY: `st` is written by fstat on a valid descriptor.
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            if unsafe { libc::fstat(self.0.as_raw_fd(), &mut st) } != 0 {
                return Err(io::Error::last_os_error());
            }
            #[allow(clippy::unnecessary_cast)]
            Ok((st.st_dev as u64, st.st_ino as u64))
        }

        pub(super) fn is_file(&self, name: &str) -> bool {
            let Ok(n) = c(name.as_bytes()) else { return false };
            // SAFETY: valid descriptor, NUL-terminated name, `st` written by the call.
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            unsafe { libc::fstatat(self.0.as_raw_fd(), n.as_ptr(), &mut st, 0) == 0 && (st.st_mode & libc::S_IFMT) == libc::S_IFREG }
        }

        pub(super) fn create_new(&self, name: &str) -> io::Result<File> {
            let n = c(name.as_bytes())?;
            // SAFETY: valid descriptor and NUL-terminated name; O_EXCL | O_NOFOLLOW never opens what is there.
            let fd = fd_or_err(unsafe {
                libc::openat(
                    self.0.as_raw_fd(),
                    n.as_ptr(),
                    libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    0o644 as libc::c_uint,
                )
            })?;
            Ok(File::from(fd))
        }

        pub(super) fn read(&self, name: &str) -> io::Result<Vec<u8>> {
            let n = c(name.as_bytes())?;
            // SAFETY: valid descriptor and NUL-terminated name.
            let fd = fd_or_err(unsafe { libc::openat(self.0.as_raw_fd(), n.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC) })?;
            let mut out = Vec::new();
            File::from(fd).take(1 << 20).read_to_end(&mut out)?;
            Ok(out)
        }

        pub(super) fn remove(&self, name: &str) {
            if let Ok(n) = c(name.as_bytes()) {
                // SAFETY: valid descriptor and NUL-terminated name.
                unsafe { libc::unlinkat(self.0.as_raw_fd(), n.as_ptr(), 0) };
            }
        }

        pub(super) fn sync(&self) {
            // SAFETY: valid descriptor. A folder some file systems refuse to sync: the file itself is synced already.
            unsafe { libc::fsync(self.0.as_raw_fd()) };
        }

        /// Gives `from` the name `to` only if nothing has it, falling back cleanly on filesystems
        /// without `RENAME_NOREPLACE` or hard links (`AlreadyExists` keeps whatever arrived there).
        pub(super) fn publish_no_replace(&self, from: &str, to: &str) -> io::Result<()> {
            crate::exfat_rename::rename_no_replace_at_fallback(self.0.as_raw_fd(), from, to)
        }
    }
}

fn is_safe_filename(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0'])
        && !matches!(name, "." | "..")
}

fn exists_case_insensitive(dir: &Path, target: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    entries
        .flatten()
        .any(|e| e.file_name().to_str().is_some_and(|n| n.eq_ignore_ascii_case(target)))
}

/// Summary sentence for the preview state.
pub fn preview_summary(games: usize, systems: usize) -> String {
    match (games, systems) {
        (1, _) => "Found 1 multi-disc game in 1 system.".to_string(),
        (n, 1) => format!("Found {n} multi-disc games in 1 system."),
        (n, s) => format!("Found {n} multi-disc games across {s} systems."),
    }
}

/// Summary sentence after `.m3u` playlists were created.
pub fn created_summary(created: usize, systems: usize) -> String {
    match (created, systems) {
        (0, _) => "No playlists were created.".to_string(),
        (1, _) => "Created 1 playlist in 1 system. Refreshing your shelf.".to_string(),
        (n, 1) => format!("Created {n} playlists in 1 system. Refreshing your shelf."),
        (n, s) => format!("Created {n} playlists across {s} systems. Refreshing your shelf."),
    }
}

/// Sample plan for `--snapshot multidisc` visual verification.
pub fn demo_plan() -> ScanPlan {
    let group = |sys_id: &str, sys_name: &str, title: &str, stem: &str, discs: &[&str]| DiscGroup {
        system_id: sys_id.into(),
        system_name: sys_name.into(),
        dir: PathBuf::from(format!("/storage/roms/{sys_id}")),
        title: title.into(),
        playlist_name: format!("{stem}.m3u"),
        playlist_path: PathBuf::from(format!("/storage/roms/{sys_id}/{stem}.m3u")),
        discs: discs.iter().map(|d| (*d).to_string()).collect(),
        ..DiscGroup::default()
    };
    ScanPlan {
        groups: vec![
            group(
                "psx",
                "PlayStation",
                "Final Fantasy VII",
                "Final Fantasy VII (USA)",
                &[
                    "Final Fantasy VII (USA) (Disc 1).chd",
                    "Final Fantasy VII (USA) (Disc 2).chd",
                    "Final Fantasy VII (USA) (Disc 3).chd",
                ],
            ),
            group(
                "psx",
                "PlayStation",
                "Metal Gear Solid",
                "Metal Gear Solid (USA)",
                &[
                    "Metal Gear Solid (USA) (Disc 1).chd",
                    "Metal Gear Solid (USA) (Disc 2).chd",
                ],
            ),
            group(
                "saturn",
                "Sega Saturn",
                "Panzer Dragoon Saga",
                "Panzer Dragoon Saga (USA)",
                &[
                    "Panzer Dragoon Saga (USA) (Disc 1).chd",
                    "Panzer Dragoon Saga (USA) (Disc 2).chd",
                    "Panzer Dragoon Saga (USA) (Disc 3).chd",
                    "Panzer Dragoon Saga (USA) (Disc 4).chd",
                ],
            ),
            group(
                "gamecube",
                "GameCube",
                "Tales of Symphonia",
                "Tales of Symphonia (USA)",
                &[
                    "Tales of Symphonia (USA) (Disc 1).rvz",
                    "Tales of Symphonia (USA) (Disc 2).rvz",
                ],
            ),
        ],
        systems_affected: 3,
        existing_m3u_skipped: 1,
        read_only_folders: 0,
        read_only_candidates: 0,
        held_back: Vec::new(),
    }
}

/// Sample sets left as they are, for `--snapshot multidisc:held`.
pub fn demo_held_back() -> Vec<HeldBack> {
    vec![
        HeldBack { system_name: "PlayStation".into(), title: "Parasite Eve".into(), reason: HoldReason::SavesOnSeveralDiscs },
        HeldBack { system_name: "Sega Saturn".into(), title: "Grandia".into(), reason: HoldReason::Incomplete },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    #[test]
    fn parses_common_disc_naming_patterns_and_keeps_regions_separate() {
        let cases = [
            ("Final Fantasy VII (USA) (Disc 1)", "Final Fantasy VII (USA)", DiscOrder::Number(1)),
            ("Final Fantasy VII (USA) (Disc 2)", "Final Fantasy VII (USA)", DiscOrder::Number(2)),
            ("Final Fantasy VII (Europe) (Disc 1)", "Final Fantasy VII (Europe)", DiscOrder::Number(1)),
            ("Policenauts (Japan) (Disk A)", "Policenauts (Japan)", DiscOrder::Letter('A')),
            ("Policenauts (Japan) (Disk B)", "Policenauts (Japan)", DiscOrder::Letter('B')),
            ("Snatcher (USA) (CD 1)", "Snatcher (USA)", DiscOrder::Number(1)),
            ("Snatcher (USA) (CD2)", "Snatcher (USA)", DiscOrder::Number(2)),
            ("Chrono Cross (USA) [Disc 01]", "Chrono Cross (USA)", DiscOrder::Number(1)),
            ("LaserActive Game (USA) (Side A)", "LaserActive Game (USA)", DiscOrder::Letter('A')),
            ("LaserActive Game (USA) (Side B)", "LaserActive Game (USA)", DiscOrder::Letter('B')),
            ("Shenmue (USA) (Disc 1 of 3)", "Shenmue (USA)", DiscOrder::Number(1)),
            ("Shenmue (USA) Disc 2 of 3", "Shenmue (USA)", DiscOrder::Number(2)),
            ("Xenogears - Disc 1", "Xenogears", DiscOrder::Number(1)),
            ("Xenogears_CD2", "Xenogears", DiscOrder::Number(2)),
        ];
        for (stem, want_base, want_order) in cases {
            let parsed = parse_disc_stem(stem).unwrap_or_else(|| panic!("expected disc match for {stem:?}"));
            assert_eq!(parsed.base_stem, want_base, "stem={stem:?}");
            assert_eq!(parsed.order, want_order, "stem={stem:?}");
        }

        // Mixed regions produce distinct group keys.
        let usa = parse_disc_stem("Final Fantasy VII (USA) (Disc 1)").unwrap();
        let eur = parse_disc_stem("Final Fantasy VII (Europe) (Disc 1)").unwrap();
        assert_ne!(usa.group_key, eur.group_key);

        assert_eq!(parse_disc_stem("Game (CD-i) (Disc 2)").unwrap().order, DiscOrder::Number(2), "the console's name, then the disc");

        // False positives must never match.
        for single in [
            "Discworld (USA)",
            "Sidewinder (USA)",
            "Sonic CD (USA)",
            "CD-i Demo",
            "Game (CD-i)",
            "Game [CD-i] (Europe)",
            "Game (CD-I)",
            "Final Fantasy VII (USA)",
            "Game (Disc 0)",
            "2001 A Space Odyssey",
        ] {
            assert_eq!(parse_disc_stem(single), None, "must not match single-disc title {single:?}");
        }
    }

    #[test]
    fn groups_discs_skips_existing_m3u_and_collapses_library_shelf_to_one_game() {
        let dir = TestDir::new("multidisc-e2e");
        let psx = dir.join("roms/psx");
        let saturn = dir.join("roms/saturn");
        std::fs::create_dir_all(&psx).unwrap();
        std::fs::create_dir_all(&saturn).unwrap();

        // Loose 3-disc USA set + 2-disc Europe set (must stay separate!).
        for f in [
            "Final Fantasy VII (USA) (Disc 3).chd",
            "Final Fantasy VII (USA) (Disc 1).chd",
            "Final Fantasy VII (USA) (Disc 2).chd",
            "Final Fantasy VII (Europe) (Disc 2).chd",
            "Final Fantasy VII (Europe) (Disc 1).chd",
            "Crash Bandicoot (USA).chd",
            "Solo Disc (USA) (Disc 1).chd",
        ] {
            std::fs::write(psx.join(f), b"chd").unwrap();
        }

        // Already organized set: must be left untouched!
        std::fs::write(psx.join("Chrono Cross (USA).m3u"), "Chrono Cross (USA) (Disc 1).chd\nChrono Cross (USA) (Disc 2).chd\n").unwrap();
        std::fs::write(psx.join("Chrono Cross (USA) (Disc 1).chd"), b"chd").unwrap();
        std::fs::write(psx.join("Chrono Cross (USA) (Disc 2).chd"), b"chd").unwrap();

        // Saturn Disk A / Disk B set.
        std::fs::write(saturn.join("Policenauts (Japan) (Disk B).chd"), b"chd").unwrap();
        std::fs::write(saturn.join("Policenauts (Japan) (Disk A).chd"), b"chd").unwrap();

        let cfg = dir.join("es_systems.cfg");
        std::fs::write(
            &cfg,
            format!(
                "<systemList>\
                 <system><name>psx</name><fullname>PlayStation</fullname><path>{}</path><extension>.chd .cue .m3u</extension></system>\
                 <system><name>saturn</name><fullname>Sega Saturn</fullname><path>{}</path><extension>.chd .cue .m3u</extension></system>\
                 </systemList>",
                psx.display(),
                saturn.display()
            ),
        )
        .unwrap();

        // Before organizing: PSX shows 8 entries (3 FF7 USA + 2 FF7 EU + Crash + Solo + Chrono Cross m3u).
        let before = library::load(&cfg).unwrap();
        let psx_before = before.iter().find(|s| s.name == "psx").unwrap();
        assert_eq!(psx_before.games.len(), 8, "before organize: {:?}", psx_before.games);
        let saturn_before = before.iter().find(|s| s.name == "saturn").unwrap();
        assert_eq!(saturn_before.games.len(), 2);

        let data = dir.join("data");
        let plan = scan_catalog_with(&cfg, &data, &SaveLayout::at(&dir.join("states"))).unwrap();
        assert_eq!(plan.groups.len(), 3, "FF7 USA, FF7 EU, Policenauts: {:?}", plan.groups);
        assert_eq!(plan.systems_affected, 2);
        assert_eq!(plan.existing_m3u_skipped, 1);
        assert_eq!(plan.read_only_folders, 0);

        let ff7_usa = plan.groups.iter().find(|g| g.playlist_name == "Final Fantasy VII (USA).m3u").unwrap();
        assert_eq!(
            ff7_usa.discs,
            vec![
                "Final Fantasy VII (USA) (Disc 1).chd",
                "Final Fantasy VII (USA) (Disc 2).chd",
                "Final Fantasy VII (USA) (Disc 3).chd",
            ]
        );
        assert_eq!(ff7_usa.title, "Final Fantasy VII (USA)");

        let ff7_eu = plan.groups.iter().find(|g| g.playlist_name == "Final Fantasy VII (Europe).m3u").unwrap();
        assert_eq!(ff7_eu.discs, vec!["Final Fantasy VII (Europe) (Disc 1).chd", "Final Fantasy VII (Europe) (Disc 2).chd"]);
        assert_eq!(ff7_eu.title, "Final Fantasy VII (Europe)");

        let police = plan.groups.iter().find(|g| g.playlist_name == "Policenauts (Japan).m3u").unwrap();
        assert_eq!(police.discs, vec!["Policenauts (Japan) (Disk A).chd", "Policenauts (Japan) (Disk B).chd"]);

        // Apply plan!
        let applied = apply_plan(&plan, &data);
        assert_eq!(applied.created, 3);
        assert_eq!(applied.systems, 2);
        assert!(applied.failed.is_empty());

        // Existing Chrono Cross .m3u and every original disc file are untouched!
        assert_eq!(
            std::fs::read_to_string(psx.join("Chrono Cross (USA).m3u")).unwrap(),
            "Chrono Cross (USA) (Disc 1).chd\nChrono Cross (USA) (Disc 2).chd\n"
        );
        assert!(psx.join("Final Fantasy VII (USA) (Disc 1).chd").is_file());
        assert!(psx.join("Final Fantasy VII (USA) (Disc 2).chd").is_file());
        assert!(psx.join("Final Fantasy VII (USA) (Disc 3).chd").is_file());
        assert_eq!(
            std::fs::read_to_string(psx.join("Final Fantasy VII (USA).m3u")).unwrap(),
            "Final Fantasy VII (USA) (Disc 1).chd\nFinal Fantasy VII (USA) (Disc 2).chd\nFinal Fantasy VII (USA) (Disc 3).chd\n"
        );

        // After organizing: PSX shows 5 clean games (Chrono Cross, Crash, FF7 EU, FF7 USA, Solo), Saturn shows 1!
        let after = library::load(&cfg).unwrap();
        let psx_after = after.iter().find(|s| s.name == "psx").unwrap();
        assert_eq!(psx_after.games.len(), 5, "after organize: {:?}", psx_after.games);
        let ff7_entries: Vec<_> = psx_after.games.iter().filter(|g| g.name.starts_with("Final Fantasy VII")).collect();
        assert_eq!(ff7_entries.len(), 2, "one per region: {ff7_entries:?}");
        assert!(ff7_entries.iter().all(|g| g.path.extension().and_then(|e| e.to_str()) == Some("m3u")));

        let saturn_after = after.iter().find(|s| s.name == "saturn").unwrap();
        assert_eq!(saturn_after.games.len(), 1);
        assert_eq!(saturn_after.games[0].name, "Policenauts");
        assert_eq!(saturn_after.games[0].path, saturn.join("Policenauts (Japan).m3u"));

        // Running scan again finds 0 new groups (idempotent!).
        let second = scan_catalog(&cfg, &data).unwrap();
        assert!(second.groups.is_empty(), "idempotent second scan: {:?}", second.groups);
    }

    #[test]
    fn path_traversal_and_absolute_paths_in_m3u_are_ignored() {
        let dir = TestDir::new("multidisc-traversal");
        let psx = dir.join("roms/psx");
        let outside = dir.join("roms/secret.chd");
        std::fs::create_dir_all(&psx).unwrap();
        std::fs::write(&outside, b"secret").unwrap();
        std::fs::write(psx.join("Evil.m3u"), "../secret.chd\n/etc/passwd\nC:\\Windows\\system.chd\nSub/..\n").unwrap();
        std::fs::write(psx.join("Game (USA) (CD 1).chd"), b"1").unwrap();
        std::fs::write(psx.join("Game (USA) (CD 2).chd"), b"2").unwrap();

        // safe_sheet_ref rejects every traversal/absolute form.
        for bad in ["../secret.chd", "Sub/../../secret.chd", "Sub/..", "Sub/.", "/etc/passwd", "C:\\foo.chd", "D:foo.chd", ".hidden.chd", "Sub/.hidden.chd", "a/../b/c.chd", "a/b/../../../c.chd", "a//c.chd", "a/.b/c.chd", "1/2/3/4/5/6/7/8/9/c.chd"] {
            assert_eq!(safe_sheet_ref(bad), None, "must reject {bad:?}");
        }
        assert_eq!(safe_sheet_ref("./Game (USA) (CD 1).chd"), Some(SheetRef::SameDir("Game (USA) (CD 1).chd".into())));
        assert_eq!(safe_sheet_ref("Sub\\Disc 1.cue"), Some(SheetRef::Subdir("Sub".into(), "Disc 1.cue".into())));
        assert_eq!(safe_sheet_ref(".\\discs\\ff7\\Disc 1.chd"), Some(SheetRef::Subdir("discs/ff7".into(), "Disc 1.chd".into())));

        // Scanner does not crash and still discovers the legitimate CD 1/CD 2 pair.
        let plan = scan_system_dir("psx", "PlayStation", &psx, &["chd".into(), "m3u".into()], &SaveLayout::at(&dir.join("states")));
        assert_eq!(plan.groups.len(), 1);
        assert_eq!(plan.groups[0].playlist_name, "Game (USA).m3u");
    }

    #[test]
    fn android_saf_placeholder_folders_are_reported_read_only_and_never_written() {
        let dir = TestDir::new("multidisc-saf");
        let data = dir.join("data");
        let saf_psx = data.join("picked/ROMs-12345678/psx");
        std::fs::create_dir_all(&saf_psx).unwrap();
        std::fs::write(saf_psx.join("Legend of Dragoon (USA) (Disc 1).chd"), b"1").unwrap();
        std::fs::write(saf_psx.join("Legend of Dragoon (USA) (Disc 2).chd"), b"2").unwrap();

        let cfg = dir.join("es_systems.cfg");
        std::fs::write(
            &cfg,
            format!(
                "<systemList><system><name>psx</name><fullname>PlayStation</fullname><path>{}</path><extension>.chd .m3u</extension></system></systemList>",
                saf_psx.display()
            ),
        )
        .unwrap();

        let plan = scan_catalog(&cfg, &data).unwrap();
        assert!(plan.groups.is_empty(), "must never plan writes into SAF placeholder mirrors");
        assert_eq!(plan.read_only_folders, 1);
        assert_eq!(plan.read_only_candidates, 1);
        assert!(!saf_psx.join("Legend of Dragoon (USA).m3u").exists());
    }

    #[test]
    fn mixed_subfolder_does_not_hide_unrelated_single_disc_game() {
        let dir = TestDir::new("multidisc-mixed-sub");
        let psx = dir.join("roms/psx");
        let fav = psx.join("Favorites");
        std::fs::create_dir_all(&fav).unwrap();
        std::fs::write(fav.join("Metal Gear Solid (USA) (Disc 1).chd"), b"1").unwrap();
        std::fs::write(fav.join("Metal Gear Solid (USA) (Disc 2).chd"), b"2").unwrap();
        std::fs::write(fav.join("Tekken 3 (USA).chd"), b"3").unwrap();

        let plan = scan_system_dir("psx", "PlayStation", &psx, &["chd".into(), "m3u".into()], &SaveLayout::at(&dir.join("states")));
        assert!(plan.groups.is_empty(), "mixed subfolder skipped so Tekken 3 stays visible");
    }
    fn psx_exts() -> Vec<String> {
        vec!["chd".into(), "cue".into(), "bin".into(), "m3u".into()]
    }

    fn put(dir: &Path, files: &[(&str, &[u8])]) {
        for (name, bytes) in files {
            let p = dir.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        }
    }

    fn temp_leftovers(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .filter(|n| n.ends_with(".tmp"))
            .collect()
    }

    fn set_before_publish(f: impl FnMut(&DiscGroup) + 'static) {
        BEFORE_PUBLISH.with(|h| *h.borrow_mut() = Some(Box::new(f)));
    }

    fn clear_before_publish() {
        BEFORE_PUBLISH.with(|h| *h.borrow_mut() = None);
    }

    #[test]
    fn a_playlist_that_appears_before_publishing_keeps_its_bytes() {
        let dir = TestDir::new("multidisc-race");
        let psx = dir.join("roms/psx");
        put(&psx, &[("Game (USA) (Disc 1).chd", b"1"), ("Game (USA) (Disc 2).chd", b"2")]);
        let layout = SaveLayout::at(&dir.join("states"));
        let plan = scan_system_dir("psx", "PlayStation", &psx, &psx_exts(), &layout);
        assert_eq!(plan.groups.len(), 1);

        // A sync tool writes the player's own playlist after every check and before the organizer publishes.
        let own = psx.join("Game (USA).m3u");
        let target = own.clone();
        set_before_publish(move |_| std::fs::write(&target, b"my own order\nGame (USA) (Disc 2).chd\n").unwrap());
        let res = apply_plan_with(&plan, &layout);
        clear_before_publish();

        assert_eq!(std::fs::read(&own).unwrap(), b"my own order\nGame (USA) (Disc 2).chd\n");
        assert_eq!((res.created, res.skipped_existing), (0, 1), "{res:?}");
        assert!(res.failed.is_empty(), "{res:?}");
        assert!(temp_leftovers(&psx).is_empty(), "{:?}", temp_leftovers(&psx));

        // A second run over the same plan leaves it as well.
        let again = apply_plan_with(&plan, &layout);
        assert_eq!((again.created, again.skipped_existing), (0, 1));
        assert_eq!(std::fs::read(&own).unwrap(), b"my own order\nGame (USA) (Disc 2).chd\n");
        assert!(temp_leftovers(&psx).is_empty());
    }

    #[test]
    fn a_playlist_in_another_case_after_the_preview_is_kept() {
        let dir = TestDir::new("multidisc-case");
        let psx = dir.join("roms/psx");
        put(&psx, &[("Game (USA) (Disc 1).chd", b"1"), ("Game (USA) (Disc 2).chd", b"2")]);
        let layout = SaveLayout::at(&dir.join("states"));
        let plan = scan_system_dir("psx", "PlayStation", &psx, &psx_exts(), &layout);
        std::fs::write(psx.join("game (usa).M3U"), b"mine\n").unwrap();
        let res = apply_plan_with(&plan, &layout);
        assert_eq!((res.created, res.skipped_existing), (0, 1));
        assert!(!psx.join("Game (USA).m3u").exists());
        assert_eq!(std::fs::read(psx.join("game (usa).M3U")).unwrap(), b"mine\n");
        assert!(temp_leftovers(&psx).is_empty());
    }

    #[test]
    fn a_subfolder_swapped_after_the_preview_drops_the_group() {
        let dir = TestDir::new("multidisc-swap");
        let psx = dir.join("roms/psx");
        let sub = psx.join("Game");
        put(&sub, &[("Game (USA) (Disc 1).chd", b"1"), ("Game (USA) (Disc 2).chd", b"2")]);
        let layout = SaveLayout::at(&dir.join("states"));
        let plan = scan_system_dir("psx", "PlayStation", &psx, &psx_exts(), &layout);
        assert_eq!(plan.groups.len(), 1);

        // The folder is replaced by another one of the same name holding the same file names.
        std::fs::rename(&sub, psx.join("Game-old")).unwrap();
        put(&sub, &[("Game (USA) (Disc 1).chd", b"other 1"), ("Game (USA) (Disc 2).chd", b"other 2")]);
        let res = apply_plan_with(&plan, &layout);
        assert_eq!(res.created, 0);
        assert_eq!(res.failed, vec![("Game (USA).m3u".to_string(), "folder_changed".to_string())]);
        assert!(!sub.join("Game (USA).m3u").exists());
        assert!(!psx.join("Game-old/Game (USA).m3u").exists());
        assert!(temp_leftovers(&sub).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_folder_is_never_scanned_or_written() {
        let dir = TestDir::new("multidisc-link");
        let psx = dir.join("roms/psx");
        let elsewhere = dir.join("elsewhere");
        put(&elsewhere, &[("Game (USA) (Disc 1).chd", b"1"), ("Game (USA) (Disc 2).chd", b"2")]);
        std::fs::create_dir_all(&psx).unwrap();
        std::os::unix::fs::symlink(&elsewhere, psx.join("Linked")).unwrap();
        let plan = scan_system_dir("psx", "PlayStation", &psx, &psx_exts(), &SaveLayout::at(&dir.join("states")));
        assert!(plan.groups.is_empty(), "{:?}", plan.groups);
        assert!(!elsewhere.join("Game (USA).m3u").exists());
    }

    #[test]
    fn first_disc_saves_carry_over_to_the_playlist_and_swanstation_stays_apart() {
        let dir = TestDir::new("multidisc-saves");
        let psx = dir.join("roms/psx");
        let states = dir.join("states");
        put(&psx, &[("Game (USA) (Disc 1).chd", b"1"), ("Game (USA) (Disc 2).chd", b"2"), ("Game (USA) (Disc 1).srm", b"card")]);
        put(
            &states,
            &[
                ("psx/Game (USA) (Disc 1).pstate", b"slot1"),
                ("psx/Game (USA) (Disc 1).pstate.png", b"pic"),
                ("psx/Game (USA) (Disc 1).pstate.auto.z", b"auto"),
                ("psx/.cores/swanstation/Game (USA) (Disc 1).pstate2", b"swan"),
                // Another game whose name starts the same is not this game's.
                ("psx/Game (USA) (Disc 1) Demo.pstate", b"other"),
            ],
        );
        let layout = SaveLayout::at(&states);
        let plan = scan_system_dir("psx", "PlayStation", &psx, &psx_exts(), &layout);
        assert!(plan.held_back.is_empty(), "{:?}", plan.held_back);
        assert_eq!(plan.groups.len(), 1);
        let res = apply_plan_with(&plan, &layout);
        assert_eq!(res.created, 1, "{res:?}");

        // Where the shelf looks for the playlist's saves: the same files, under the playlist's name.
        let base = |stem: &str| states.join("psx").join(stem);
        let pl = Path::new("Game (USA).m3u");
        assert_eq!(layout.state_bases("psx", &psx.join(pl))[0], base("Game (USA)"));
        assert_eq!(std::fs::read(crate::slots::state_path(&base("Game (USA)"), 0)).unwrap(), b"slot1");
        assert_eq!(std::fs::read(crate::slots::auto_path(&base("Game (USA)"))).unwrap(), b"auto");
        assert_eq!(std::fs::read(states.join("psx/Game (USA).pstate.png")).unwrap(), b"pic");
        assert_eq!(std::fs::read(psx.join("Game (USA).srm")).unwrap(), b"card");
        let swan = crate::frozen_phone::swanstation_state_base(&base("Game (USA)"), crate::frozen_phone::SWANSTATION_CORE);
        assert_eq!(std::fs::read(crate::slots::state_path(&swan, 2)).unwrap(), b"swan");
        // SwanStation's moment stays in its own place, PCSX ReARMed's in its own.
        assert!(!crate::slots::state_path(&base("Game (USA)"), 2).exists());
        assert!(!crate::slots::state_path(&swan, 0).exists());
        assert!(!states.join("psx/Game (USA) Demo.pstate").exists());
        // The first disc keeps everything it had.
        assert_eq!(std::fs::read(states.join("psx/Game (USA) (Disc 1).pstate")).unwrap(), b"slot1");
        assert_eq!(std::fs::read(psx.join("Game (USA) (Disc 1).srm")).unwrap(), b"card");
    }

    #[test]
    fn competing_saves_or_a_taken_name_leave_the_set_alone_with_a_reason() {
        let dir = TestDir::new("multidisc-save-conflicts");
        let psx = dir.join("roms/psx");
        let states = dir.join("states");
        put(
            &psx,
            &[
                ("Both (Disc 1).chd", b"1"),
                ("Both (Disc 2).chd", b"2"),
                ("Later (Disc 1).chd", b"1"),
                ("Later (Disc 2).chd", b"2"),
                ("Later (Disc 2).srm", b"card"),
                ("Taken (Disc 1).chd", b"1"),
                ("Taken (Disc 2).chd", b"2"),
                ("Taken.chd", b"single"),
                ("Ghost (Disc 1).chd", b"1"),
                ("Ghost (Disc 2).chd", b"2"),
            ],
        );
        put(&states, &[("psx/Both (Disc 1).pstate", b"a"), ("psx/Both (Disc 2).pstate.auto.z", b"b"), ("psx/Ghost.pstate", b"old")]);
        let layout = SaveLayout::at(&states);
        let plan = scan_system_dir("psx", "PlayStation", &psx, &psx_exts(), &layout);
        assert!(plan.groups.is_empty(), "{:?}", plan.groups);
        let mut why: Vec<(String, HoldReason)> = plan.held_back.iter().map(|h| (h.title.clone(), h.reason)).collect();
        why.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            why,
            vec![
                ("Both".to_string(), HoldReason::SavesOnSeveralDiscs),
                ("Ghost".to_string(), HoldReason::NameTaken),
                ("Later".to_string(), HoldReason::SavesOnLaterDisc),
                ("Taken".to_string(), HoldReason::NameTaken),
            ]
        );
        for h in &plan.held_back {
            assert!(!h.reason.text().is_empty());
        }
    }

    #[test]
    fn saves_that_change_after_the_preview_stop_the_group() {
        let dir = TestDir::new("multidisc-save-race");
        let psx = dir.join("roms/psx");
        let states = dir.join("states");
        put(&psx, &[("Game (Disc 1).chd", b"1"), ("Game (Disc 2).chd", b"2")]);
        put(&states, &[("psx/Game (Disc 1).pstate", b"a")]);
        let layout = SaveLayout::at(&states);
        let plan = scan_system_dir("psx", "PlayStation", &psx, &psx_exts(), &layout);
        assert_eq!(plan.groups.len(), 1);
        put(&states, &[("psx/Game (Disc 2).pstate", b"b")]);
        let res = apply_plan_with(&plan, &layout);
        assert_eq!(res.failed, vec![("Game.m3u".to_string(), "saves_changed".to_string())]);
        assert!(!psx.join("Game.m3u").exists());
        assert!(!states.join("psx/Game.pstate").exists());
    }

    #[test]
    fn copied_saves_are_taken_back_when_the_playlist_is_not_published() {
        let dir = TestDir::new("multidisc-save-undo");
        let psx = dir.join("roms/psx");
        let states = dir.join("states");
        put(&psx, &[("Game (Disc 1).chd", b"1"), ("Game (Disc 2).chd", b"2")]);
        put(&states, &[("psx/Game (Disc 1).pstate", b"a")]);
        let layout = SaveLayout::at(&states);
        let plan = scan_system_dir("psx", "PlayStation", &psx, &psx_exts(), &layout);
        let target = psx.join("Game.m3u");
        set_before_publish(move |_| std::fs::write(&target, b"theirs\n").unwrap());
        let res = apply_plan_with(&plan, &layout);
        clear_before_publish();
        assert_eq!(res.skipped_existing, 1);
        assert_eq!(std::fs::read(psx.join("Game.m3u")).unwrap(), b"theirs\n");
        assert!(!states.join("psx/Game.pstate").exists(), "the copy made for the playlist goes again");
        assert_eq!(std::fs::read(states.join("psx/Game (Disc 1).pstate")).unwrap(), b"a");
    }

    #[test]
    fn only_whole_sets_with_their_tracks_and_plain_names_are_grouped() {
        let dir = TestDir::new("multidisc-whole-sets");
        let psx = dir.join("roms/psx");
        put(
            &psx,
            &[
                // 1 and 3 of 3: disc 2 is missing.
                ("Gap (Disc 1 of 3).chd", b"1"),
                ("Gap (Disc 3 of 3).chd", b"3"),
                // Disc 1 twice.
                ("Twice (Disc 1).chd", b"1"),
                ("Twice [Disc 1].chd", b"1"),
                ("Twice (Disc 2).chd", b"2"),
                // Says "of 3" but only two are here.
                ("Short (Disc 1 of 3).chd", b"1"),
                ("Short (Disc 2 of 3).chd", b"2"),
                // A cue without its track file.
                ("Cued (Disc 1).cue", b"FILE \"Cued (Disc 1).bin\" BINARY\n"),
                ("Cued (Disc 1).bin", b"t"),
                ("Cued (Disc 2).cue", b"FILE \"Cued (Disc 2).bin\" BINARY\n"),
                // A name the playlist would read as a comment.
                ("#Hash (Disc 1).chd", b"1"),
                ("#Hash (Disc 2).chd", b"2"),
                // A whole set of cues with their tracks.
                ("Fine (Disc 1).cue", b"FILE \"Fine (Disc 1).bin\" BINARY\n"),
                ("Fine (Disc 1).bin", b"t"),
                ("Fine (Disc 2).cue", b"FILE \"fine (disc 2).BIN\" BINARY\n"),
                ("Fine (Disc 2).bin", b"t"),
            ],
        );
        let plan = scan_system_dir("psx", "PlayStation", &psx, &psx_exts(), &SaveLayout::at(&dir.join("states")));
        assert_eq!(plan.groups.iter().map(|g| g.playlist_name.as_str()).collect::<Vec<_>>(), vec!["Fine.m3u"]);
        let mut why: Vec<(String, HoldReason)> = plan.held_back.iter().map(|h| (h.title.clone(), h.reason)).collect();
        why.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            why,
            vec![
                ("#hash".to_string(), HoldReason::UnsafeName),
                ("Cued".to_string(), HoldReason::MissingTrack),
                ("Gap".to_string(), HoldReason::Incomplete),
                ("Short".to_string(), HoldReason::Incomplete),
                ("Twice".to_string(), HoldReason::Incomplete),
            ]
            .into_iter()
            .map(|(t, r)| (title_case(&display_name(&t)), r))
            .collect::<Vec<_>>()
        );
        let res = apply_plan(&ScanPlan { groups: plan.groups.clone(), ..ScanPlan::default() }, &dir.join("data"));
        assert_eq!(res.created, 1);
        let back = std::fs::read_to_string(psx.join("Fine.m3u")).unwrap();
        assert_eq!(sheet_references("m3u", &back), vec!["Fine (Disc 1).cue", "Fine (Disc 2).cue"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_line_break_in_a_disc_name_is_never_written() {
        let dir = TestDir::new("multidisc-newline");
        let psx = dir.join("roms/psx");
        put(&psx, &[("Bro\nken (Disc 1).chd", b"1"), ("Bro\nken (Disc 2).chd", b"2")]);
        let plan = scan_system_dir("psx", "PlayStation", &psx, &psx_exts(), &SaveLayout::at(&dir.join("states")));
        assert!(plan.groups.is_empty(), "{:?}", plan.groups);
        assert_eq!(plan.held_back.iter().map(|h| h.reason).collect::<Vec<_>>(), vec![HoldReason::UnsafeName]);
    }

    #[test]
    fn a_subfolder_with_a_lone_bin_or_two_sets_is_not_collapsed() {
        let dir = TestDir::new("multidisc-lone-bin");
        let psx = dir.join("roms/psx");
        put(
            &psx.join("Collection"),
            &[("Game (Disc 1).chd", b"1"), ("Game (Disc 2).chd", b"2"), ("Homebrew Demo.bin", b"demo")],
        );
        put(
            &psx.join("Pair"),
            &[("One (Disc 1).chd", b"1"), ("One (Disc 2).chd", b"2"), ("Two (Disc 1).chd", b"1"), ("Two (Disc 2).chd", b"2")],
        );
        // A cue's own track is no game of its own: this folder is fine.
        put(
            &psx.join("Tracks"),
            &[
                ("Solo (Disc 1).cue", b"FILE \"Solo (Disc 1).bin\" BINARY\n"),
                ("Solo (Disc 1).bin", b"t"),
                ("Solo (Disc 2).cue", b"FILE \"Solo (Disc 2).bin\" BINARY\n"),
                ("Solo (Disc 2).bin", b"t"),
            ],
        );
        let plan = scan_system_dir("psx", "PlayStation", &psx, &psx_exts(), &SaveLayout::at(&dir.join("states")));
        assert_eq!(plan.groups.iter().map(|g| g.playlist_name.as_str()).collect::<Vec<_>>(), vec!["Solo.m3u"]);
        let mut held: Vec<(String, HoldReason)> = plan.held_back.iter().map(|h| (h.title.clone(), h.reason)).collect();
        held.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            held,
            vec![
                ("Game".to_string(), HoldReason::MixedFolder),
                ("One".to_string(), HoldReason::MixedFolder),
                ("Two".to_string(), HoldReason::MixedFolder),
            ]
        );
    }
}
