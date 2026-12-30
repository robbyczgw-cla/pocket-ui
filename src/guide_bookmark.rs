//! Shared schema-v2 reading bookmark persistence for the in-game table reader and dual-screen live guide readers.
//!
//! Used by Linux (`game_table`, `live_guide`, `app_live_guide`), Android Handheld (`lower_reading`),
//! and Android Player (`player_lower` JNI bookmark save-back) so all platforms read and write the
//! exact same `<data>/game-table/<system>/<stem>-<hash>.json` file with atomic `.bak` writes and
//! per-file locking.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Folder under `data_dir` where per-game table state JSON files live.
pub const STATE_FOLDER: &str = "game-table";
/// Maximum characters kept in a game table note.
pub const NOTE_MAX: usize = 500;
/// Maximum characters accepted for a persisted `active_map` or `active_guide` name.
/// Longer values are dropped to `None` on load/normalize so corrupt state files cannot bloat IPC payloads.
pub const ACTIVE_NAME_MAX: usize = 512;
/// Hard UTF-8 byte ceiling for bookmark JSON payloads exchanged over JNI/Intent extras.
/// Larger payloads are omitted completely rather than truncated mid-JSON.
pub const MAX_BOOKMARK_JSON_BYTES: usize = 8 * 1024;
/// Current JSON schema version for table state files (v2 adds viewport zoom/pan, map selection, and guide sub-line;
/// v1 files load losslessly with default viewport values).
pub const STATE_VERSION: u32 = 2;
/// Minimum supported image zoom in per-mille (1000 = 1.0x fit).
pub const ZOOM_MIN_MILLI: u16 = 1000;
/// Maximum supported image zoom in per-mille (4000 = 4.0x).
pub const ZOOM_MAX_MILLI: u16 = 4000;
/// Centered normalized pan position in per-mille (500 = 0.5).
pub const PAN_CENTER_MILLI: u16 = 500;
/// Upper bound of normalized pan position in per-mille (1000 = 1.0).
pub const PAN_MAX_MILLI: u16 = 1000;

/// Tabs shown in the in-game and live dual-screen table readers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    Manual,
    Map,
    Guide,
    Notes,
    Phone,
}

impl Tab {
    /// Short English label for UI tabs and hints (translated via `i18n`).
    pub fn label(self) -> &'static str {
        match self {
            Tab::Manual => "Game manual",
            Tab::Map => "Map",
            Tab::Guide => "Guide",
            Tab::Notes => "Notes",
            Tab::Phone => "Phone",
        }
    }
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// Resolution-independent image zoom and normalized pan position stored in [`TableState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReaderViewport {
    /// Zoom in per-mille (`1000` = 1.0x fit, clamped to `1000..=4000`; `0` normalizes to `1000`).
    pub zoom_milli: u16,
    /// Normalized viewport center X in `0..=1000` (`0.0..=1.0`, `500` = centered).
    pub pan_x_milli: u16,
    /// Normalized viewport center Y in `0..=1000` (`0.0..=1.0`, `500` = centered).
    pub pan_y_milli: u16,
}

impl Default for ReaderViewport {
    fn default() -> Self {
        ReaderViewport {
            zoom_milli: ZOOM_MIN_MILLI,
            pan_x_milli: PAN_CENTER_MILLI,
            pan_y_milli: PAN_CENTER_MILLI,
        }
    }
}

impl ReaderViewport {
    /// Builds a clamped viewport from floating-point zoom (`1.0..=4.0`) and normalized pan (`0.0..=1.0`).
    /// Non-finite values fall back to centered 1.0x fit.
    pub fn from_normalized(zoom: f32, pan_x: f32, pan_y: f32) -> Self {
        let z = if zoom.is_finite() {
            (zoom.clamp(1.0, 4.0) * 1000.0).round() as u16
        } else {
            ZOOM_MIN_MILLI
        };
        let px = if pan_x.is_finite() {
            (pan_x.clamp(0.0, 1.0) * 1000.0).round() as u16
        } else {
            PAN_CENTER_MILLI
        };
        let py = if pan_y.is_finite() {
            (pan_y.clamp(0.0, 1.0) * 1000.0).round() as u16
        } else {
            PAN_CENTER_MILLI
        };
        ReaderViewport { zoom_milli: z, pan_x_milli: px, pan_y_milli: py }.normalized()
    }

