//! Game table: per-game manual, local text, Markdown, PDF, or map image guides, personal note, and reading bookmarks.
//!
//! Everything a player keeps beside a game is collected in one [`TableBundle`]:
//! - The original manual from ScreenScraper (`screenscraper::manual`) or a local PDF guide.
//! - Local `.txt`, `.md`, `.pdf`, or map/chart image guides (`.png`, `.jpg`, `.jpeg`, `.webp`) next to the ROM,
//!   under `<data>/guides/<system>/`, under `<roms_root>/Guides/<system>/`, or in shared `_shared/` reference folders.
//! - A personal game note (`note`) and schema-v2 reading bookmarks (`manual_page`, `manual_view`, `map_index`,
//!   `active_map`, `map_view`, `guide_line`, `guide_subline`, `active_guide`, `active_tab`) stored atomically via
//!   [`crate::fsutil::write_json`] at `<data>/game-table/<system>/<stem>-<hash>.json`.

use std::collections::HashSet;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::screenscraper::manual::Kept;

#[cfg(test)]
use crate::guide_bookmark::state_lock;
pub use crate::guide_bookmark::{
    apply_bookmark_json, apply_session_update, encode_bookmark_json, load_state, normalize_note,
    parse_bookmark_update_json, rom_stem, safe_segment, save_state, state_path, update_state,
    ReaderViewport, SessionUpdate, Tab, TableState, NOTE_MAX, PAN_CENTER_MILLI, PAN_MAX_MILLI,
    STATE_FOLDER, STATE_VERSION, ZOOM_MAX_MILLI, ZOOM_MIN_MILLI,
};

/// Folder under `data_dir` where user-supplied or uploaded guides live.
pub const GUIDES_FOLDER: &str = "guides";
/// Subfolder name for shared reference charts and tables (e.g. type charts or button references).
pub const SHARED_FOLDER: &str = "_shared";
/// Maximum byte size of a text or Markdown guide read into the pause reader (1 MB).
pub const MAX_GUIDE_TEXT_BYTES: u64 = 1 << 20;
/// Maximum byte size of a local or uploaded PDF guide (16 MB; keeps peak RAM safe on 1 GB handhelds).
pub const MAX_GUIDE_PDF_BYTES: u64 = 16 << 20;
/// Maximum byte size of a local map or chart image guide (16 MB; protects 1 GB handhelds from OOM).
pub const MAX_GUIDE_IMAGE_BYTES: u64 = 16 << 20;
/// Maximum number of guide files collected from a game's subfolder.
pub const MAX_SUBDIR_GUIDES: usize = 16;
/// Maximum number of game-specific guide or map files collected for a single game.
pub const MAX_GAME_GUIDES: usize = 64;
/// Maximum number of shared reference charts collected from `_shared/` folders.
pub const MAX_SHARED_GUIDES: usize = 8;
const PDF_PAGES_FILE: &str = "pages.txt";
const PDF_CACHE_FOLDER: &str = ".pdf-cache";
/// Streaming chunk size for guide uploads (64 KB).
const UPLOAD_CHUNK_BYTES: usize = 64 * 1024;
/// Maximum header bytes scanned when probing JPEG SOF dimensions.
const MAX_IMAGE_HEADER_SCAN_BYTES: usize = 64 * 1024;

static UPLOAD_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Kind of a discovered guide file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuideKind {
    Text,
    Markdown,
    Pdf,
    Image,
}

impl GuideKind {
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "txt" => Some(GuideKind::Text),
            "md" => Some(GuideKind::Markdown),
            "pdf" => Some(GuideKind::Pdf),
            "png" | "jpg" | "jpeg" | "webp" => Some(GuideKind::Image),
            _ => None,
        }
    }

    pub fn is_text(self) -> bool {
        matches!(self, GuideKind::Text | GuideKind::Markdown)
    }

    pub fn is_image(self) -> bool {
        self == GuideKind::Image
    }

    /// True when the web companion's guide upload endpoint accepts this kind.
    pub fn is_uploadable(self) -> bool {
        matches!(self, GuideKind::Text | GuideKind::Markdown | GuideKind::Pdf)
    }

    pub fn ext(self) -> &'static str {
        match self {
            GuideKind::Text => "txt",
            GuideKind::Markdown => "md",
            GuideKind::Pdf => "pdf",
            GuideKind::Image => "png",
        }
    }
}

/// A guide or map file discovered beside the ROM, under `<data>/guides/<system>/`, or in `_shared/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuideFile {
    /// File name only (safe to show in UI or send over the web companion).
    pub name: String,
    pub path: PathBuf,
    pub kind: GuideKind,
    /// True when the file exceeds the Pocket's byte or image-dimension cap so UI can explain why instead of hiding it.
    pub too_large: bool,
    /// True when discovered from a shared `_shared/` reference folder rather than game-specific files.
    pub shared: bool,
}

/// Where the game's manual pages come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManualSource {
    /// Extracted JPEG pages cached on the card (ScreenScraper manual).
    Cached(Vec<Kept>),
    /// A local or uploaded PDF file whose scanned pages are extracted on demand.
    LocalPdf(PathBuf),
    /// Listed in the ScreenScraper index, ready to download when opened online.
    ScreenScraperListed,
    /// A local PDF exists on disk but exceeds [`MAX_GUIDE_PDF_BYTES`].
    TooLarge,
}

/// Everything collected for one game on the table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableBundle {
    pub state: TableState,
    pub manual: Option<ManualSource>,
    pub text_guides: Vec<GuideFile>,
    pub pdf_guides: Vec<GuideFile>,
    pub map_guides: Vec<GuideFile>,
}

impl TableBundle {
    /// True when the game has a manual, at least one guide or map file, or a non-empty personal note.
    pub fn has_content(&self) -> bool {
        self.manual.is_some()
            || !self.text_guides.is_empty()
            || !self.pdf_guides.is_empty()
            || !self.map_guides.is_empty()
            || !self.state.note.trim().is_empty()
    }

    pub fn has_manual(&self) -> bool {
        self.manual.is_some()
    }

    pub fn has_map(&self) -> bool {
        !self.map_guides.is_empty()
    }

    pub fn has_text_guide(&self) -> bool {
        !self.text_guides.is_empty()
    }

    pub fn has_note(&self) -> bool {
        !self.state.note.trim().is_empty()
    }

    /// Short description of what is available for the pause menu row.
    pub fn summary(&self) -> &'static str {
        match (self.has_manual(), self.has_text_guide(), self.has_note()) {
            (true, true, _) => "Manual, guide and your note.",
            (true, false, true) => "Game manual and your note.",
            (true, false, false) => "Read the game manual or write a note.",
            (false, true, true) => "Game guide and your note.",
            (false, true, false) => "Read the game guide or write a note.",
            (false, false, true) => "Read or edit your game note.",
            (false, false, false) => "Read a manual, guide or write a note.",
        }
    }
}

/// Outcome error when streaming and validating a guide upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UploadError {
    BadRequest(String),
    Exists { name: String, message: String },
    TooLarge(String),
    Aborted(String),
    /// A game started while a PDF upload was still streaming or being checked: nothing was replaced.
    Playing(String),
    Io(String),
}

impl UploadError {
    pub fn status(&self) -> u16 {
        match self {
            UploadError::BadRequest(_) => 400,
            UploadError::Exists { .. } => 409,
            UploadError::TooLarge(_) => 413,
            UploadError::Playing(_) => 503,
            UploadError::Aborted(_) | UploadError::Io(_) => 500,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            UploadError::BadRequest(m)
            | UploadError::Exists { message: m, .. }
            | UploadError::TooLarge(m)
            | UploadError::Aborted(m)
            | UploadError::Playing(m)
            | UploadError::Io(m) => m,
        }
    }
}

/// Path to the system's guides folder: `<data>/guides/<system>`.
pub fn guides_dir(data_dir: &Path, system: &str) -> PathBuf {
    data_dir.join(GUIDES_FOLDER).join(safe_segment(system))
}

/// Candidate non-image guide file names for a given ROM stem.
fn guide_candidates(stem: &str) -> [String; 6] {
    [
        format!("{stem}.txt"),
        format!("{stem}.guide.txt"),
        format!("{stem}.md"),
        format!("{stem}.guide.md"),
        format!("{stem}.pdf"),
        format!("{stem}.guide.pdf"),
    ]
}

fn is_single_filename_segment(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && !s.contains(['/', '\\', '\0'])
}

fn has_parent_dir(path: &Path) -> bool {
    path.components().any(|c| matches!(c, std::path::Component::ParentDir))
}

/// Natural case-insensitive file name ordering (`map2.png` before `map10.png`) with an exact tie-break.
pub(crate) fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0usize, 0usize);
    while i < ab.len() && j < bb.len() {
        if ab[i].is_ascii_digit() && bb[j].is_ascii_digit() {
            let (si, sj) = (i, j);
            while i < ab.len() && ab[i].is_ascii_digit() {
                i += 1;
            }
            while j < bb.len() && bb[j].is_ascii_digit() {
                j += 1;
            }
            let na = &ab[si..i];
            let nb = &bb[sj..j];
            let za = na.iter().position(|&c| c != b'0').map_or(&na[na.len()..], |p| &na[p..]);
            let zb = nb.iter().position(|&c| c != b'0').map_or(&nb[nb.len()..], |p| &nb[p..]);
            let ord = za.len().cmp(&zb.len()).then_with(|| za.cmp(zb)).then_with(|| na.len().cmp(&nb.len()));
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
        } else {
            let ca = ab[i].to_ascii_lowercase();
            let cb = bb[j].to_ascii_lowercase();
            if ca != cb {
                return ca.cmp(&cb);
            }
            i += 1;
            j += 1;
        }
    }
    ab.len().cmp(&bb.len()).then_with(|| a.cmp(b))
}