    /// Clamps out-of-range persisted values into the valid domain.
    pub fn normalized(self) -> Self {
        let zoom_milli = if self.zoom_milli == 0 {
            ZOOM_MIN_MILLI
        } else {
            self.zoom_milli.clamp(ZOOM_MIN_MILLI, ZOOM_MAX_MILLI)
        };
        ReaderViewport {
            zoom_milli,
            pan_x_milli: self.pan_x_milli.min(PAN_MAX_MILLI),
            pan_y_milli: self.pan_y_milli.min(PAN_MAX_MILLI),
        }
    }

    pub fn is_default(&self) -> bool {
        self.normalized() == ReaderViewport::default()
    }

    pub fn zoom(&self) -> f32 {
        f32::from(self.normalized().zoom_milli) / 1000.0
    }

    pub fn pan_x(&self) -> f32 {
        f32::from(self.normalized().pan_x_milli) / 1000.0
    }

    pub fn pan_y(&self) -> f32 {
        f32::from(self.normalized().pan_y_milli) / 1000.0
    }
}

/// Per-game note and reading bookmarks stored at `<data>/game-table/<system>/<stem>-<hash>.json`.
///
/// Schema v2 is strictly backward-compatible with v1: missing fields deserialize to clean defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TableState {
    pub version: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub manual_page: usize,
    #[serde(default, skip_serializing_if = "ReaderViewport::is_default")]
    pub manual_view: ReaderViewport,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub map_index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_map: Option<String>,
    #[serde(default, skip_serializing_if = "ReaderViewport::is_default")]
    pub map_view: ReaderViewport,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub guide_line: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub guide_subline: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_guide: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_tab: Option<Tab>,
}

impl TableState {
    /// Normalizes note text, drops oversized/control-only active file names, and clamps viewport fields to valid bounds.
    pub fn normalize(&mut self) {
        self.note = normalize_note(&self.note);
        self.manual_view = self.manual_view.normalized();
        self.active_map = normalize_active_name(self.active_map.take());
        self.map_view = self.map_view.normalized();
        self.active_guide = normalize_active_name(self.active_guide.take());
    }
}

/// Normalizes a persisted `active_map` or `active_guide` filename: strips control characters and drops
/// empty or oversized names (`> ACTIVE_NAME_MAX` chars) to `None`.
pub fn normalize_active_name(raw: Option<String>) -> Option<String> {
    let s = raw?;
    let cleaned: String = s.chars().filter(|c| !c.is_control()).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed.chars().count() > ACTIVE_NAME_MAX {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Selective update produced by the in-game or live reader so fields edited on the web companion while
/// the reader is open (such as the personal note) are never overwritten when scrolling, zooming, or closing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionUpdate {
    pub note: Option<String>,
    pub manual_page: Option<usize>,
    pub manual_view: Option<ReaderViewport>,
    pub map_index: Option<usize>,
    pub active_map: Option<Option<String>>,
    pub map_view: Option<ReaderViewport>,
    pub guide_line: Option<usize>,
    pub guide_subline: Option<usize>,
    pub active_guide: Option<Option<String>>,
    pub active_tab: Option<Tab>,
}

impl SessionUpdate {
    pub fn is_empty(&self) -> bool {
        self.note.is_none()
            && self.manual_page.is_none()
            && self.manual_view.is_none()
            && self.map_index.is_none()
            && self.active_map.is_none()
            && self.map_view.is_none()
            && self.guide_line.is_none()
            && self.guide_subline.is_none()
            && self.active_guide.is_none()
            && self.active_tab.is_none()
    }
}

/// Sanitizes a single path segment (system folder or ROM stem) so it can never escape its directory.
pub fn safe_segment(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '/' | '\\' | '\0' => '_',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() { "unknown".to_string() } else { trimmed.to_string() }
}

/// Safe ROM stem derived from `rom`.
pub fn rom_stem(rom: &Path) -> String {
    let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or("unknown");
    safe_segment(stem)
}

/// Stable 8-hex key derived from the ROM's path relative to `system` (mount-point independent,
/// while distinguishing extensions such as `.sfc` vs `.zip` and subfolders).
fn state_key_hash(system: &str, rom: &Path) -> String {
    let sys_lower = system.to_ascii_lowercase();
    let comps: Vec<String> = rom
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let rel = comps
        .iter()
        .rposition(|c| c.to_ascii_lowercase() == sys_lower)
        .and_then(|idx| comps.get(idx + 1..))
        .filter(|slice| !slice.is_empty())
        .map(|slice| slice.join("/"))
        .unwrap_or_else(|| rom.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "unknown".into()));
    let digest = Sha256::digest(rel.as_bytes());
    format!("{:02x}{:02x}{:02x}{:02x}", digest[0], digest[1], digest[2], digest[3])
}

/// Path to the game's table state file: `<data>/game-table/<system>/<stem>-<hash>.json`.
pub fn state_path(data_dir: &Path, system: &str, rom: &Path) -> PathBuf {
    let stem = rom_stem(rom);
    let hash = state_key_hash(system, rom);
    data_dir.join(STATE_FOLDER).join(safe_segment(system)).join(format!("{stem}-{hash}.json"))
}

/// Normalizes a user note: converts CRLF/CR to LF, drops other control characters, trims trailing space, caps at [`NOTE_MAX`].
pub fn normalize_note(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(NOTE_MAX));
    let mut chars = raw.chars().peekable();
    let mut count = 0usize;
    while let Some(c) = chars.next() {
        let ch = match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                '\n'
            }
            '\t' => ' ',
            '\n' => '\n',
            c if c.is_control() => continue,
            c => c,
        };
        if count >= NOTE_MAX {
            break;
        }
        out.push(ch);
        count += 1;
    }
    out.trim_end().to_string()
}

/// Loads `<data>/game-table/<system>/<stem>-<hash>.json` (falling back to `.bak` on corruption, or defaults when absent).
/// Schema v1 files deserialize losslessly into schema v2 with default viewport values.
pub fn load_state(data_dir: &Path, system: &str, rom: &Path) -> TableState {
    let path = state_path(data_dir, system, rom);
    let mut state = crate::fsutil::read_json_or_backup::<TableState>(&path).unwrap_or_default();
    state.normalize();
    state
}

/// Saves `<data>/game-table/<system>/<stem>-<hash>.json` atomically via `fsutil::write_json` (with `.bak`).
pub fn save_state(data_dir: &Path, system: &str, rom: &Path, state: &TableState) -> io::Result<()> {
    let mut clean = state.clone();
    clean.version = STATE_VERSION;
    clean.normalize();
    let path = state_path(data_dir, system, rom);
    crate::fsutil::write_json(&path, &clean)
}

/// One lock per state file. Every read-modify-write of a game's table state (handheld reader, Android lower
/// reader, and web companion alike) holds it from the read until the write is on disk, so two writers can
/// never interleave and bring back a value the other one had already replaced.
static STATE_LOCKS: std::sync::Mutex<Vec<(PathBuf, std::sync::Arc<std::sync::Mutex<()>>)>> = std::sync::Mutex::new(Vec::new());

pub(crate) fn state_lock(path: &Path) -> std::sync::Arc<std::sync::Mutex<()>> {
    let mut locks = STATE_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    locks.retain(|(_, l)| std::sync::Arc::strong_count(l) > 1);
    if let Some((_, l)) = locks.iter().find(|(p, _)| p == path) {
        return l.clone();
    }
    let l = std::sync::Arc::new(std::sync::Mutex::new(()));
    locks.push((path.to_path_buf(), l.clone()));
    l
}

/// Serialized read-modify-write of one game's table state: takes the game's lock, loads the latest
/// state from disk, lets `change` edit it, saves atomically and returns what is on disk. An error leaves both
/// copies as they are: note and pages share the file, so a state the card can't give now must not be taken for
/// an empty one ([`fsutil::read_to_change`](crate::fsutil::read_to_change)).
pub fn update_state(data_dir: &Path, system: &str, rom: &Path, change: impl FnOnce(&mut TableState)) -> io::Result<TableState> {
    let path = state_path(data_dir, system, rom);
    let lock = state_lock(&path);
    let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut state = crate::fsutil::read_to_change::<TableState>(&path)?.unwrap_or_default();
    state.normalize();
    change(&mut state);
    state.version = STATE_VERSION;
    state.normalize();
    save_state(data_dir, system, rom, &state)?;
    Ok(state)
}