/// Verifies `dir` is a real directory inside `root` with no symlink along the path from `root` to `dir`.
fn real_dir_within(root: &Path, dir: &Path) -> Option<PathBuf> {
    if has_parent_dir(dir) {
        return None;
    }
    let root_meta = std::fs::symlink_metadata(root).ok()?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return None;
    }
    let root_canon = std::fs::canonicalize(root).ok()?;
    if let Ok(rel) = dir.strip_prefix(root) {
        let mut cur = root.to_path_buf();
        for comp in rel.components() {
            cur.push(comp);
            let meta = std::fs::symlink_metadata(&cur).ok()?;
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return None;
            }
        }
    }
    let meta = std::fs::symlink_metadata(dir).ok()?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return None;
    }
    let canon = std::fs::canonicalize(dir).ok()?;
    canon.starts_with(&root_canon).then_some(canon)
}

/// Verifies `path` is a real non-empty regular file (not a symlink) whose canonical path stays inside `root_canon`.
fn verified_file_within(root_canon: &Path, path: &Path) -> Option<(std::fs::Metadata, PathBuf)> {
    if has_parent_dir(path) {
        return None;
    }
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() == 0 {
        return None;
    }
    let canon = std::fs::canonicalize(path).ok()?;
    if !canon.starts_with(root_canon) {
        return None;
    }
    Some((meta, canon))
}

/// Reads PNG, JPEG, or WebP pixel dimensions from the file header alone without decoding pixels.
/// Uses `O_NOFOLLOW` so a symlink is never followed. Returns `None` for non-image or truncated headers.
pub fn probe_image_dimensions(path: &Path) -> Option<(u32, u32)> {
    let file = open_no_follow(path).ok()?;
    let mut head = Vec::with_capacity(64);
    file.take(MAX_IMAGE_HEADER_SCAN_BYTES as u64).read_to_end(&mut head).ok()?;
    probe_image_dimensions_bytes(&head)
}

/// Parses PNG, JPEG, or WebP pixel dimensions from header bytes.
pub fn probe_image_dimensions_bytes(bytes: &[u8]) -> Option<(u32, u32)> {
    // PNG: 8-byte signature + IHDR chunk (width at 16..20, height at 20..24).
    if bytes.len() >= 24 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" && &bytes[12..16] == b"IHDR" {
        let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        return (w > 0 && h > 0).then_some((w, h));
    }
    // WebP: RIFF....WEBP followed by VP8 , VP8L, or VP8X chunk.
    if bytes.len() >= 25 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        match &bytes[12..16] {
            b"VP8 " if bytes.len() >= 30 && bytes[23..26] == [0x9d, 0x01, 0x2a] => {
                let w = u32::from(u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3fff);
                let h = u32::from(u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3fff);
                return (w > 0 && h > 0).then_some((w, h));
            }
            b"VP8L" if bytes[20] == 0x2f => {
                let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
                let w = (bits & 0x3fff) + 1;
                let h = ((bits >> 14) & 0x3fff) + 1;
                return Some((w, h));
            }
            b"VP8X" if bytes.len() >= 30 => {
                let w = 1 + (u32::from(bytes[24]) | (u32::from(bytes[25]) << 8) | (u32::from(bytes[26]) << 16));
                let h = 1 + (u32::from(bytes[27]) | (u32::from(bytes[28]) << 8) | (u32::from(bytes[29]) << 16));
                return Some((w, h));
            }
            _ => return None,
        }
    }
    // JPEG: SOI (FF D8) followed by marker segments until SOF0..SOF15.
    if bytes.len() >= 4 && bytes[0] == 0xff && bytes[1] == 0xd8 {
        let mut i = 2usize;
        while i < bytes.len() {
            while i < bytes.len() && bytes[i] != 0xff {
                i += 1;
            }
            while i < bytes.len() && bytes[i] == 0xff {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            let marker = bytes[i];
            i += 1;
            if marker == 0xd9 || marker == 0xda {
                break;
            }
            if marker == 0x00 || marker == 0x01 || (0xd0..=0xd8).contains(&marker) {
                continue;
            }
            if i + 2 > bytes.len() {
                break;
            }
            let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
            if seg_len < 2 || i + seg_len > bytes.len() {
                break;
            }
            let is_sof = matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf);
            if is_sof && seg_len >= 7 {
                let h = u32::from(u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]));
                let w = u32::from(u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]));
                return (w > 0 && h > 0).then_some((w, h));
            }
            i += seg_len;
        }
    }
    None
}

/// Checks whether a candidate guide image respects the byte cap and pixel-dimension bounds.
pub fn image_within_limits(path: &Path, byte_len: u64, small_memory: bool) -> bool {
    if byte_len == 0 || byte_len > MAX_GUIDE_IMAGE_BYTES {
        return false;
    }
    match probe_image_dimensions(path) {
        Some((w, h)) => crate::image::size_ok_for(w, h, small_memory),
        // Unknown or unparseable header: do not falsely mark as oversized (decode will fail cleanly).
        None => true,
    }
}

fn push_guide_if_valid_in(
    root_canon: &Path,
    path: PathBuf,
    shared: bool,
    seen: &mut HashSet<PathBuf>,
    out: &mut Vec<GuideFile>,
) -> bool {
    let Some(kind) = GuideKind::from_path(&path) else { return false };
    // A symlink or path escaping `root_canon` is never a guide.
    let Some((meta, key)) = verified_file_within(root_canon, &path) else { return false };
    let too_large = match kind {
        GuideKind::Text | GuideKind::Markdown => meta.len() > MAX_GUIDE_TEXT_BYTES,
        GuideKind::Pdf => meta.len() > MAX_GUIDE_PDF_BYTES,
        GuideKind::Image => !image_within_limits(&path, meta.len(), crate::device::small_memory()),
    };
    if !seen.insert(key) {
        return false;
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else { return false };
    out.push(GuideFile { name, path, kind, too_large, shared });
    true
}

/// Returns the parent directory of the `<system>` folder inside `rom`, e.g. `/roms` for `/roms/gba/Game.gba`.
fn roms_root_for(system: &str, rom: &Path) -> Option<PathBuf> {
    let sys_lower = system.to_ascii_lowercase();
    let parent = rom.parent()?;
    for anc in parent.ancestors() {
        if let Some(name) = anc.file_name().and_then(|n| n.to_str()) {
            if name.to_ascii_lowercase() == sys_lower {
                let root = anc.parent()?;
                if !root.as_os_str().is_empty() {
                    return Some(root.to_path_buf());
                }
            }
        }
    }
    None
}

/// Returns `<roms_root>/Guides` (or `<roms_root>/guides` when distinct) if present as a real directory.
fn roms_guides_roots(system: &str, rom: &Path) -> Vec<PathBuf> {
    let Some(root) = roms_root_for(system, rom) else { return Vec::new() };
    let mut roots = Vec::new();
    let mut seen = HashSet::new();
    for folder in ["Guides", GUIDES_FOLDER] {
        let candidate = root.join(folder);
        if let Some(canon) = real_dir_within(&root, &candidate) {
            if seen.insert(canon) {
                roots.push(candidate);
            }
        }
    }
    roots
}

/// True when `file_name` inside a dedicated `Guides/<system>/` folder is an image matching `stem`
/// (`<stem>.png`, `<stem>.map.png`, `<stem>.types.webp`, etc., without matching a sequel like `<stem> 2.png`).
fn is_stem_image_in_guides(file_name: &str, stem: &str) -> bool {
    let Some(rest) = file_name.strip_prefix(stem) else { return false };
    rest.starts_with('.') && GuideKind::from_path(Path::new(file_name)) == Some(GuideKind::Image)
}

/// True when `file_name` directly beside the ROM file is an explicitly tagged map or chart image
/// (avoids matching emulator save-state screenshots like `<stem>.state0.png`).
fn is_rom_side_map_image(file_name: &str, stem: &str) -> bool {
    if GuideKind::from_path(Path::new(file_name)) != Some(GuideKind::Image) {
        return false;
    }
    let Some(without_ext) = Path::new(file_name).file_stem().and_then(|s| s.to_str()) else { return false };
    let Some(rest) = without_ext.strip_prefix(stem) else { return false };
    let Some(tag) = rest.strip_prefix('.') else { return false };
    let low = tag.to_ascii_lowercase();
    matches!(low.as_str(), "map" | "guide" | "chart" | "types")
        || low.starts_with("map-")
        || low.starts_with("map_")
        || low.starts_with("chart-")
        || low.starts_with("chart_")
}

/// Collects naturally sorted entries of `dir` (verified inside `root`), filtering with `pred`.
fn sorted_dir_files(root: &Path, dir: &Path, mut pred: impl FnMut(&str, &Path) -> bool) -> Option<(PathBuf, Vec<PathBuf>)> {
    let dir_canon = real_dir_within(root, dir)?;
    let mut entries: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = e.file_name().to_str()?.to_string();
            pred(&name, &p).then_some((name, p))
        })
        .collect();
    entries.sort_by(|a, b| natural_cmp(&a.0, &b.0));
    Some((dir_canon, entries.into_iter().map(|(_, p)| p).collect()))
}