/// Merges only the fields modified in `update` into the latest disk state via [`update_state`].
/// Returns the merged [`TableState`] persisted on disk.
pub fn apply_session_update(data_dir: &Path, system: &str, rom: &Path, update: &SessionUpdate) -> io::Result<TableState> {
    update_state(data_dir, system, rom, |state| {
        if let Some(note) = update.note.as_deref() {
            state.note = normalize_note(note);
        }
        if let Some(page) = update.manual_page {
            state.manual_page = page;
        }
        if let Some(view) = update.manual_view {
            state.manual_view = view.normalized();
        }
        if let Some(idx) = update.map_index {
            state.map_index = idx;
        }
        if let Some(map) = update.active_map.as_ref() {
            state.active_map = map.clone();
        }
        if let Some(view) = update.map_view {
            state.map_view = view.normalized();
        }
        if let Some(line) = update.guide_line {
            state.guide_line = line;
        }
        if let Some(subline) = update.guide_subline {
            state.guide_subline = subline;
        }
        if let Some(guide) = update.active_guide.as_ref() {
            state.active_guide = guide.clone();
        }
        if let Some(tab) = update.active_tab {
            state.active_tab = Some(tab);
        }
    })
}

/// Serializes `state` into a compact Schema v2 JSON string for cross-process / JNI handoff.
/// Omits the JSON completely (empty string) if it exceeds [`MAX_BOOKMARK_JSON_BYTES`].
pub fn encode_bookmark_json(state: &TableState) -> String {
    let mut clean = state.clone();
    clean.version = STATE_VERSION;
    clean.normalize();
    let encoded = serde_json::to_string(&clean).unwrap_or_default();
    if encoded.len() > MAX_BOOKMARK_JSON_BYTES {
        String::new()
    } else {
        encoded
    }
}

/// Parses a Schema v2 bookmark JSON payload sent back from Android's `LowerManualView` into a
/// selective [`SessionUpdate`] that preserves any personal `note` edited elsewhere.
pub fn parse_bookmark_update_json(json: &str) -> Option<SessionUpdate> {
    if json.trim().is_empty() || json.len() > MAX_BOOKMARK_JSON_BYTES {
        return None;
    }
    let val: serde_json::Value = serde_json::from_str(json).ok()?;
    let obj = val.as_object()?;
    let mut update = SessionUpdate::default();
    if let Some(p) = obj.get("manual_page").and_then(|v| v.as_u64()) {
        update.manual_page = Some(p as usize);
    }
    if let Some(mv) = obj.get("manual_view") {
        if let Ok(rv) = serde_json::from_value::<ReaderViewport>(mv.clone()) {
            update.manual_view = Some(rv.normalized());
        }
    }
    if let Some(idx) = obj.get("map_index").and_then(|v| v.as_u64()) {
        update.map_index = Some(idx as usize);
    }
    if let Some(am) = obj.get("active_map") {
        update.active_map = Some(normalize_active_name(am.as_str().map(str::to_string)));
    }
    if let Some(mv) = obj.get("map_view") {
        if let Ok(rv) = serde_json::from_value::<ReaderViewport>(mv.clone()) {
            update.map_view = Some(rv.normalized());
        }
    }
    if let Some(l) = obj.get("guide_line").and_then(|v| v.as_u64()) {
        update.guide_line = Some(l as usize);
    }
    if let Some(sl) = obj.get("guide_subline").and_then(|v| v.as_u64()) {
        update.guide_subline = Some(sl as usize);
    }
    if let Some(ag) = obj.get("active_guide") {
        update.active_guide = Some(normalize_active_name(ag.as_str().map(str::to_string)));
    }
    if let Some(at) = obj.get("active_tab") {
        if let Ok(tab) = serde_json::from_value::<Tab>(at.clone()) {
            update.active_tab = Some(tab);
        }
    }
    (!update.is_empty()).then_some(update)
}

/// Parses a Schema v2 bookmark JSON payload and persists it atomically for `(system, rom)` under `data_dir`.
/// Never overwrites `note` so web-companion note edits stay intact.
pub fn apply_bookmark_json(data_dir: &Path, system: &str, rom: &Path, json: &str) -> io::Result<Option<TableState>> {
    let Some(update) = parse_bookmark_update_json(json) else {
        return Ok(None);
    };
    apply_session_update(data_dir, system, rom, &update).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::{no_answer, take_write_trouble};
    use crate::save_trouble::Trouble;

    const NOTE: &str = "Ice arrows for the third boss";

    fn rom() -> &'static Path {
        Path::new("/storage/roms/snes/Zelda (USA).sfc")
    }

    /// A game with a note, read up to page 3, and its two files.
    fn read_up_to_page_3(name: &str) -> (crate::testutil::TestDir, [PathBuf; 2]) {
        let d = crate::testutil::TestDir::new(&format!("bookmark-{name}"));
        let at_3 = SessionUpdate { note: Some(NOTE.into()), manual_page: Some(3), ..Default::default() };
        apply_session_update(&d, "snes", rom(), &at_3).unwrap();
        let file = state_path(&d, "snes", rom());
        let copy = crate::fsutil::backup_path(&file);
        (d, [file, copy])
    }

    fn turn_to(d: &Path, page: usize) -> io::Result<TableState> {
        apply_session_update(d, "snes", rom(), &SessionUpdate { manual_page: Some(page), ..Default::default() })
    }

    fn note_and_page(d: &Path) -> (String, usize) {
        let s = load_state(d, "snes", rom());
        (s.note, s.manual_page)
    }

    /// The note is typed once and the page turns all the time, in one file. While the card gives no answer about it, a turned
    /// page is refused and told, and the file and its copy stay as they are; afterwards the page is saved and the note is there.
    #[test]
    fn a_page_turned_while_the_card_gives_no_answer_never_costs_the_note() {
        type Fault = fn(&[PathBuf]) -> no_answer::Fault;
        let (reads, looks): (Fault, Fault) = (no_answer::reads, no_answer::reads_and_looks);
        for (case, fault, both) in [("both unread", reads, true), ("both not found out", looks, true), ("the file unread", reads, false), ("the file not found out", looks, false)] {
            let (d, files) = read_up_to_page_3("no-answer");
            let was = files.each_ref().map(|f| std::fs::read(f).unwrap());
            {
                let _fault = fault(if both { &files } else { &files[..1] });
                let turned = turn_to(&d, 4);
                let now = files.each_ref().map(|f| std::fs::read_to_string(f).unwrap());
                assert!(now.iter().all(|f| f.contains(NOTE)), "{case}: the note is gone from the card: {now:?}");
                assert!(turned.is_err(), "{case}");
                assert_eq!(files.each_ref().map(|f| std::fs::read(f).unwrap()), was, "{case}: both as they were");
                assert_eq!(take_write_trouble(&d), Some(Trouble::Unwritable), "{case}: the player hears of it");
            }
            assert_eq!(note_and_page(&d), (NOTE.to_string(), 3), "{case}: the next start");
            turn_to(&d, 4).unwrap();
            assert_eq!(note_and_page(&d), (NOTE.to_string(), 4), "{case}: the card answers again");
        }
    }

    /// A file that was cut off, with a good copy: the page goes on from the copy, and what was cut off is kept.
    #[test]
    fn a_page_turned_after_a_cut_off_file_goes_on_from_its_good_copy() {
        let (d, [file, _]) = read_up_to_page_3("cut-off");
        std::fs::write(&file, "{\"note\": \"Ice").unwrap();
        turn_to(&d, 4).unwrap();
        assert_eq!(note_and_page(&d), (NOTE.to_string(), 4));
        assert_eq!(std::fs::read_to_string(crate::fsutil::with_suffix(&file, ".damaged")).unwrap(), "{\"note\": \"Ice");
        assert_eq!(take_write_trouble(&d), None);
    }
}