/// Scans one `Guides` root (`<data>/guides` or `<roms_root>/Guides`) for game-specific files of `(system, stems)`.
fn collect_game_guides_from_root(
    guides_root: &Path,
    system: &str,
    stems: &[&str],
    seen: &mut HashSet<PathBuf>,
    out: &mut Vec<GuideFile>,
) {
    let gdir = guides_root.join(safe_segment(system));
    let Some(gdir_canon) = real_dir_within(guides_root, &gdir) else { return };

    // 1. Direct text/markdown/PDF matches (`<stem>.txt`, `<stem>.guide.md`, `<stem>.pdf`, ...).
    for &stem in stems {
        for name in guide_candidates(stem) {
            push_guide_if_valid_in(&gdir_canon, gdir.join(name), false, seen, out);
        }
    }

    // 2. Direct stem-matched image maps/charts (`<stem>.png`, `<stem>.map.png`, `<stem>.types.webp`, ...).
    if out.len() < MAX_GAME_GUIDES {
        if let Some((_, imgs)) = sorted_dir_files(guides_root, &gdir, |name, _| {
            stems.iter().any(|&s| is_stem_image_in_guides(name, s))
        }) {
            for p in imgs {
                if out.len() >= MAX_GAME_GUIDES {
                    break;
                }
                push_guide_if_valid_in(&gdir_canon, p, false, seen, out);
            }
        }
    }

    // 3. Game subfolder `<guides>/<system>/<stem>/*` (text, Markdown, PDF, and multi-map images).
    for &stem in stems {
        if out.len() >= MAX_GAME_GUIDES {
            break;
        }
        let sub = gdir.join(stem);
        if let Some((sub_canon, entries)) = sorted_dir_files(&gdir, &sub, |_, p| GuideKind::from_path(p).is_some()) {
            let mut added = 0usize;
            for p in entries {
                if added >= MAX_SUBDIR_GUIDES || out.len() >= MAX_GAME_GUIDES {
                    break;
                }
                if push_guide_if_valid_in(&sub_canon, p, false, seen, out) {
                    added += 1;
                }
            }
        }
    }
}

/// Scans `<guides>/<system>/_shared/` and `<guides>/_shared/` for shared reference charts and tables.
fn collect_shared_from_root(
    guides_root: &Path,
    system: &str,
    shared_images: &mut usize,
    shared_texts: &mut usize,
    seen: &mut HashSet<PathBuf>,
    out: &mut Vec<GuideFile>,
) {
    let dirs = [
        guides_root.join(safe_segment(system)).join(SHARED_FOLDER),
        guides_root.join(SHARED_FOLDER),
    ];
    for dir in dirs {
        let Some((dir_canon, entries)) = sorted_dir_files(guides_root, &dir, |_, p| {
            matches!(GuideKind::from_path(p), Some(GuideKind::Image | GuideKind::Text | GuideKind::Markdown))
        }) else {
            continue;
        };
        for p in entries {
            let Some(kind) = GuideKind::from_path(&p) else { continue };
            let counter = if kind.is_image() { &mut *shared_images } else { &mut *shared_texts };
            if *counter >= MAX_SHARED_GUIDES {
                continue;
            }
            if push_guide_if_valid_in(&dir_canon, p, true, seen, out) {
                *counter += 1;
            }
        }
    }
}

/// Discovers local guide and map files (`.txt`, `.md`, `.pdf`, `.png`, `.jpg`, `.jpeg`, `.webp`) in
/// `<data>/guides/<system>/`, `<roms_root>/Guides/<system>/`, beside `rom`, and in `_shared/` reference folders.
/// Game-specific entries always come before `_shared/` entries. Symlinks and path traversals are rejected.
pub fn discover_guides(data_dir: &Path, system: &str, rom: &Path) -> Vec<GuideFile> {
    let raw_stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if raw_stem.is_empty() {
        return Vec::new();
    }
    let safe = safe_segment(raw_stem);
    let mut stems: Vec<&str> = vec![safe.as_str()];
    if safe != raw_stem && is_single_filename_segment(raw_stem) {
        stems.push(raw_stem);
    }

    let mut seen = HashSet::new();
    let mut out = Vec::new();

    // 1. Game-specific guides under `<data>/guides/<system>/`.
    let data_guides_root = data_dir.join(GUIDES_FOLDER);
    collect_game_guides_from_root(&data_guides_root, system, &stems, &mut seen, &mut out);

    // 2. User-friendly SD-card `<roms_root>/Guides/<system>/` (when distinct from `<data>/guides`).
    let extra_roots = roms_guides_roots(system, rom);
    for root in &extra_roots {
        collect_game_guides_from_root(root, system, &stems, &mut seen, &mut out);
    }

    // 3. Guides and tagged maps placed directly beside the ROM file.
    if let Some(parent) = rom.parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Some(parent_canon) = real_dir_within(parent, parent) {
            for &stem in &stems {
                for name in guide_candidates(stem) {
                    push_guide_if_valid_in(&parent_canon, parent.join(name), false, &mut seen, &mut out);
                }
            }
            if out.len() < MAX_GAME_GUIDES {
                if let Some((_, imgs)) = sorted_dir_files(parent, parent, |name, _| {
                    stems.iter().any(|&s| is_rom_side_map_image(name, s))
                }) {
                    for p in imgs {
                        if out.len() >= MAX_GAME_GUIDES {
                            break;
                        }
                        push_guide_if_valid_in(&parent_canon, p, false, &mut seen, &mut out);
                    }
                }
            }
        }
    }

    // 4. Shared reference charts and tables (`_shared/`), always appended after game-specific files.
    let mut shared_images = 0usize;
    let mut shared_texts = 0usize;
    collect_shared_from_root(&data_guides_root, system, &mut shared_images, &mut shared_texts, &mut seen, &mut out);
    for root in &extra_roots {
        collect_shared_from_root(root, system, &mut shared_images, &mut shared_texts, &mut seen, &mut out);
    }

    out
}

/// Discovers all maps and reference charts for `(system, rom)` in deterministic priority order:
/// 1. ScreenScraper / card map `<data>/maps/<system>/<stem>.{png,jpg,jpeg,webp}` (if present and real)
/// 2. Game-specific map/chart images in `Guides/<system>/`, `Guides/<system>/<stem>/`, and beside the ROM
/// 3. Shared charts in `Guides/<system>/_shared/` and `Guides/_shared/` (capped at [`MAX_SHARED_GUIDES`])
pub fn discover_maps(data_dir: &Path, system: &str, rom: &Path) -> Vec<GuideFile> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    // 1. ScreenScraper / user card map under `<data>/maps/<system>/`.
    let maps_root = data_dir.join("maps");
    let sys_maps = maps_root.join(safe_segment(system));
    if let Some(sys_canon) = real_dir_within(&maps_root, &sys_maps) {
        let base = crate::screenscraper::path(data_dir, crate::screenscraper::Face::Map, system, rom);
        for ext in crate::screenscraper::manual::MAP_EXTS {
            let candidate = base.with_extension(ext);
            push_guide_if_valid_in(&sys_canon, candidate, false, &mut seen, &mut out);
        }
    }

    // 2 + 3. Image guides discovered in `Guides/` (game-specific first, then `_shared/`).
    let max_total = MAX_GAME_GUIDES + MAX_SHARED_GUIDES;
    for g in discover_guides(data_dir, system, rom) {
        if out.len() >= max_total {
            break;
        }
        if g.kind.is_image() {
            let key = std::fs::canonicalize(&g.path).unwrap_or_else(|_| g.path.clone());
            if seen.insert(key) {
                out.push(g);
            }
        }
    }

    out
}

/// Finds cached ScreenScraper manual pages for `(system, rom)`, preferring `lang`'s region first.
pub fn cached_manual_pages(data_dir: &Path, system: &str, rom: &Path, lang: &str) -> Option<Vec<Kept>> {
    let mut regions: Vec<String> = crate::screenscraper::manual::language_regions(lang).iter().map(|r| (*r).to_string()).collect();
    for fallback in ["us", "eu", "wor", "jp", "en"] {
        if !regions.iter().any(|r| r == fallback) {
            regions.push(fallback.to_string());
        }
    }
    for r in &regions {
        if let Some(pages) = crate::screenscraper::manual::kept(data_dir, system, rom, r) {
            return Some(pages);
        }
    }
    // Check any other region directory already cached on the card.
    let gdir = crate::screenscraper::manual::game_dir(data_dir, system, rom);
    let mut dirs: Vec<String> = std::fs::read_dir(&gdir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .collect();
    dirs.sort();
    for r in dirs {
        if let Some(pages) = crate::screenscraper::manual::kept(data_dir, system, rom, &r) {
            return Some(pages);
        }
    }
    None
}

/// Reads cached pages from a directory containing `pages.txt` and `001.jpg ...`.
fn read_pages_dir(dir: &Path) -> Option<Vec<Kept>> {
    let list = dir.join(PDF_PAGES_FILE);
    let meta = std::fs::metadata(&list).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > (64 << 10) {
        return None;
    }
    let text = std::fs::read_to_string(&list).ok()?;
    let pages: Vec<Kept> = text
        .lines()
        .take(crate::manual_pdf::MAX_PAGES)
        .enumerate()
        .map(|(i, l)| {
            let f: Vec<&str> = l.split_whitespace().collect();
            match f[..] {
                ["jpg", w, h] => match (w.parse(), h.parse()) {
                    (Ok(w), Ok(h)) => Kept::Jpeg(dir.join(format!("{:03}.jpg", i + 1)), w, h),
                    _ => Kept::Other,
                },
                _ => Kept::Other,
            }
        })
        .collect();
    (!pages.is_empty()).then_some(pages)
}

fn pdf_cache_entry_name(stem: &str, len: u64, mtime: u64) -> String {
    format!("{stem}-{len}-{mtime}")
}

fn is_stale_pdf_cache_entry(name: &str, stem: &str, keep_name: &str) -> bool {
    if name == keep_name {
        return false;
    }
    let prefix = format!("{stem}-");
    let Some(rest) = name.strip_prefix(&prefix) else { return false };
    let Some((len_part, mtime_part)) = rest.split_once('-') else { return false };
    !len_part.is_empty()
        && !mtime_part.is_empty()
        && len_part.bytes().all(|b| b.is_ascii_digit())
        && mtime_part.bytes().all(|b| b.is_ascii_digit())
}

/// Removes obsolete `.pdf-cache/<stem>-<len>-<mtime>` folders for the same game after extracting a newer version.
fn cleanup_stale_pdf_cache(cache_root: &Path, stem: &str, keep_name: &str) {
    let Ok(entries) = std::fs::read_dir(cache_root) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_stale_pdf_cache_entry(&name, stem, keep_name) {
            continue;
        }
        let path = entry.path();
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink()) {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

/// Opens a guide for reading without following a symlink at its own name (`O_NOFOLLOW`): what is read is the file
/// that discovery saw, never the target of a link put there.
pub(crate) fn open_no_follow(path: &Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(path)
}

fn pdf_meta_len_mtime(pdf: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::symlink_metadata(pdf).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_GUIDE_PDF_BYTES {
        return None;
    }
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    Some((meta.len(), mtime))
}

/// Writes extracted JPEG pages directly from an already-read PDF buffer and cleans stale caches for `rom`.
fn write_pdf_pages_from_bytes(
    data_dir: &Path,
    system: &str,
    rom: &Path,
    len: u64,
    mtime: u64,
    bytes: &[u8],
    parsed: &[crate::manual_pdf::Page],
) -> Option<Vec<Kept>> {
    let stem = rom_stem(rom);
    let cache_root = guides_dir(data_dir, system).join(PDF_CACHE_FOLDER);
    let entry_name = pdf_cache_entry_name(&stem, len, mtime);
    let cache_dir = cache_root.join(&entry_name);
    if let Some(cached) = read_pages_dir(&cache_dir) {
        cleanup_stale_pdf_cache(&cache_root, &stem, &entry_name);
        return Some(cached);
    }
    std::fs::create_dir_all(&cache_dir).ok()?;
    let mut list = String::new();
    for (i, p) in parsed.iter().enumerate() {
        match *p {
            crate::manual_pdf::Page::Jpeg { start, len, width, height } => {
                crate::fsutil::write_atomic(&cache_dir.join(format!("{:03}.jpg", i + 1)), &bytes[start..start + len]).ok()?;
                list.push_str(&format!("jpg {width} {height}\n"));
            }
            crate::manual_pdf::Page::Other => list.push_str("other\n"),
        }
    }
    crate::fsutil::write_atomic(&cache_dir.join(PDF_PAGES_FILE), list.as_bytes()).ok()?;
    cleanup_stale_pdf_cache(&cache_root, &stem, &entry_name);
    read_pages_dir(&cache_dir)
}

/// Returns already-cached pages for a local PDF without reading or extracting the PDF itself.
/// Safe to call on the UI thread or while a game is running.
pub fn cached_local_pdf_pages(data_dir: &Path, system: &str, rom: &Path, pdf: &Path) -> Option<Vec<Kept>> {
    let (len, mtime) = pdf_meta_len_mtime(pdf)?;
    let stem = rom_stem(rom);
    let cache_dir = guides_dir(data_dir, system).join(PDF_CACHE_FOLDER).join(pdf_cache_entry_name(&stem, len, mtime));
    read_pages_dir(&cache_dir)
}

/// Extracts (or reuses cached) JPEG pages from a local/uploaded PDF guide so `ManualView` and the web companion can render it.
/// Call on a background thread (or when no game is running), never on the UI thread.
pub fn local_pdf_pages(data_dir: &Path, system: &str, rom: &Path, pdf: &Path) -> Option<Vec<Kept>> {
    local_pdf_pages_unless(data_dir, system, rom, pdf, &|| false).ok().flatten()
}

/// A game started while uncached PDF pages were being read or extracted; the work was dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameStarted;

/// Like [`local_pdf_pages`], but gives up with [`GameStarted`] as soon as `busy()` says a game started:
/// before reading the PDF, after reading it, after parsing it and before writing any cached page.
/// Reads run at idle I/O priority on the Brick so a game starting meanwhile keeps the card.
pub fn local_pdf_pages_unless(
    data_dir: &Path,
    system: &str,
    rom: &Path,
    pdf: &Path,
    busy: &dyn Fn() -> bool,
) -> Result<Option<Vec<Kept>>, GameStarted> {
    let Some((len, mtime)) = pdf_meta_len_mtime(pdf) else { return Ok(None) };
    let stem = rom_stem(rom);
    let cache_dir = guides_dir(data_dir, system).join(PDF_CACHE_FOLDER).join(pdf_cache_entry_name(&stem, len, mtime));
    if let Some(cached) = read_pages_dir(&cache_dir) {
        return Ok(Some(cached));
    }
    let check = || if busy() { Err(GameStarted) } else { Ok(()) };
    check()?;
    #[cfg(feature = "brick")]
    let _idle = crate::update::brick_io::IdleIo::enter().ok();
    let mut bytes = Vec::with_capacity(len.min(MAX_GUIDE_PDF_BYTES) as usize);
    let Ok(file) = open_no_follow(pdf) else { return Ok(None) };
    if file.take(MAX_GUIDE_PDF_BYTES + 1).read_to_end(&mut bytes).is_err() {
        return Ok(None);
    }
    if bytes.is_empty() || bytes.len() as u64 > MAX_GUIDE_PDF_BYTES {
        return Ok(None);
    }
    check()?;
    let Some(parsed) = crate::manual_pdf::pages(&bytes) else { return Ok(None) };
    if !parsed.iter().any(|p| matches!(p, crate::manual_pdf::Page::Jpeg { .. })) {
        return Ok(None);
    }
    let total: usize = parsed.iter().map(|p| if let crate::manual_pdf::Page::Jpeg { len, .. } = p { *len } else { 0 }).sum();
    if total > bytes.len() {
        return Ok(None);
    }
    check()?;
    Ok(write_pdf_pages_from_bytes(data_dir, system, rom, len, mtime, &bytes, &parsed))
}

/// The in-game reader's local PDF guide: its pages, or [`Fetched::Stopped`](crate::screenscraper::manual::Fetched)
/// when `stop()` (the reader closed, a game started) comes first, so the extraction never runs on beside the game.
pub fn open_local_pdf(data_dir: &Path, system: &str, rom: &Path, pdf: &Path, stop: &dyn Fn() -> bool) -> crate::screenscraper::manual::Opened {
    use crate::screenscraper::manual::{Fetched, Opened};
    match local_pdf_pages_unless(data_dir, system, rom, pdf, stop) {
        Ok(Some(pages)) => Opened::Pages(pages),
        Ok(None) => Opened::Ended(Ok(Fetched::Unreadable)),
        Err(GameStarted) => Opened::Ended(Ok(Fetched::Stopped)),
    }
}

/// Collects the full [`TableBundle`] for a game: state, manual source, text guides, PDF guides, and map images.
pub fn discover(data_dir: &Path, system: &str, rom: &Path, lang: &str, screenscraper_listed: bool) -> TableBundle {
    let state = load_state(data_dir, system, rom);
    let guides = discover_guides(data_dir, system, rom);
    let mut text_guides = Vec::new();
    let mut pdf_guides = Vec::new();
    let mut guide_images = Vec::new();
    for g in guides {
        match g.kind {
            GuideKind::Text | GuideKind::Markdown => text_guides.push(g),
            GuideKind::Pdf => pdf_guides.push(g),
            GuideKind::Image => guide_images.push(g),
        }
    }
    // ScreenScraper / card map comes first, followed by game-specific and shared guide images.
    let mut seen_maps = HashSet::new();
    let mut map_guides = Vec::new();
    let maps_root = data_dir.join("maps");
    let sys_maps = maps_root.join(safe_segment(system));
    if let Some(sys_canon) = real_dir_within(&maps_root, &sys_maps) {
        let base = crate::screenscraper::path(data_dir, crate::screenscraper::Face::Map, system, rom);
        for ext in crate::screenscraper::manual::MAP_EXTS {
            push_guide_if_valid_in(&sys_canon, base.with_extension(ext), false, &mut seen_maps, &mut map_guides);
        }
    }
    for img in guide_images {
        let key = std::fs::canonicalize(&img.path).unwrap_or_else(|_| img.path.clone());
        if seen_maps.insert(key) {
            map_guides.push(img);
        }
    }
    let manual = if let Some(pages) = cached_manual_pages(data_dir, system, rom, lang) {
        Some(ManualSource::Cached(pages))
    } else if let Some(pdf) = pdf_guides.iter().find(|p| !p.too_large) {
        Some(ManualSource::LocalPdf(pdf.path.clone()))
    } else if screenscraper_listed {
        Some(ManualSource::ScreenScraperListed)
    } else if pdf_guides.iter().any(|p| p.too_large) {
        Some(ManualSource::TooLarge)
    } else {
        None
    };
    TableBundle { state, manual, text_guides, pdf_guides, map_guides }
}

/// Fast check used when opening the pause menu to decide whether to show the "Manual & notes" row.
pub fn quick_has_content(data_dir: &Path, system: &str, rom: &Path, lang: &str, screenscraper_listed: bool) -> bool {
    if screenscraper_listed {
        return true;
    }
    if !load_state(data_dir, system, rom).note.trim().is_empty() {
        return true;
    }
    if cached_manual_pages(data_dir, system, rom, lang).is_some() {
        return true;
    }
    !discover_guides(data_dir, system, rom).is_empty() || !discover_maps(data_dir, system, rom).is_empty()
}

/// Returns only already-cached manual pages on disk without performing any PDF extraction.
/// Safe to call on the UI thread or while a game is running.
pub fn resolve_cached_manual_pages(data_dir: &Path, system: &str, rom: &Path, source: &ManualSource) -> Option<Vec<Kept>> {
    match source {
        ManualSource::Cached(pages) => Some(pages.clone()),
        ManualSource::LocalPdf(path) => cached_local_pdf_pages(data_dir, system, rom, path),
        ManualSource::ScreenScraperListed | ManualSource::TooLarge => None,
    }
}

/// Resolves the manual pages available on disk, extracting a local PDF if not yet cached.
pub fn resolve_local_manual_pages(data_dir: &Path, system: &str, rom: &Path, source: &ManualSource) -> Option<Vec<Kept>> {
    match source {
        ManualSource::Cached(pages) => Some(pages.clone()),
        ManualSource::LocalPdf(path) => local_pdf_pages(data_dir, system, rom, path),
        ManualSource::ScreenScraperListed | ManualSource::TooLarge => None,
    }
}

/// Like [`resolve_local_manual_pages`], but drops uncached PDF extraction with [`GameStarted`] once `busy()` is true.
pub fn resolve_local_manual_pages_unless(
    data_dir: &Path,
    system: &str,
    rom: &Path,
    source: &ManualSource,
    busy: &dyn Fn() -> bool,
) -> Result<Option<Vec<Kept>>, GameStarted> {
    match source {
        ManualSource::LocalPdf(path) => local_pdf_pages_unless(data_dir, system, rom, path, busy),
        other => Ok(resolve_cached_manual_pages(data_dir, system, rom, other)),
    }
}

/// Reads a `.txt` or `.md` guide file up to [`MAX_GUIDE_TEXT_BYTES`], decoding UTF-8 with a clean Latin-1 fallback.
pub fn read_guide_text(path: &Path) -> io::Result<String> {
    let file = open_no_follow(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("not a file"));
    }
    if meta.len() > MAX_GUIDE_TEXT_BYTES {
        return Err(io::Error::other("guide is too large"));
    }
    let mut buf = Vec::with_capacity(meta.len().min(MAX_GUIDE_TEXT_BYTES) as usize);
    file.take(MAX_GUIDE_TEXT_BYTES + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_GUIDE_TEXT_BYTES {
        return Err(io::Error::other("guide is too large"));
    }
    let decoded = match String::from_utf8(buf) {
        Ok(s) => s,
        Err(e) => decode_cp1252(e.as_bytes()),
    };
    Ok(normalize_guide_text(&decoded))
}

/// Decodes legacy Windows-1252 / Latin-1 text guides (common in classic walkthroughs).
fn decode_cp1252(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        let ch = match b {
            0x80 => '\u{20AC}',
            0x82 => '\u{201A}',
            0x84 => '\u{201E}',
            0x85 => '\u{2026}',
            0x91 => '\u{2018}',
            0x92 => '\u{2019}',
            0x93 => '\u{201C}',
            0x94 => '\u{201D}',
            0x95 => '\u{2022}',
            0x96 => '\u{2013}',
            0x97 => '\u{2014}',
            _ => b as char,
        };
        out.push(ch);
    }
    out
}

/// Normalizes line endings and expands tabs so guide rendering is predictable across screens.
pub fn normalize_guide_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let stripped = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut chars = stripped.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\t' => out.push_str("    "),
            '\n' => out.push('\n'),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Removes a temporary upload file automatically when dropped unless `keep()` was called.
struct TempGuard {
    path: PathBuf,
    armed: bool,
}

impl TempGuard {
    fn new(path: PathBuf) -> Self {
        TempGuard { path, armed: true }
    }
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn place_upload(tmp: &Path, dest: &Path, name: &str, overwrite: bool) -> Result<(), UploadError> {
    if overwrite {
        return std::fs::rename(tmp, dest).map_err(|_| UploadError::Io("Could not save the guide on the Pocket.".into()));
    }
    match crate::web::files::rename_noreplace(tmp, dest) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(UploadError::Exists {
            name: name.to_string(),
            message: format!("{name} is there already."),
        }),
        Err(_) => Err(UploadError::Io("Could not save the guide on the Pocket.".into())),
    }
}

/// Streams an uploaded guide (`.txt`, `.md`, `.pdf`) into a temporary file on disk (64 KB buffer),
/// validates it before touching any existing file, places it atomically, and for PDFs extracts its
/// JPEG pages once from the single validation buffer without reading the file twice.
pub fn stream_uploaded_guide(
    data_dir: &Path,
    system: &str,
    rom: &Path,
    filename: &str,
    reader: &mut impl Read,
    expected_len: Option<u64>,
    overwrite: bool,
    abort: &dyn Fn() -> bool,
    busy: &dyn Fn() -> bool,
) -> Result<GuideFile, UploadError> {
    use std::os::unix::fs::OpenOptionsExt;

    let kind = GuideKind::from_path(Path::new(filename))
        .filter(|k| k.is_uploadable())
        .ok_or_else(|| UploadError::BadRequest("Only .txt, .md and .pdf guides are supported.".into()))?;
    // PDFs are read whole, parsed and cut into JPEG pages: none of that may run beside a game. A game that
    // starts at any point before the PDF is placed stops the upload and keeps the guide that was there.
    let game_started = || -> Result<(), UploadError> {
        if kind == GuideKind::Pdf && busy() {
            return Err(UploadError::Playing("A game is running. Upload PDF manuals after quitting the game.".into()));
        }
        Ok(())
    };
    game_started()?;
    #[cfg(feature = "brick")]
    let _idle = (kind == GuideKind::Pdf).then(crate::update::brick_io::IdleIo::enter).and_then(Result::ok);
    let cap = if kind.is_text() { MAX_GUIDE_TEXT_BYTES } else { MAX_GUIDE_PDF_BYTES };
    if let Some(len) = expected_len {
        if len == 0 {
            return Err(UploadError::BadRequest("That file is empty.".into()));
        }
        if len > cap {
            return Err(UploadError::TooLarge("That guide is too large.".into()));
        }
    }

    let stem = rom_stem(rom);
    let name = format!("{stem}.{}", kind.ext());
    let gdir = guides_dir(data_dir, system);
    let dest = gdir.join(&name);

    if !overwrite && std::fs::symlink_metadata(&dest).is_ok() {
        return Err(UploadError::Exists {
            name: name.clone(),
            message: format!("{name} is there already."),
        });
    }
    if std::fs::symlink_metadata(&dest).is_ok_and(|m| !m.is_file()) {
        return Err(UploadError::BadRequest("Something that is not a file has that name.".into()));
    }

    std::fs::create_dir_all(&gdir).map_err(|_| UploadError::Io("Could not save the guide on the Pocket.".into()))?;
    let seq = UPLOAD_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = gdir.join(format!(".{name}.{}-{seq}.upload", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)
        .map_err(|_| UploadError::Io("Could not save the guide on the Pocket.".into()))?;
    let mut guard = TempGuard::new(tmp.clone());

    let mut buf = vec![0u8; UPLOAD_CHUNK_BYTES];
    let mut head = Vec::with_capacity(4);
    let mut written: u64 = 0;
    let limit = expected_len.map_or(cap + 1, |l| l.min(cap + 1));

    loop {
        if abort() {
            return Err(UploadError::Aborted("The upload was stopped.".into()));
        }
        game_started()?;
        let want = if let Some(exp) = expected_len {
            let left = exp.saturating_sub(written);
            if left == 0 {
                break;
            }
            buf.len().min(left as usize)
        } else {
            buf.len().min((limit.saturating_sub(written)) as usize)
        };
        if want == 0 {
            break;
        }
        let n = match reader.read(&mut buf[..want]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(UploadError::BadRequest("The upload was cut off.".into())),
        };
        let chunk = &buf[..n];
        written = written.saturating_add(n as u64);
        if written > cap {
            return Err(UploadError::TooLarge("That guide is too large.".into()));
        }
        if head.len() < 4 {
            head.extend_from_slice(&chunk[..chunk.len().min(4 - head.len())]);
            if kind.is_text() {
                if head.starts_with(b"#!") || head.starts_with(b"\x7fELF") {
                    return Err(UploadError::BadRequest("That does not look like a text guide.".into()));
                }
            } else if head.len() == 4 && head.as_slice() != b"%PDF" {
                return Err(UploadError::BadRequest("That file is not a PDF.".into()));
            }
        }
        if kind.is_text() && chunk.contains(&0) {
            return Err(UploadError::BadRequest("That does not look like a text guide.".into()));
        }
        file.write_all(chunk).map_err(|_| UploadError::Io("Could not save the guide on the Pocket.".into()))?;
    }

    if written == 0 {
        return Err(UploadError::BadRequest("That file is empty.".into()));
    }
    if let Some(exp) = expected_len {
        if written < exp {
            return Err(UploadError::BadRequest("The upload was cut off.".into()));
        }
    }
    if kind == GuideKind::Pdf && !head.starts_with(b"%PDF") {
        return Err(UploadError::BadRequest("That file is not a PDF.".into()));
    }
    file.sync_all().map_err(|_| UploadError::Io("Could not save the guide on the Pocket.".into()))?;
    drop(file);

    if kind == GuideKind::Pdf {
        // Read the temporary PDF once (<= MAX_GUIDE_PDF_BYTES), validate before placing, then extract pages
        // directly from the same buffer so the file is never read twice.
        game_started()?;
        let mut pdf_bytes = Vec::with_capacity(written as usize);
        std::fs::File::open(&tmp)
            .and_then(|f| f.take(MAX_GUIDE_PDF_BYTES + 1).read_to_end(&mut pdf_bytes))
            .map_err(|_| UploadError::Io("Could not save the guide on the Pocket.".into()))?;
        let parsed = crate::manual_pdf::pages(&pdf_bytes)
            .ok_or_else(|| UploadError::BadRequest("This PDF cannot be read here.".into()))?;
        if !parsed.iter().any(|p| matches!(p, crate::manual_pdf::Page::Jpeg { .. })) {
            return Err(UploadError::BadRequest("This PDF has no scanned pages that can be shown here.".into()));
        }
        let total: usize = parsed.iter().map(|p| if let crate::manual_pdf::Page::Jpeg { len, .. } = p { *len } else { 0 }).sum();
        if total > pdf_bytes.len() {
            return Err(UploadError::BadRequest("This PDF cannot be read here.".into()));
        }
        game_started()?;
        place_upload(&tmp, &dest, &name, overwrite)?;
        guard.disarm();
        // A game that starts right after the rename only skips the page cache; it is built when the manual opens.
        if let Some((len, mtime)) = pdf_meta_len_mtime(&dest).filter(|_| !busy()) {
            let _ = write_pdf_pages_from_bytes(data_dir, system, rom, len, mtime, &pdf_bytes, &parsed);
        }
    } else {
        place_upload(&tmp, &dest, &name, overwrite)?;
        guard.disarm();
    }

    Ok(GuideFile { name, path: dest, kind, too_large: false, shared: false })
}

/// Validates and stores an in-memory guide buffer (`.txt`, `.md`, `.pdf`) for `(system, rom)` under `<data>/guides/<system>/`.
pub fn save_uploaded_guide(data_dir: &Path, system: &str, rom: &Path, filename: &str, bytes: &[u8]) -> Result<GuideFile, String> {
    let mut cursor = io::Cursor::new(bytes);
    stream_uploaded_guide(data_dir, system, rom, filename, &mut cursor, Some(bytes.len() as u64), true, &|| false, &|| false)
        .map_err(|e| e.message().to_string())
}

// ---- Guide text wrapping ----------------------------------------------------------------------------------------

/// One visual line produced by wrapping a text guide to a viewport width.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrappedLine {
    /// 0-based line number in the original text file, preserved across screen sizes and text sizes.
    pub source_line: usize,
    pub text: String,
}

/// Wraps a single logical line (`raw_line`) so every emitted visual line measures at most `max_width` pixels.
/// Blank lines stay intact and long unbroken tokens (such as ASCII dividers) break cleanly at character boundaries.
pub fn wrap_single_line(src_idx: usize, raw_line: &str, max_width: i32, measure: &mut impl FnMut(&str) -> i32) -> Vec<WrappedLine> {
    let max_width = max_width.max(1);
    let line = raw_line.trim_end();
    if line.is_empty() {
        return vec![WrappedLine { source_line: src_idx, text: String::new() }];
    }
    if measure(line) <= max_width {
        return vec![WrappedLine { source_line: src_idx, text: line.to_string() }];
    }
    let mut out = Vec::new();
    // Keep leading indentation on the first visual line of a paragraph (capped so it never crowds out words).
    let indent_len = line.chars().take_while(|&c| c == ' ').count();
    let rest = &line[indent_len..];
    let mut current = if indent_len > 0 {
        let ind = " ".repeat(indent_len.min(8));
        if measure(&ind) < max_width / 3 { ind } else { String::new() }
    } else {
        String::new()
    };
    for word in rest.split_whitespace() {
        let candidate = if current.trim().is_empty() {
            format!("{current}{word}")
        } else {
            format!("{current} {word}")
        };
        if measure(&candidate) <= max_width {
            current = candidate;
            continue;
        }
        if !current.trim().is_empty() {
            out.push(WrappedLine { source_line: src_idx, text: std::mem::take(&mut current) });
        } else {
            current.clear();
        }
        if measure(word) <= max_width {
            current.push_str(word);
        } else {
            // Hard-break an overlong unbroken token (e.g. an ASCII ruler or URL) on char boundaries.
            let mut piece = String::new();
            for ch in word.chars() {
                piece.push(ch);
                if measure(&piece) > max_width {
                    piece.pop();
                    if !piece.is_empty() {
                        out.push(WrappedLine { source_line: src_idx, text: std::mem::take(&mut piece) });
                    }
                    piece.push(ch);
                }
            }
            current = piece;
        }
    }
    if !current.is_empty() {
        out.push(WrappedLine { source_line: src_idx, text: current });
    }
    if out.is_empty() {
        out.push(WrappedLine { source_line: src_idx, text: String::new() });
    }
    out
}

/// Wraps a text guide so every emitted line measures at most `max_width` pixels.
/// Blank lines stay intact and long unbroken tokens (such as ASCII dividers) break cleanly at character boundaries.
pub fn wrap_guide(content: &str, max_width: i32, mut measure: impl FnMut(&str) -> i32) -> Vec<WrappedLine> {
    let max_width = max_width.max(1);
    let mut out = Vec::new();
    for (src_idx, raw_line) in content.split('\n').enumerate() {
        out.extend(wrap_single_line(src_idx, raw_line, max_width, &mut measure));
    }
    if out.is_empty() {
        out.push(WrappedLine { source_line: 0, text: String::new() });
    }
    out
}

/// Maps a saved logical `source_line` bookmark to the matching visual row index in `lines`.
pub fn visual_index_for_source_line(lines: &[WrappedLine], source_line: usize) -> usize {
    if lines.is_empty() {
        return 0;
    }
    lines.iter().position(|l| l.source_line >= source_line).unwrap_or(lines.len() - 1)
}

/// Maps the top visible visual row index back to its logical source line for saving.
pub fn source_line_for_visual_index(lines: &[WrappedLine], visual: usize) -> usize {
    if lines.is_empty() {
        return 0;
    }
    lines[visual.min(lines.len() - 1)].source_line
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn minimal_jpeg_pdf() -> Vec<u8> {
        let px = vec![180u8, 60, 40, 180, 60, 40, 180, 60, 40, 180, 60, 40];
        let mut jpg = Vec::new();
        jpeg_encoder::Encoder::new(&mut jpg, 85).encode(&px, 2, 2, jpeg_encoder::ColorType::Rgb).unwrap();
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\n");
        let mut offs = Vec::new();
        let mut push_obj = |id: usize, body: &[u8]| {
            offs.push(pdf.len());
            pdf.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        };
        push_obj(1, b"<< /Type /Catalog /Pages 2 0 R >>");
        push_obj(2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
        push_obj(3, b"<< /Type /Page /Parent 2 0 R /Resources << /XObject << /Im0 4 0 R >> >> /MediaBox [0 0 2 2] /Contents 5 0 R >>");
        let mut img_obj = format!("<< /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n", jpg.len()).into_bytes();
        img_obj.extend_from_slice(&jpg);
        img_obj.extend_from_slice(b"\nendstream");
        push_obj(4, &img_obj);
        push_obj(5, b"<< /Length 14 >>\nstream\nq 2 0 0 2 0 0 cm /Im0 Do Q\nendstream");
        let xref = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offs.len() + 1).as_bytes());
        for off in offs {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
        pdf
    }

    #[test]
    fn state_persists_note_and_bookmarks_atomically_and_recovers_from_backup() {
        let dir = crate::testutil::TestDir::new("game-table-state");
        let rom = Path::new("/roms/snes/Super Metroid (USA).sfc");

        // Fresh game starts empty with has_content() == false.
        let empty = discover(&dir, "snes", rom, "en", false);
        assert!(!empty.has_content());
        assert_eq!(empty.state, TableState::default());

        let saved = TableState {
            version: 0,
            note: "  Defeat Kraid first\r\nPassword: ABXY  ".into(),
            manual_page: 7,
            guide_line: 142,
            active_guide: Some("Super Metroid (USA).txt".into()),
            active_tab: Some(Tab::Guide),
            ..TableState::default()
        };
        save_state(&dir, "snes", rom, &saved).unwrap();

        let loaded = load_state(&dir, "snes", rom);
        assert_eq!(loaded.version, STATE_VERSION);
        assert_eq!(loaded.note, "  Defeat Kraid first\nPassword: ABXY");
        assert_eq!(loaded.manual_page, 7);
        assert_eq!(loaded.guide_line, 142);
        assert_eq!(loaded.active_guide.as_deref(), Some("Super Metroid (USA).txt"));
        assert_eq!(loaded.active_tab, Some(Tab::Guide));

        let bundle = discover(&dir, "snes", rom, "en", false);
        assert!(bundle.has_content());

        // Corrupt primary JSON file: backup written by fsutil::write_json restores the last good state.
        let path = state_path(&dir, "snes", rom);
        assert!(path.to_string_lossy().contains("game-table"));
        std::fs::write(&path, b"{truncated").unwrap();
        let recovered = load_state(&dir, "snes", rom);
        assert_eq!(recovered.manual_page, 7);
        assert_eq!(recovered.guide_line, 142);
        assert_eq!(recovered.note, loaded.note);
    }

    #[test]
    fn state_key_separates_extensions_and_subfolders_but_survives_mount_change() {
        let dir = crate::testutil::TestDir::new("game-table-keys");
        let sfc = Path::new("/storage/roms/snes/Chrono Trigger.sfc");
        let zip = Path::new("/storage/roms/snes/Chrono Trigger.zip");
        let sub = Path::new("/storage/roms/snes/hacks/Chrono Trigger.sfc");
        let alt_mount = Path::new("/mnt/sd2/snes/Chrono Trigger.sfc");

        assert_ne!(state_path(&dir, "snes", sfc), state_path(&dir, "snes", zip));
        assert_ne!(state_path(&dir, "snes", sfc), state_path(&dir, "snes", sub));
        assert_eq!(state_path(&dir, "snes", sfc), state_path(&dir, "snes", alt_mount));
    }

    #[test]
    fn session_update_preserves_phone_note_edited_while_reader_was_open() {
        let dir = crate::testutil::TestDir::new("game-table-merge");
        let rom = Path::new("/roms/snes/EarthBound.sfc");

        // Initial state before opening the in-game reader.
        save_state(&dir, "snes", rom, &TableState { version: 1, note: "Old note".into(), manual_page: 0, guide_line: 5, active_guide: None, active_tab: Some(Tab::Guide), ..TableState::default() }).unwrap();

        // Meanwhile, the player saves a multi-line note from their phone over /table.
        let mut phone_state = load_state(&dir, "snes", rom);
        phone_state.note = "Phone line 1\nPhone line 2".into();
        save_state(&dir, "snes", rom, &phone_state).unwrap();

        // On the handheld, the player only scrolled the guide (note was NOT edited on the handheld).
        let update = SessionUpdate {
            note: None,
            manual_page: None,
            guide_line: Some(42),
            active_guide: Some(Some("EarthBound.txt".into())),
            active_tab: Some(Tab::Guide),
            ..SessionUpdate::default()
        };
        let merged = apply_session_update(&dir, "snes", rom, &update).unwrap();
        assert_eq!(merged.note, "Phone line 1\nPhone line 2", "phone note must survive handheld scroll/close");
        assert_eq!(merged.guide_line, 42);
        assert_eq!(merged.active_guide.as_deref(), Some("EarthBound.txt"));
        assert_eq!(load_state(&dir, "snes", rom).note, "Phone line 1\nPhone line 2");
    }

    #[test]
    fn discovers_guides_beside_rom_and_in_data_guides_folder_and_flags_oversized() {
        let dir = crate::testutil::TestDir::new("game-table-guides");
        let rom_dir = dir.join("roms/gba");
        std::fs::create_dir_all(&rom_dir).unwrap();
        let rom = rom_dir.join("Golden Sun (USA).gba");
        std::fs::write(&rom, b"rom").unwrap();

        // Beside the ROM: .guide.txt and .md.
        std::fs::write(rom_dir.join("Golden Sun (USA).guide.txt"), "Chapter 1: Vale Village\n").unwrap();
        std::fs::write(rom_dir.join("Golden Sun (USA).md"), "# Djinn list\nFlint\n").unwrap();
        // Empty file beside ROM must be ignored.
        std::fs::write(rom_dir.join("Golden Sun (USA).txt"), "").unwrap();

        // Under <data>/guides/<system>/: a PDF manual, a subfolder note, and an oversized text guide.
        let gdir = guides_dir(&dir, "gba");
        std::fs::create_dir_all(gdir.join("Golden Sun (USA)")).unwrap();
        std::fs::write(gdir.join("Golden Sun (USA).pdf"), minimal_jpeg_pdf()).unwrap();
        std::fs::write(gdir.join("Golden Sun (USA)/bosses.txt"), "Saturos tips\n").unwrap();
        std::fs::write(gdir.join("Golden Sun (USA)/huge.txt"), vec![b'a'; (MAX_GUIDE_TEXT_BYTES + 16) as usize]).unwrap();

        let bundle = discover(&dir, "gba", &rom, "en", false);
        assert!(bundle.has_content());
        assert!(matches!(bundle.manual, Some(ManualSource::LocalPdf(_))));
        let names: Vec<&str> = bundle.text_guides.iter().map(|g| g.name.as_str()).collect();
        assert!(names.contains(&"Golden Sun (USA).guide.txt"));
        assert!(names.contains(&"Golden Sun (USA).md"));
        assert!(names.contains(&"bosses.txt"));
        assert!(names.contains(&"huge.txt"), "oversized guide must stay visible with too_large=true");
        assert!(bundle.text_guides.iter().find(|g| g.name == "huge.txt").unwrap().too_large);
        assert!(!names.contains(&"Golden Sun (USA).txt"), "0-byte guide must be ignored");

        // Before extraction, cached-only lookup returns None without reading the PDF.
        assert!(resolve_cached_manual_pages(&dir, "gba", &rom, bundle.manual.as_ref().unwrap()).is_none());

        // Local PDF extracts into ManualView-compatible Kept::Jpeg pages.
        let pages = resolve_local_manual_pages(&dir, "gba", &rom, bundle.manual.as_ref().unwrap()).unwrap();
        assert_eq!(pages.len(), 1);
        assert!(matches!(pages[0], Kept::Jpeg(_, 2, 2)));

        // After extraction, cached-only lookup succeeds without re-extracting.
        let cached = resolve_cached_manual_pages(&dir, "gba", &rom, bundle.manual.as_ref().unwrap()).unwrap();
        assert_eq!(cached.len(), 1);
    }

    #[test]
    fn wrap_guide_respects_max_width_and_roundtrips_bookmarks() {
        let guide = "Section 1\n\nEnter the eastern cave and collect the silver key before facing the dragon.\n==============================\nLast line.";
        let max_w = 160;
        let lines = wrap_guide(guide, max_w, |s| s.chars().count() as i32 * 10);
        assert!(lines.len() > 5);
        for l in &lines {
            let w = l.text.chars().count() as i32 * 10;
            assert!(w <= max_w, "wrapped line overflowed {max_w}: {:?} ({w})", l.text);
        }
        // Blank line stays preserved at source line 1.
        assert_eq!(lines[1], WrappedLine { source_line: 1, text: String::new() });
        // Bookmark for logical line 4 ("Last line.") maps to the exact paragraph even when re-wrapped narrower (90 px).
        let narrow = wrap_guide(guide, 90, |s| s.chars().count() as i32 * 10);
        let vis = visual_index_for_source_line(&narrow, 4);
        assert_eq!(narrow[vis].text, "Last");
        assert_eq!(narrow[vis + 1].text, "line.");
        assert_eq!(source_line_for_visual_index(&narrow, vis), 4);
        assert_eq!(source_line_for_visual_index(&narrow, vis + 1), 4);
    }

    #[test]
    fn streamed_upload_validates_conflicts_preserves_existing_on_bad_overwrite_and_cleans_stale_pdf_cache() {
        let dir = crate::testutil::TestDir::new("game-table-upload");
        let rom = Path::new("/roms/nes/Zelda.nes");

        assert!(save_uploaded_guide(&dir, "nes", rom, "evil.sh", b"#!/bin/sh\necho hi").is_err());
        assert!(save_uploaded_guide(&dir, "nes", rom, "notes.txt", b"\x7fELF\x00\x01").is_err());
        assert!(save_uploaded_guide(&dir, "nes", rom, "bad.pdf", b"not a pdf").is_err());

        // First upload succeeds without overwrite.
        let mut cur = io::Cursor::new(b"Level 1: Eagle\n");
        let saved_txt = stream_uploaded_guide(&dir, "nes", rom, "walkthrough.txt", &mut cur, Some(15), false, &|| false, &|| false).unwrap();
        assert_eq!(saved_txt.name, "Zelda.txt");
        assert!(saved_txt.path.is_file());

        // Second upload without overwrite returns Exists (409) and leaves existing file untouched.
        let mut cur2 = io::Cursor::new(b"Replacement\n");
        let conflict = stream_uploaded_guide(&dir, "nes", rom, "walkthrough2.txt", &mut cur2, Some(12), false, &|| false, &|| false);
        assert!(matches!(conflict, Err(UploadError::Exists { .. })));
        assert_eq!(std::fs::read(&saved_txt.path).unwrap(), b"Level 1: Eagle\n");

        // Bad upload with overwrite=true must NOT destroy the existing good guide.
        let mut bad = io::Cursor::new(b"\x7fELFbad");
        assert!(matches!(stream_uploaded_guide(&dir, "nes", rom, "bad.txt", &mut bad, Some(7), true, &|| false, &|| false), Err(UploadError::BadRequest(_))));
        assert_eq!(std::fs::read(&saved_txt.path).unwrap(), b"Level 1: Eagle\n");

        // Oversized text upload is refused before writing.
        let mut big = io::Cursor::new(b"x");
        assert!(matches!(
            stream_uploaded_guide(&dir, "nes", rom, "big.txt", &mut big, Some(MAX_GUIDE_TEXT_BYTES + 1), true, &|| false, &|| false),
            Err(UploadError::TooLarge(_))
        ));

        // Seed stale PDF cache for Zelda and a neighbor cache for "Zelda 2" (prefix trap).
        let cache_root = guides_dir(&dir, "nes").join(PDF_CACHE_FOLDER);
        let stale = cache_root.join("Zelda-123-456");
        let neighbor = cache_root.join("Zelda-2-123-456");
        std::fs::create_dir_all(&stale).unwrap();
        std::fs::create_dir_all(&neighbor).unwrap();

        let pdf = minimal_jpeg_pdf();
        let saved_pdf = save_uploaded_guide(&dir, "nes", rom, "scan.pdf", &pdf).unwrap();
        assert_eq!(saved_pdf.name, "Zelda.pdf");
        assert!(!stale.exists(), "stale PDF cache for the same game must be cleaned up");
        assert!(neighbor.exists(), "cache dir for another game must never be deleted");

        let bundle = discover(&dir, "nes", rom, "en", false);
        assert!(bundle.has_manual());
        assert!(bundle.has_text_guide());
        // PDF upload must already have populated the cache from its single read.
        assert!(resolve_cached_manual_pages(&dir, "nes", rom, bundle.manual.as_ref().unwrap()).is_some());
    }

    #[test]
    fn uncached_pdf_extraction_stops_the_moment_a_game_starts() {
        let dir = crate::testutil::TestDir::new("game-table-pdf-busy");
        let rom = Path::new("/roms/snes/Super Metroid.sfc");
        let gdir = guides_dir(&dir, "snes");
        std::fs::create_dir_all(&gdir).unwrap();
        let pdf = gdir.join("Super Metroid.pdf");
        std::fs::write(&pdf, minimal_jpeg_pdf()).unwrap();
        let cache = gdir.join(PDF_CACHE_FOLDER);

        // The game starts before the read, after the read, or after parsing: every stage gives up.
        for start_at in 1..=3usize {
            let calls = std::cell::Cell::new(0usize);
            let busy = || {
                calls.set(calls.get() + 1);
                calls.get() >= start_at
            };
            assert!(matches!(local_pdf_pages_unless(&dir, "snes", rom, &pdf, &busy), Err(GameStarted)), "game started at check {start_at}");
            assert!(cached_local_pdf_pages(&dir, "snes", rom, &pdf).is_none(), "no pages cached when the game started at check {start_at}");
        }
        assert!(std::fs::read_dir(&cache).map_or(true, |mut d| d.next().is_none()), "nothing written under .pdf-cache");

        // With no game the same call extracts the page.
        assert_eq!(local_pdf_pages_unless(&dir, "snes", rom, &pdf, &|| false).unwrap().map(|p| p.len()), Some(1));
    }

    #[test]
    fn closing_the_reader_stops_an_uncached_local_pdf() {
        use crate::screenscraper::manual::{Fetched, Opened};
        let dir = crate::testutil::TestDir::new("game-table-pdf-close");
        let rom = Path::new("/roms/snes/Super Metroid.sfc");
        let gdir = guides_dir(&dir, "snes");
        std::fs::create_dir_all(&gdir).unwrap();
        let pdf = gdir.join("Super Metroid.pdf");
        std::fs::write(&pdf, minimal_jpeg_pdf()).unwrap();

        // The player closes the reader (Continue) once the PDF is read: nothing more is parsed or written.
        let closed = std::sync::atomic::AtomicBool::new(false);
        let checks = std::cell::Cell::new(0);
        let stop = || {
            checks.set(checks.get() + 1);
            if checks.get() == 2 {
                closed.store(true, Ordering::Relaxed);
            }
            closed.load(Ordering::Relaxed)
        };
        assert_eq!(open_local_pdf(&dir, "snes", rom, &pdf, &stop), Opened::Ended(Ok(Fetched::Stopped)));
        assert!(cached_local_pdf_pages(&dir, "snes", rom, &pdf).is_none(), "no page may be cached after the reader closed");

        // Left open, the same guide opens.
        assert!(matches!(open_local_pdf(&dir, "snes", rom, &pdf, &|| false), Opened::Pages(p) if p.len() == 1));
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_guide_is_never_found_or_read() {
        let dir = crate::testutil::TestDir::new("game-table-guide-link");
        let outside = crate::testutil::TestDir::new("game-table-guide-outside");
        let secret = outside.join("secret.txt");
        std::fs::write(&secret, "outside the games").unwrap();
        let rom_dir = dir.join("roms/snes");
        std::fs::create_dir_all(&rom_dir).unwrap();
        let rom = rom_dir.join("Chrono Trigger.sfc");
        std::fs::write(&rom, b"rom").unwrap();
        let gdir = guides_dir(&dir, "snes");
        std::fs::create_dir_all(gdir.join("Chrono Trigger")).unwrap();
        std::os::unix::fs::symlink(&secret, gdir.join("Chrono Trigger.txt")).unwrap();
        std::os::unix::fs::symlink(&secret, gdir.join("Chrono Trigger/walkthrough.md")).unwrap();
        std::os::unix::fs::symlink(&secret, rom_dir.join("Chrono Trigger.guide.txt")).unwrap();
        std::fs::write(rom_dir.join("Chrono Trigger.md"), "a real guide").unwrap();

        let found: Vec<_> = discover_guides(&dir, "snes", &rom).into_iter().map(|g| g.name).collect();
        assert_eq!(found, vec!["Chrono Trigger.md".to_string()], "only the real file is a guide");
        assert!(read_guide_text(&gdir.join("Chrono Trigger.txt")).is_err(), "a link is never read, even when asked for by path");
        assert_eq!(read_guide_text(&rom_dir.join("Chrono Trigger.md")).unwrap().trim(), "a real guide");
    }

    #[test]
    fn concurrent_note_and_bookmark_writes_are_serialized_per_game() {
        use std::sync::mpsc;
        use std::time::Duration;
        let dir = crate::testutil::TestDir::new("game-table-serialized");
        let rom = Path::new("/roms/snes/EarthBound.sfc");
        save_state(&dir, "snes", rom, &TableState { note: "Old note".into(), ..TableState::default() }).unwrap();

        let (loaded_tx, loaded_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let (web_tx, web_rx) = mpsc::channel();
        std::thread::scope(|scope| {
            // Handheld: has read the old state and is about to write its bookmark.
            let dir_ref: &Path = &dir;
            scope.spawn(move || {
                update_state(dir_ref, "snes", rom, |state| {
                    loaded_tx.send(state.note.clone()).unwrap();
                    go_rx.recv().unwrap();
                    state.guide_line = 42;
                })
                .unwrap();
            });
            assert_eq!(loaded_rx.recv().unwrap(), "Old note");
            // Browser: saves a new note in between.
            scope.spawn(|| {
                let update = SessionUpdate { note: Some("New note from the phone".into()), ..SessionUpdate::default() };
                web_tx.send(apply_session_update(&dir, "snes", rom, &update).unwrap()).unwrap();
            });
            let early = web_rx.recv_timeout(Duration::from_millis(300));
            go_tx.send(()).unwrap();
            assert!(early.is_err(), "the phone's write waits for the handheld's read-modify-write");
            let web = web_rx.recv_timeout(Duration::from_secs(10)).expect("the phone's write finishes after the handheld's");
            assert_eq!(web.guide_line, 42, "the phone's write sees the handheld's bookmark");
        });
        let disk = load_state(&dir, "snes", rom);
        assert_eq!(disk.note, "New note from the phone", "the confirmed phone note is never lost");
        assert_eq!(disk.guide_line, 42, "the handheld bookmark is kept too");

        // Another game is never held up by this one's lock.
        let other = Path::new("/roms/snes/Chrono Trigger.sfc");
        let lock = state_lock(&state_path(&dir, "snes", rom));
        let _held = lock.lock().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| tx.send(update_state(&dir, "snes", other, |s| s.guide_line = 7).is_ok()).unwrap());
            assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(true));
        });
    }

    #[test]
    fn streamed_guide_upload_falls_back_to_rename_reserving_on_fat_and_preserves_existing() {
        let dir = crate::testutil::TestDir::new("game-table-upload-fat");
        let rom = Path::new("/roms/gba/Metroid Fusion.gba");
        let guard = crate::web::files::RenameFallbackGuard::new(Some(libc::EINVAL), Some(libc::EPERM));

        // New upload succeeds via rename_reserving when renameat2 and hard_link are unsupported.
        let mut cur = io::Cursor::new(b"Sector 1 tips\n");
        let saved = stream_uploaded_guide(&dir, "gba", rom, "walkthrough.txt", &mut cur, Some(14), false, &|| false, &|| false).unwrap();
        assert_eq!(saved.name, "Metroid Fusion.txt");
        assert_eq!(std::fs::read(&saved.path).unwrap(), b"Sector 1 tips\n");
        assert_eq!(guard.reserved_calls(), 1);

        // A file appearing during the upload triggers Exists at placement and stays untouched.
        struct RacingReader {
            data: io::Cursor<&'static [u8]>,
            dest: PathBuf,
            planted: bool,
        }
        impl Read for RacingReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if !self.planted {
                    self.planted = true;
                    std::fs::write(&self.dest, b"Existing guide\n")?;
                }
                self.data.read(buf)
            }
        }
        let rom2 = Path::new("/roms/gba/Zero Mission.gba");
        let dest2 = guides_dir(&dir, "gba").join("Zero Mission.md");
        let mut racing = RacingReader { data: io::Cursor::new(b"New guide\n"), dest: dest2.clone(), planted: false };
        let conflict = stream_uploaded_guide(&dir, "gba", rom2, "tips.md", &mut racing, Some(10), false, &|| false, &|| false);
        assert!(matches!(conflict, Err(UploadError::Exists { ref name, .. }) if name == "Zero Mission.md"));
        assert_eq!(std::fs::read(&dest2).unwrap(), b"Existing guide\n");
        assert_eq!(guard.reserved_calls(), 2);

        // Rename failure removes only the 0-byte placeholder and leaves no empty guide behind.
        let missing_tmp = guides_dir(&dir, "gba").join(".missing.upload");
        let failed_dest = guides_dir(&dir, "gba").join("Ghost.txt");
        assert!(matches!(place_upload(&missing_tmp, &failed_dest, "Ghost.txt", false), Err(UploadError::Io(_))));
        assert!(!failed_dest.exists());
        assert_eq!(guard.reserved_calls(), 3);

        // No leftover .upload temporary files remain in the guides directory.
        let leftovers: Vec<_> = std::fs::read_dir(guides_dir(&dir, "gba"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".upload"))
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
    }
}
