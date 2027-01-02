//! One-click Web Companion migration bundle export and restore (`GET /api/migration/bundle.zip`,
//! `POST /api/migration/bundle`).
//!
//! Designed for painless single-card (1-SD) migrations:
//! - Export pins every allowlisted file handle upfront through verified `DirFd` + component-wise
//!   `O_NOFOLLOW`, verifies that the complete ZIP (including archive headers) satisfies the exact
//!   import limits (`64 MiB` total ZIP, `4096` entries, `256 MiB` unpacked), and streams directly
//!   from those already-opened handles without reopening any path.
//! - Import serializes concurrent restores (`409 Conflict`), streams ZIP entries straight onto an
//!   exclusive temp staging directory on disk under a running byte budget (avoiding large RAM
//!   buffers on low-memory handhelds), runs typed upfront validation on every data file before
//!   writing a single live byte, backs up existing saves (`Reason::BeforeRestore`), guards both
//!   members of SRAM+RTC pairs transactionally before moving either aside, rolls back partial data
//!   writes on error, and reports live reload failures honestly.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, BufRead, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::api::Ctx;
use super::files::Roots;
use super::http::{Request, Response};
use super::{saves, zip, Edit};
use crate::card_save_import::{
    copy_psp_savedir_in_dir, copy_save_pair_in_dir, copy_single_file_in_dir, FileCopyOutcome, PairCopyOutcome, PspDirCopyOutcome,
};
use crate::curator::store;
use crate::fsutil::dirfd::{sync_dirs_checked, DirFd, EntryKind, PublishNoReplace};
use crate::moments::outside;
use crate::{migration_data, play_log};

/// Schema version stored in `manifest.json`.
pub const SCHEMA_VERSION: u32 = 1;
/// Maximum accepted compressed upload size for `POST /api/migration/bundle` (64 MiB).
pub const MAX_UPLOAD_BYTES: u64 = 64 << 20;
/// Maximum total unpacked size across all entries in a bundle (256 MiB).
pub const MAX_UNPACKED_BYTES: u64 = 256 << 20;
/// Maximum file entries accepted in a bundle.
pub const MAX_BUNDLE_FILES: usize = 4_096;
/// Maximum size of a single battery save inside a bundle (64 MiB).
pub const MAX_SAVE_FILE_BYTES: u64 = 64 << 20;
/// Maximum size of a single allowlisted data/settings file inside a bundle (4 MiB).
pub const MAX_DATA_FILE_BYTES: u64 = 4 << 20;
/// Maximum size of `manifest.json` (64 KiB).
pub const MAX_MANIFEST_BYTES: u64 = 64 << 10;

/// Allowlisted nested subdirectories under `data_dir` included in migration bundles.
const DATA_ALLOWLIST_DIRS: &[&str] = &["game-settings", "core-options"];

static STAGE_SEQ: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
thread_local! {
    /// Optional test failpoint matching the `tag` passed to `move_existing_aside` (for example `"rtc"`).
    static FAIL_MOVE_ASIDE_TAG: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// What that failure is (an errno).
    static FAIL_MOVE_ASIDE_ERRNO: std::cell::Cell<i32> = const { std::cell::Cell::new(libc::EIO) };
    /// Optional test failpoint matching `fname` right after `rename_replace_within` in `write_atomic_data_in_dir`.
    static FAIL_AFTER_DATA_RENAME_FILE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// What happens between the copy of the old saves and the first new one.
    static AFTER_COPY: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

/// Export limits matching the import limits enforced by `POST /api/migration/bundle`.
#[derive(Clone, Copy, Debug)]
struct BundleLimits {
    max_zip_bytes: u64,
    max_unpacked_bytes: u64,
    max_files: usize,
    max_save_file_bytes: u64,
    max_data_file_bytes: u64,
    max_manifest_bytes: u64,
}

impl Default for BundleLimits {
    fn default() -> Self {
        Self {
            max_zip_bytes: MAX_UPLOAD_BYTES,
            max_unpacked_bytes: MAX_UNPACKED_BYTES,
            max_files: MAX_BUNDLE_FILES,
            max_save_file_bytes: MAX_SAVE_FILE_BYTES,
            max_data_file_bytes: MAX_DATA_FILE_BYTES,
            max_manifest_bytes: MAX_MANIFEST_BYTES,
        }
    }
}

/// Returns true if `rel` is a clean POSIX relative path with no traversal, backslashes, NUL bytes,
/// empty components, or hidden `.` components.
fn is_plain_rel_str(rel: &str, max_depth: usize) -> bool {
    if rel.is_empty()
        || rel.starts_with('/')
        || rel.ends_with('/')
        || rel.contains('\\')
        || rel.contains('\0')
        || rel.contains(':')
    {
        return false;
    }
    let mut depth = 0usize;
    for part in rel.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.starts_with('.') {
            return false;
        }
        depth += 1;
        if depth > max_depth {
            return false;
        }
    }
    depth > 0
}

/// True when `rel` under `data/` is on the strict non-secret allowlist.
/// Shares the exact same `game-settings/` and `core-options/` allowlist as slot-2 migration.
pub fn is_allowed_data_rel(rel: &str) -> bool {
    if !is_plain_rel_str(rel, 3) {
        return false;
    }
    if !rel.contains('/') {
        return migration_data::top_level_files().any(|f| f == rel);
    }
    crate::migration::is_allowed_settings_subdir_rel(rel)
}

/// True when a relative save path refers to a save state, a backup directory, or a state thumbnail.
fn is_state_or_backup_rel(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    for seg in &parts {
        let low = seg.to_ascii_lowercase();
        if matches!(
            low.as_str(),
            "savestates" | "states" | "savestate" | "ppsspp_state" | "backup" | "backups" | "sync-backups"
        ) || low.starts_with('.')
        {
            return true;
        }
    }
    let Some(fname) = parts.last() else { return true };
    // In a PSP save's folder the saves backup's rule alone decides: the game names the files, so words in a name say
    // nothing, and a slot that lost one of its files is no save any more.
    let in_psp_savedata = parts
        .windows(2)
        .any(|w| w[0].eq_ignore_ascii_case("psp") && w[1].eq_ignore_ascii_case("savedata"));
    if in_psp_savedata {
        return !crate::backup_saves::is_allowed_psp_save_filename(fname);
    }
    let low_name = fname.to_ascii_lowercase();
    if low_name.contains(".pstate") || crate::migration::is_legacy_state_filename(fname) {
        return true;
    }
    // State preview thumbnails are never battery saves.
    low_name.ends_with(".png")
}

/// True when `rel` under `saves/` is a permitted battery save path.
pub fn is_allowed_save_rel(rel: &str) -> bool {
    if !is_plain_rel_str(rel, 10) || is_state_or_backup_rel(rel) {
        return false;
    }
    crate::backup_saves::wanted(rel)
}

fn dated_bundle_name(now: u64) -> String {
    let (_, date) = zip::dos_time(now);
    format!(
        "pocket-migration-{:04}-{:02}-{:02}.zip",
        (date >> 9) + 1980,
        (date >> 5) & 15,
        date & 31
    )
}

fn stopper(ctx: &Ctx) -> impl Fn() -> bool + Send + 'static {
    let (shared, stopped) = (Arc::clone(&ctx.shared), Arc::clone(&ctx.stopped));
    move || shared.playing() || stopped.load(Ordering::Relaxed)
}

fn seconds(m: &fs::Metadata) -> u64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

fn is_symlink_loop_err(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        e.raw_os_error() == Some(libc::ELOOP)
    }
    #[cfg(not(unix))]
    {
        let _ = e;
        false
    }
}

/// On Linux, `openat(..., O_DIRECTORY | O_NOFOLLOW)` on a symlink returns `ENOTDIR` or `ELOOP`.
fn is_symlink_dir_err(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        matches!(e.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR))
    }
    #[cfg(not(unix))]
    {
        let _ = e;
        false
    }
}

fn read_pinned_bounded_and_rewind(
    file: &mut File,
    expected_size: u64,
    max_bytes: u64,
    label: &str,
) -> Result<Vec<u8>, BundleError> {
    if expected_size > max_bytes {
        return Err(BundleError::too_large(format!(
            "{label} exceeds the 4 MiB migration bundle file limit."
        )));
    }
    let mut bytes = Vec::with_capacity(expected_size as usize);
    (&mut *file)
        .take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| BundleError::io(format!("Could not read {label} for export: {e}")))?;
    if bytes.len() as u64 > max_bytes {
        return Err(BundleError::too_large(format!(
            "{label} exceeds the 4 MiB migration bundle file limit."
        )));
    }
    if bytes.len() as u64 != expected_size {
        return Err(BundleError::io(format!(
            "{label} changed while preparing the migration bundle."
        )));
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|e| BundleError::io(format!("Could not rewind {label} for export: {e}")))?;
    Ok(bytes)
}

/// The data files, with their contents as they may leave ([`clean_data_entry`]).
fn collect_export_data(
    data_dir: &Path,
    limits: BundleLimits,
) -> Result<Vec<zip::MemoryEntry>, BundleError> {
    let mut cleaned = Vec::new();
    let mut out = Vec::new();
    let root_fd = match DirFd::open_root_allow_mount(data_dir) {
        Ok(fd) => fd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(cleaned),
        Err(e) => {
            return Err(BundleError::io(format!(
                "Could not open the data folder for export: {e}"
            )))
        }
    };
    let mut seen: HashSet<String> = HashSet::new();

    // With Play history off, what was recorded stays private (`play_log::log_for`).
    let history = crate::curator::prefs::shares_history(data_dir);
    for name in migration_data::top_level_files().filter(|f| *f != play_log::FILE || history) {
        let found = root_fd.find_entry_ci(OsStr::new(name)).map_err(|e| {
            BundleError::io(format!("Could not inspect the data folder for {name}: {e}"))
        })?;
        let Some(e) = found else { continue };
        if e.kind == EntryKind::Symlink {
            continue;
        }
        if e.kind != EntryKind::File {
            continue;
        }
        let Some(actual) = e.name.to_str() else { continue };
        let rel = actual.to_string();
        if !is_allowed_data_rel(&rel) {
            continue;
        }
        let (mut file, id) = match root_fd.open_file_read(&e.name) {
            Ok(pair) => pair,
            Err(err) if is_symlink_loop_err(&err) => continue,
            Err(err) => {
                return Err(BundleError::io(format!(
                    "Could not open data/{rel} for export: {err}"
                )))
            }
        };
        let bytes = read_pinned_bounded_and_rewind(
            &mut file,
            id.size,
            limits.max_data_file_bytes,
            &format!("data/{rel}"),
        )?;
        // A play log without a byte is one not begun yet; every other empty file is damage, and refused below.
        if name == play_log::FILE && bytes.is_empty() {
            continue;
        }
        // Every file passes the same filter as on `POST /api/migration/bundle`, so what is exported can be imported, and
        // nothing pocket-ui doesn't know leaves the device in it.
        let mut bytes = clean_data_entry(&rel, &bytes)?;
        if name == crate::curator::prefs::FILE {
            bytes = with_not_shelves(bytes, data_dir)?;
        }
        if seen.insert(rel.to_ascii_lowercase()) {
            cleaned.push(zip::MemoryEntry {
                name: format!("data/{rel}"),
                bytes,
                modified: file.metadata().ok().map_or(0, |m| seconds(&m)),
            });
        }
    }

    for dir_name in DATA_ALLOWLIST_DIRS {
        let sub_fd = match root_fd.open_subdir(OsStr::new(dir_name)) {
            Ok(fd) => fd,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) if is_symlink_dir_err(&e) => {
                return Err(BundleError::bad(format!(
                    "Refused symlinked data/{dir_name} folder during export."
                )))
            }
            Err(e) => {
                return Err(BundleError::io(format!(
                    "Could not open data/{dir_name} for export: {e}"
                )))
            }
        };
        let mut visited_dirs: HashSet<(u64, u64)> = HashSet::new();
        walk_export_data_dir(
            dir_name,
            &sub_fd,
            0,
            limits,
            &mut visited_dirs,
            &mut seen,
            &mut out,
        )?;
    }

    cleaned.sort_by(|a, b| a.name.cmp(&b.name));
    out.sort_by(|a, b| a.name.cmp(&b.name));
    cleaned.append(&mut out);
    Ok(cleaned)
}

#[allow(clippy::too_many_arguments)]
fn walk_export_data_dir(
    rel_dir: &str,
    dir: &DirFd,
    depth: usize,
    limits: BundleLimits,
    visited_dirs: &mut HashSet<(u64, u64)>,
    seen: &mut HashSet<String>,
    out: &mut Vec<zip::MemoryEntry>,
) -> Result<(), BundleError> {
    if depth > 1 {
        return Ok(());
    }
    let id = dir.identity().map_err(|e| {
        BundleError::io(format!("Could not verify data/{rel_dir}: {e}"))
    })?;
    if !visited_dirs.insert((id.dev, id.ino)) {
        return Ok(());
    }
    let entries = dir.read_entries().map_err(|e| {
        BundleError::io(format!("Could not read data/{rel_dir}: {e}"))
    })?;
    for entry in entries {
        if entry.kind == EntryKind::Symlink {
            continue;
        }
        let Some(name) = entry.name.to_str() else { continue };
        // Which names may go is `is_allowed_data_rel`'s and `is_known_settings_system`'s to say: a file here is named after a game.
        if name.starts_with('.') {
            continue;
        }
        let rel = format!("{rel_dir}/{name}");
        match entry.kind {
            EntryKind::Dir => {
                if depth >= 1
                    || rel_dir != "game-settings"
                    || !crate::migration::is_known_settings_system(name)
                {
                    continue;
                }
                let sub = dir.open_subdir(&entry.name).map_err(|e| {
                    if is_symlink_dir_err(&e) {
                        BundleError::bad(format!(
                            "Refused symlinked folder data/{rel} during export."
                        ))
                    } else {
                        BundleError::io(format!("Could not open data/{rel}: {e}"))
                    }
                })?;
                walk_export_data_dir(&rel, &sub, depth + 1, limits, visited_dirs, seen, out)?;
            }
            EntryKind::File => {
                if !is_allowed_data_rel(&rel) {
                    continue;
                }
                let (mut file, fid) = match dir.open_file_read(&entry.name) {
                    Ok(pair) => pair,
                    Err(e) if is_symlink_loop_err(&e) => continue,
                    Err(e) => {
                        return Err(BundleError::io(format!(
                            "Could not open data/{rel} for export: {e}"
                        )))
                    }
                };
                if fid.size == 0 {
                    continue;
                }
                let bytes = read_pinned_bounded_and_rewind(
                    &mut file,
                    fid.size,
                    limits.max_data_file_bytes,
                    &format!("data/{rel}"),
                )?;
                // Content-validate `game-settings/` and `core-options/` files against their strict
                // schemas so stray or non-schema files (such as `game-settings/gba/auth.json`) are
                // excluded and every exported entry is guaranteed importable.
                // What leaves is what was checked, never the file's own bytes.
                let Ok(bytes) = clean_data_entry(&rel, &bytes) else { continue };

                let key = rel.to_ascii_lowercase();
                if !seen.insert(key) {
                    continue;
                }
                let modified = file.metadata().ok().map_or(0, |m| seconds(&m));
                out.push(zip::MemoryEntry { name: format!("data/{rel}"), bytes, modified });
            }
            _ => {}
        }
    }
    Ok(())
}

fn collect_export_saves(
    roots: &Roots,
    limits: BundleLimits,
) -> Result<Vec<zip::PinnedEntry>, BundleError> {
    let (raw_saves, unreadable) = saves::card_files_checked(roots, false);
    if unreadable > 0 {
        return Err(BundleError::io(
            "Some save folders could not be read, so the migration bundle was not exported.",
        ));
    }

    let storage = roots.roms.parent().unwrap_or(Path::new("/"));
    let storage_fd = DirFd::open_root_allow_mount(storage)
        .map_err(|e| BundleError::io(format!("Could not open storage folder: {e}")))?;
    let own_saves_fd = match &roots.saves {
        Some(own) => match DirFd::open_root_allow_mount(own) {
            Ok(fd) => Some(fd),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => {
                return Err(BundleError::io(format!(
                    "Could not open saves folder: {e}"
                )))
            }
        },
        None => None,
    };

    let mut save_entries: Vec<zip::PinnedEntry> = Vec::new();
    let mut seen_saves: HashSet<String> = HashSet::new();

    for (rel, _, _, _) in raw_saves {
        if !is_allowed_save_rel(&rel) {
            continue;
        }
        // `Game.srm` and `game.srm` are two saves on a card that tells them apart: both go along, and `place_saves` finds each
        // a place.
        if !seen_saves.insert(rel.clone()) {
            continue;
        }
        let (root_fd, inner_rel) = match (own_saves_fd.as_ref(), rel.strip_prefix("saves/")) {
            (Some(own), Some(sub)) => (own, sub),
            _ => (&storage_fd, rel.as_str()),
        };
        let rel_path = Path::new(inner_rel);
        let Some(fname) = rel_path.file_name() else { continue };
        let parent_rel = rel_path.parent().unwrap_or_else(|| Path::new(""));
        let dir_fd = if parent_rel.as_os_str().is_empty() {
            root_fd
                .try_clone()
                .map_err(|e| BundleError::io(format!("Could not open save folder: {e}")))?
        } else {
            root_fd.open_rel_dir(parent_rel).map_err(|e| {
                if is_symlink_dir_err(&e) {
                    BundleError::bad(format!(
                        "Refused symlinked folder while exporting saves/{rel}."
                    ))
                } else {
                    BundleError::io(format!("Could not open folder for saves/{rel}: {e}"))
                }
            })?
        };
        // Skip leaf symlinks explicitly, but fail closed on real I/O errors.
        let st = dir_fd.stat_entry(fname).map_err(|e| {
            BundleError::io(format!("Could not inspect saves/{rel}: {e}"))
        })?;
        if (st.st_mode as libc::mode_t & libc::S_IFMT) == libc::S_IFLNK {
            continue;
        }
        let (file, fid) = match dir_fd.open_file_read(fname) {
            Ok(pair) => pair,
            Err(e) if is_symlink_loop_err(&e) => continue,
            Err(e) => {
                return Err(BundleError::io(format!(
                    "Could not open saves/{rel} for export: {e}"
                )))
            }
        };
        if fid.size > limits.max_save_file_bytes {
            return Err(BundleError::too_large(format!(
                "saves/{rel} exceeds the 64 MiB migration bundle file limit."
            )));
        }
        let modified = file.metadata().ok().map_or(0, |m| seconds(&m));
        save_entries.push(zip::PinnedEntry {
            name: format!("saves/{rel}"),
            file,
            size: fid.size,
            modified,
        });
    }

    save_entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(save_entries)
}

struct PreparedExport {
    mem: Vec<zip::MemoryEntry>,
    disk_entries: Vec<zip::PinnedEntry>,
    now: u64,
    max_zip_bytes: u64,
}

fn prepare_export(
    roots: &Roots,
    data_dir: &Path,
    limits: BundleLimits,
) -> Result<PreparedExport, BundleError> {
    let save_entries = collect_export_saves(roots, limits)?;
    let data_files = collect_export_data(data_dir, limits)?;
    let now = crate::recents::now_secs();
    let manifest_val = json!({
        "version": SCHEMA_VERSION,
        "kind": "pocket-ui-migration-bundle",
        "created": now,
        "app": crate::update::app_version(),
        "saves": save_entries.len(),
        "data": data_files.len(),
        // Where this device's games look for their saves: which of two saves of one game is the current one (`place_saves`).
        "own_saves": roots.saves.is_some(),
    });
    let manifest_bytes = serde_json::to_vec_pretty(&manifest_val)
        .map_err(|_| BundleError::io("Could not build the migration manifest."))?;
    if manifest_bytes.len() as u64 > limits.max_manifest_bytes {
        return Err(BundleError::too_large(
            "The migration manifest exceeds the maximum allowed size.",
        ));
    }

    let total_files = 1usize
        .saturating_add(save_entries.len())
        .saturating_add(data_files.len());
    if total_files > limits.max_files {
        return Err(BundleError::too_large(format!(
            "Your migration bundle has too many files ({total_files}; limit is {}).",
            limits.max_files
        )));
    }

    let mut mem = vec![zip::MemoryEntry {
        name: "manifest.json".to_string(),
        bytes: manifest_bytes,
        modified: now,
    }];
    mem.extend(data_files);
    let disk_entries = save_entries;

    let total_unpacked: u64 = mem
        .iter()
        .map(|m| m.bytes.len() as u64)
        .chain(disk_entries.iter().map(|e| e.size))
        .try_fold(0u64, u64::checked_add)
        .ok_or_else(|| BundleError::too_large("Your migration bundle is too large for one ZIP."))?;
    if total_unpacked > limits.max_unpacked_bytes {
        return Err(BundleError::too_large(
            "Your migration bundle exceeds the 256 MiB unpacked import limit.",
        ));
    }

    let exact_zip_bytes = zip::exact_stored_zip_size(&mem, &disk_entries)
        .ok_or_else(|| BundleError::too_large("Your migration bundle is too large for one ZIP."))?;
    if exact_zip_bytes > limits.max_zip_bytes || !zip::fits(total_files, exact_zip_bytes) {
        return Err(BundleError::too_large(
            "Your migration bundle exceeds the 64 MiB import size limit (including ZIP headers).",
        ));
    }

    Ok(PreparedExport {
        mem,
        disk_entries,
        now,
        max_zip_bytes: limits.max_zip_bytes,
    })
}

/// `GET /api/migration/bundle.zip`: pins all allowlisted handles via verified `DirFd` + `O_NOFOLLOW`,
/// checks exact import limits including ZIP header overhead, and streams directly from open handles.
pub fn download(ctx: &Ctx) -> Result<Response, Response> {
    let prepared = prepare_export(&ctx.roots, &ctx.shared.data_dir, BundleLimits::default())
        .map_err(|e| Response::error(e.status, &e.message))?;
    let filename = dated_bundle_name(prepared.now);
    let stop = stopper(ctx);
    let count = prepared.mem.len() + prepared.disk_entries.len();
    println!("web: migration bundle ZIP, {count} files");
    let mem = prepared.mem;
    let disk_entries = prepared.disk_entries;
    let max_zip_bytes = prepared.max_zip_bytes;
    Ok(Response::stream(200, "application/zip", move |w: &mut dyn Write| {
        zip::write_pinned(w, &mem, disk_entries, max_zip_bytes, &stop)
    })
    .with("Content-Disposition", &saves::attachment(&filename)))
}

// --- What a data file may carry -------------------------------------------------------------

/// A data file as it may leave this device or arrive on it: known fields only (`migration_data::clean`), or an error when it
/// is not what its name says. Files below `game-settings/` and `core-options/` are taken whole or not at all, written anew.
fn clean_data_entry(rel: &str, bytes: &[u8]) -> Result<Vec<u8>, BundleError> {
    let cleaned = if rel.contains('/') {
        migration_data::rewritten(bytes, |b| crate::migration::validate_settings_subdir_bytes(rel, b))
    } else {
        migration_data::clean(rel, bytes)
    };
    cleaned.map_err(|why| BundleError::bad(format!("data/{rel} is invalid: {why}")))
}

/// Where a bundle has the smart shelves with exclusions: a field of `data/curator.json`. Versions without them drop a field they
/// don't know, and would refuse the whole bundle for a file they don't know.
const NOT_SHELVES: &str = "not_shelves";

/// The cleaned `curator.json` of a bundle with this device's smart shelves that `curator.json` itself can't have.
fn with_not_shelves(curator: Vec<u8>, data_dir: &Path) -> Result<Vec<u8>, BundleError> {
    let failed = |e: String| BundleError::bad(format!("data/{} is invalid: {e}", store::FILE));
    let shelves = store::portable(data_dir).map_err(|e| failed(e.to_string()))?;
    if shelves.is_empty() {
        return Ok(curator);
    }
    let mut all: Value = serde_json::from_slice(&curator).map_err(|e| failed(e.to_string()))?;
    all[NOT_SHELVES] = Value::Array(shelves);
    serde_json::to_vec(&all).map_err(|e| failed(e.to_string()))
}

/// The smart shelves [`with_not_shelves`] put into a bundle's `curator.json`; None from a version that knows none, which says
/// nothing about those here.
fn not_shelves(curator: &[u8]) -> Result<Option<Vec<serde_json::Map<String, Value>>>, BundleError> {
    let all: Value = serde_json::from_slice(curator).unwrap_or_default();
    let shelves = all.get(NOT_SHELVES).map(store::from_portable).transpose();
    shelves.map_err(|why| BundleError::bad(format!("data/{} is invalid: {why}", crate::curator::prefs::FILE)))
}

// --- ZIP parsing and streaming disk-staging for POST /api/migration/bundle ----------------------------------

struct ZipEntryMeta {
    name: String,
    flags: u16,
    method: u16,
    crc32: u32,
    compressed_size: u64,
    uncompressed_size: u64,
    local_offset: u64,
    unix_mode: u32,
}

#[derive(Debug)]
struct BundleError {
    status: u16,
    message: String,
    /// The place can't be written ([`is_unwritable`]): the save stays in the bundle, the others go on.
    unwritable: bool,
}

impl BundleError {
    fn bad(msg: impl Into<String>) -> Self {
        Self { status: 400, message: msg.into(), unwritable: false }
    }
    fn too_large(msg: impl Into<String>) -> Self {
        Self { status: 413, message: msg.into(), unwritable: false }
    }
    fn io(msg: impl Into<String>) -> Self {
        Self { status: 500, message: msg.into(), unwritable: false }
    }
    /// A write, a new file or a rename at a save's place that failed with `e`.
    fn write(msg: impl Into<String>, e: &io::Error) -> Self {
        Self { unwritable: is_unwritable(e), ..Self::io(format!("{}: {e}", msg.into())) }
    }
    fn into_response(self) -> Response {
        Response::json(self.status, &json!({ "ok": false, "error": self.message }))
    }
}

fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn parse_zip_directory(f: &mut File, file_len: u64) -> Result<Vec<ZipEntryMeta>, BundleError> {
    if file_len < 22 {
        return Err(BundleError::bad("That file is not a valid ZIP archive."));
    }
    let tail_len = file_len.min(22 + 65_535) as usize;
    let mut tail = vec![0u8; tail_len];
    f.seek(SeekFrom::Start(file_len - tail_len as u64))
        .map_err(|e| BundleError::io(format!("Could not read the uploaded bundle: {e}")))?;
    f.read_exact(&mut tail)
        .map_err(|e| BundleError::io(format!("Could not read the uploaded bundle: {e}")))?;

    let eocd_at = (0..=tail_len - 22)
        .rev()
        .find(|&i| tail[i..].starts_with(b"PK\x05\x06"))
        .ok_or_else(|| BundleError::bad("That file is not a valid ZIP archive."))?;

    let disk_num = le16(&tail, eocd_at + 4).unwrap_or(0);
    let cd_disk = le16(&tail, eocd_at + 6).unwrap_or(0);
    if disk_num != 0 || cd_disk != 0 {
        return Err(BundleError::bad("Split ZIP archives are not supported."));
    }
    let count_disk = le16(&tail, eocd_at + 8).unwrap_or(0) as usize;
    let count_total = le16(&tail, eocd_at + 10).unwrap_or(0) as usize;
    let cd_size = le32(&tail, eocd_at + 12).unwrap_or(0) as u64;
    let cd_offset = le32(&tail, eocd_at + 16).unwrap_or(0) as u64;

    if count_disk != count_total
        || count_total == 0xFFFF
        || cd_size == 0xFFFF_FFFF
        || cd_offset == 0xFFFF_FFFF
    {
        return Err(BundleError::bad("Unsupported ZIP archive format."));
    }
    if count_total > MAX_BUNDLE_FILES {
        return Err(BundleError::too_large(format!(
            "The bundle contains too many files (limit is {MAX_BUNDLE_FILES})."
        )));
    }
    if cd_size > 16 << 20 || cd_offset.saturating_add(cd_size) > file_len {
        return Err(BundleError::bad("The ZIP directory is damaged."));
    }

    let mut cd = vec![0u8; cd_size as usize];
    f.seek(SeekFrom::Start(cd_offset))
        .map_err(|e| BundleError::io(format!("Could not read the uploaded bundle: {e}")))?;
    f.read_exact(&mut cd)
        .map_err(|e| BundleError::io(format!("Could not read the uploaded bundle: {e}")))?;

    let mut out = Vec::with_capacity(count_total);
    let mut at = 0usize;
    for _ in 0..count_total {
        if !cd.get(at..).is_some_and(|s| s.starts_with(b"PK\x01\x02")) {
            return Err(BundleError::bad("The ZIP directory is damaged."));
        }
        let flags = le16(&cd, at + 8).ok_or_else(|| BundleError::bad("The ZIP directory is damaged."))?;
        let method = le16(&cd, at + 10).ok_or_else(|| BundleError::bad("The ZIP directory is damaged."))?;
        let crc32 = le32(&cd, at + 16).ok_or_else(|| BundleError::bad("The ZIP directory is damaged."))?;
        let compressed_size = le32(&cd, at + 20).ok_or_else(|| BundleError::bad("The ZIP directory is damaged."))? as u64;
        let uncompressed_size = le32(&cd, at + 24).ok_or_else(|| BundleError::bad("The ZIP directory is damaged."))? as u64;
        let name_len = le16(&cd, at + 28).ok_or_else(|| BundleError::bad("The ZIP directory is damaged."))? as usize;
        let extra_len = le16(&cd, at + 30).ok_or_else(|| BundleError::bad("The ZIP directory is damaged."))? as usize;
        let comment_len = le16(&cd, at + 32).ok_or_else(|| BundleError::bad("The ZIP directory is damaged."))? as usize;
        let ext_attr = le32(&cd, at + 38).ok_or_else(|| BundleError::bad("The ZIP directory is damaged."))?;
        let local_offset = le32(&cd, at + 42).ok_or_else(|| BundleError::bad("The ZIP directory is damaged."))? as u64;

        let name_bytes = cd
            .get(at + 46..at + 46 + name_len)
            .ok_or_else(|| BundleError::bad("The ZIP directory is damaged."))?;
        let name = std::str::from_utf8(name_bytes)
            .map_err(|_| BundleError::bad("The bundle contains a non-UTF-8 file name."))?
            .to_string();

        if flags & 1 != 0 {
            return Err(BundleError::bad("Encrypted ZIP archives are not supported."));
        }
        if method != 0 && method != 8 {
            return Err(BundleError::bad("Unsupported ZIP compression method."));
        }
        if compressed_size == 0xFFFF_FFFF || uncompressed_size == 0xFFFF_FFFF || local_offset == 0xFFFF_FFFF {
            return Err(BundleError::bad("ZIP64 archives are not supported."));
        }

        let unix_mode = (ext_attr >> 16) & 0o170_000;
        if unix_mode == 0o120_000 {
            return Err(BundleError::bad("Symlinks are not allowed in a migration bundle."));
        }
        if unix_mode != 0 && unix_mode != 0o100_000 && unix_mode != 0o040_000 {
            return Err(BundleError::bad("Special file entries are not allowed in a migration bundle."));
        }

        out.push(ZipEntryMeta {
            name,
            flags,
            method,
            crc32,
            compressed_size,
            uncompressed_size,
            local_offset,
            unix_mode,
        });
        at = at
            .checked_add(46)
            .and_then(|v| v.checked_add(name_len))
            .and_then(|v| v.checked_add(extra_len))
            .and_then(|v| v.checked_add(comment_len))
            .ok_or_else(|| BundleError::bad("The ZIP directory is damaged."))?;
    }
    Ok(out)
}

/// Streams one ZIP entry directly from `f` into `sink` using fixed-size buffers (never buffering
/// the entire compressed or uncompressed entry in RAM), enforcing `max_bytes`, declared size, and CRC-32.
#[allow(clippy::too_many_arguments)]
fn stream_zip_entry_to_writer<W: Write>(
    f: &mut File,
    file_len: u64,
    e: &ZipEntryMeta,
    max_bytes: u64,
    in_buf: &mut [u8],
    out_buf: &mut [u8],
    inflate_state: &mut miniz_oxide::inflate::stream::InflateState,
    stop: &dyn Fn() -> bool,
    sink: &mut W,
) -> Result<(u64, [u8; 32]), BundleError> {
    if e.local_offset.saturating_add(30) > file_len {
        return Err(BundleError::bad("A ZIP entry header is out of bounds."));
    }
    f.seek(SeekFrom::Start(e.local_offset))
        .map_err(|err| BundleError::io(format!("Could not read the uploaded bundle: {err}")))?;
    let mut lh = [0u8; 30];
    f.read_exact(&mut lh)
        .map_err(|err| BundleError::io(format!("Could not read the uploaded bundle: {err}")))?;
    if !lh.starts_with(b"PK\x03\x04") {
        return Err(BundleError::bad("A ZIP entry header is damaged."));
    }
    let local_method = le16(&lh, 8).unwrap_or(u16::MAX);
    if local_method != e.method {
        return Err(BundleError::bad("A ZIP entry header does not match the directory."));
    }
    let name_len = le16(&lh, 26).unwrap_or(0) as u64;
    let extra_len = le16(&lh, 28).unwrap_or(0) as u64;
    let data_start = e
        .local_offset
        .saturating_add(30)
        .saturating_add(name_len)
        .saturating_add(extra_len);
    let data_end = data_start.saturating_add(e.compressed_size);
    if data_end > file_len {
        return Err(BundleError::bad("A ZIP entry extends past the end of the archive."));
    }
    if e.compressed_size > MAX_UPLOAD_BYTES {
        return Err(BundleError::too_large("A file inside the bundle is too large."));
    }

    f.seek(SeekFrom::Start(data_start))
        .map_err(|err| BundleError::io(format!("Could not read the uploaded bundle: {err}")))?;

    let mut crc = crc32fast::Hasher::new();
    let mut sha = Sha256::new();
    let mut total_out: u64 = 0;

    match e.method {
        0 => {
            if e.compressed_size > max_bytes {
                return Err(BundleError::too_large("Unpacked bundle size exceeds the safety limit."));
            }
            let mut rem = e.compressed_size;
            while rem > 0 {
                if stop() {
                    return Err(BundleError::io("Restore stopped before applying any changes."));
                }
                let want = (rem as usize).min(in_buf.len());
                let n = f
                    .read(&mut in_buf[..want])
                    .map_err(|err| BundleError::io(format!("Could not read the uploaded bundle: {err}")))?;
                if n == 0 {
                    return Err(BundleError::bad("A file inside the bundle is truncated."));
                }
                rem -= n as u64;
                total_out = total_out.saturating_add(n as u64);
                if total_out > max_bytes {
                    return Err(BundleError::too_large("Unpacked bundle size exceeds the safety limit."));
                }
                let chunk = &in_buf[..n];
                crc.update(chunk);
                sha.update(chunk);
                sink.write_all(chunk)
                    .map_err(|err| BundleError::io(format!("Could not stage bundle entry: {err}")))?;
            }
        }
        8 => {
            use miniz_oxide::inflate::stream::inflate;
            use miniz_oxide::{DataFormat, MZFlush, MZStatus};

            inflate_state.reset(DataFormat::Raw);
            let mut remaining_in = e.compressed_size;
            let mut in_pos = 0usize;
            let mut in_len = 0usize;

            loop {
                if stop() {
                    return Err(BundleError::io("Restore stopped before applying any changes."));
                }
                if in_pos == in_len && remaining_in > 0 {
                    let want = (remaining_in as usize).min(in_buf.len());
                    let n = f
                        .read(&mut in_buf[..want])
                        .map_err(|err| BundleError::io(format!("Could not read the uploaded bundle: {err}")))?;
                    if n == 0 {
                        return Err(BundleError::bad("A compressed file in the bundle is truncated."));
                    }
                    in_pos = 0;
                    in_len = n;
                    remaining_in -= n as u64;
                }
                let res = inflate(inflate_state, &in_buf[in_pos..in_len], out_buf, MZFlush::None);
                in_pos += res.bytes_consumed;
                if res.bytes_written > 0 {
                    total_out = total_out
                        .checked_add(res.bytes_written as u64)
                        .ok_or_else(|| BundleError::too_large("Unpacked bundle size exceeds the safety limit."))?;
                    if total_out > max_bytes {
                        return Err(BundleError::too_large("Unpacked bundle size exceeds the safety limit."));
                    }
                    let chunk = &out_buf[..res.bytes_written];
                    crc.update(chunk);
                    sha.update(chunk);
                    sink.write_all(chunk)
                        .map_err(|err| BundleError::io(format!("Could not stage bundle entry: {err}")))?;
                }
                match res.status {
                    Ok(MZStatus::StreamEnd) => break,
                    Ok(MZStatus::Ok) => {
                        if res.bytes_consumed == 0 && res.bytes_written == 0 {
                            if remaining_in == 0 {
                                return Err(BundleError::bad("A compressed file in the bundle is damaged."));
                            }
                            let left = in_len - in_pos;
                            if left == in_buf.len() {
                                return Err(BundleError::bad("A compressed file in the bundle is damaged."));
                            }
                            in_buf.copy_within(in_pos..in_len, 0);
                            in_pos = 0;
                            in_len = left;
                            let want = (remaining_in as usize).min(in_buf.len() - in_len);
                            let n = f
                                .read(&mut in_buf[in_len..in_len + want])
                                .map_err(|err| BundleError::io(format!("Could not read the uploaded bundle: {err}")))?;
                            if n == 0 {
                                return Err(BundleError::bad("A compressed file in the bundle is truncated."));
                            }
                            in_len += n;
                            remaining_in -= n as u64;
                        }
                    }
                    Ok(MZStatus::NeedDict) | Err(_) => {
                        return Err(BundleError::bad("A compressed file in the bundle is damaged."));
                    }
                }
            }
        }
        _ => return Err(BundleError::bad("Unsupported ZIP compression method.")),
    }

    if total_out != e.uncompressed_size {
        return Err(BundleError::bad(
            "A file inside the bundle does not match its declared size.",
        ));
    }
    if crc.finalize() != e.crc32 {
        return Err(BundleError::bad(
            "A file inside the bundle failed its checksum.",
        ));
    }
    let _ = e.flags;
    let digest: [u8; 32] = sha.finalize().into();
    Ok((total_out, digest))
}

#[derive(Clone, Debug)]
struct StagedSave {
    rel: String,
    stage_name: String,
    size: u64,
    sha256: [u8; 32],
}

#[derive(Clone, Debug)]
struct StagedData {
    rel: String,
    stage_name: String,
    size: u64,
}

struct StagedBundle {
    saves: Vec<StagedSave>,
    data: Vec<StagedData>,
    /// The device it comes from kept its saves in a folder of their own. A bundle that doesn't say: it has such saves only then.
    own_saves: bool,
    /// What its `curator.json` had for `smart-shelves.json` ([`not_shelves`]).
    not_shelves: Option<Vec<serde_json::Map<String, Value>>>,
}

fn parse_and_stage_bundle(
    f: &mut File,
    file_len: u64,
    stage_fd: &DirFd,
    stop: &dyn Fn() -> bool,
) -> Result<StagedBundle, BundleError> {
    let entries = parse_zip_directory(f, file_len)?;

    // Pass 1: validate every path, symlink flag, duplicate, and declared size budget BEFORE inflating.
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut declared_total: u64 = 0;
    let mut has_manifest = false;

    for e in &entries {
        if stop() {
            return Err(BundleError::io("Restore stopped before applying any changes."));
        }
        if e.name.ends_with('/') {
            let trimmed = e.name.trim_end_matches('/');
            let ok_dir = trimmed == "saves"
                || trimmed == "data"
                || trimmed
                    .strip_prefix("saves/")
                    .is_some_and(|r| is_plain_rel_str(r, 9) && !is_state_or_backup_rel(r))
                || trimmed.strip_prefix("data/").is_some_and(|r| {
                    let parts: Vec<&str> = r.split('/').collect();
                    match parts.as_slice() {
                        [dir] => DATA_ALLOWLIST_DIRS.contains(dir),
                        ["game-settings", sys] => {
                            crate::migration::is_known_settings_system(sys)
                        }
                        _ => false,
                    }
                });
            if !ok_dir {
                return Err(BundleError::bad(format!(
                    "Refused path outside migration allowlist: {}",
                    e.name
                )));
            }
            continue;
        }
        if e.unix_mode == 0o040_000 {
            return Err(BundleError::bad("Malformed directory entry in bundle."));
        }
        // Two saves may differ in case alone (`place_saves` keeps them apart); no other file may.
        let name = if e.name.starts_with("saves/") { e.name.clone() } else { e.name.to_ascii_lowercase() };
        if !seen_names.insert(name) {
            return Err(BundleError::bad(format!(
                "Duplicate entry in bundle: {}",
                e.name
            )));
        }

        let limit = if e.name == "manifest.json" {
            has_manifest = true;
            MAX_MANIFEST_BYTES
        } else if let Some(rel) = e.name.strip_prefix("saves/") {
            if !is_allowed_save_rel(rel) {
                return Err(BundleError::bad(format!(
                    "Refused save path outside allowlist: {}",
                    e.name
                )));
            }
            MAX_SAVE_FILE_BYTES
        } else if let Some(rel) = e.name.strip_prefix("data/") {
            if !is_allowed_data_rel(rel) {
                return Err(BundleError::bad(format!(
                    "Refused data path outside allowlist: {}",
                    e.name
                )));
            }
            MAX_DATA_FILE_BYTES
        } else {
            return Err(BundleError::bad(format!(
                "Refused path outside migration allowlist: {}",
                e.name
            )));
        };

        if e.uncompressed_size > limit {
            return Err(BundleError::too_large(format!(
                "Entry {} exceeds the maximum allowed file size.",
                e.name
            )));
        }
        declared_total = declared_total
            .checked_add(e.uncompressed_size)
            .ok_or_else(|| BundleError::too_large("Unpacked bundle size exceeds the safety limit."))?;
        if declared_total > MAX_UNPACKED_BYTES {
            return Err(BundleError::too_large(
                "Unpacked bundle size exceeds the 256 MiB safety limit.",
            ));
        }
    }

    if !has_manifest {
        return Err(BundleError::bad(
            "This ZIP is not a pocket-ui migration bundle (manifest.json is missing).",
        ));
    }

    // Pass 2: stream-decompress every entry straight to disk inside `stage_fd`, enforcing actual
    // byte budgets, checksums, and typed data-file schemas before touching any live file.
    let mut actual_total: u64 = 0;
    let mut saves_out = Vec::new();
    let mut data_out = Vec::new();
    let mut shelves_out = None;
    let mut own_saves = true;
    let mut in_buf = vec![0u8; 64 * 1024];
    let mut out_buf = vec![0u8; 64 * 1024];
    let mut inflate_state =
        miniz_oxide::inflate::stream::InflateState::new_boxed(miniz_oxide::DataFormat::Raw);

    for (idx, e) in entries.iter().enumerate() {
        if e.name.ends_with('/') {
            continue;
        }
        if stop() {
            return Err(BundleError::io("Restore stopped before applying any changes."));
        }
        let remaining = MAX_UNPACKED_BYTES.saturating_sub(actual_total);
        let entry_cap = if e.name == "manifest.json" {
            MAX_MANIFEST_BYTES
        } else if e.name.starts_with("saves/") {
            MAX_SAVE_FILE_BYTES
        } else {
            MAX_DATA_FILE_BYTES
        };
        let max_bytes = remaining.min(entry_cap);

        if e.name == "manifest.json" {
            let mut manifest_buf = Vec::new();
            let (written, _) = stream_zip_entry_to_writer(
                f,
                file_len,
                e,
                max_bytes,
                &mut in_buf,
                &mut out_buf,
                &mut inflate_state,
                stop,
                &mut manifest_buf,
            )?;
            actual_total = actual_total.saturating_add(written);
            if actual_total > MAX_UNPACKED_BYTES {
                return Err(BundleError::too_large(
                    "Unpacked bundle size exceeds the 256 MiB safety limit.",
                ));
            }
            let val: Value = serde_json::from_slice(&manifest_buf)
                .map_err(|_| BundleError::bad("manifest.json is not valid JSON."))?;
            let ver = val.get("version").and_then(|v| v.as_u64()).unwrap_or(0);
            if ver != SCHEMA_VERSION as u64 {
                return Err(BundleError::bad(format!(
                    "Unsupported migration bundle version ({ver})."
                )));
            }
            own_saves = val.get("own_saves").and_then(Value::as_bool).unwrap_or(true);
        } else if let Some(rel) = e.name.strip_prefix("saves/") {
            let stage_name = format!("save-{idx}.bin");
            let (tmp, mut sf, _) = stage_fd
                .create_temp_file(".st-save", 0o600)
                .map_err(|err| BundleError::io(format!("Could not stage save file: {err}")))?;
            let res = stream_zip_entry_to_writer(
                f,
                file_len,
                e,
                max_bytes,
                &mut in_buf,
                &mut out_buf,
                &mut inflate_state,
                stop,
                &mut sf,
            );
            let (written, sha256) = match res {
                Ok(v) => v,
                Err(err) => {
                    drop(sf);
                    let _ = stage_fd.unlink_file(OsStr::new(&tmp));
                    return Err(err);
                }
            };
            sf.flush()
                .map_err(|err| BundleError::io(format!("Could not flush staged save: {err}")))?;
            drop(sf);
            stage_fd
                .rename_replace_within(OsStr::new(&tmp), OsStr::new(&stage_name))
                .map_err(|err| {
                    let _ = stage_fd.unlink_file(OsStr::new(&tmp));
                    BundleError::io(format!("Could not finalize staged save: {err}"))
                })?;

            actual_total = actual_total.saturating_add(written);
            if actual_total > MAX_UNPACKED_BYTES {
                return Err(BundleError::too_large(
                    "Unpacked bundle size exceeds the 256 MiB safety limit.",
                ));
            }
            saves_out.push(StagedSave {
                rel: rel.to_string(),
                stage_name,
                size: written,
                sha256,
            });
        } else if let Some(rel) = e.name.strip_prefix("data/") {
            let stage_name = format!("data-{idx}.bin");
            let (tmp, mut df, _) = stage_fd
                .create_temp_file(".st-data", 0o600)
                .map_err(|err| BundleError::io(format!("Could not stage data file: {err}")))?;
            let res = stream_zip_entry_to_writer(
                f,
                file_len,
                e,
                max_bytes,
                &mut in_buf,
                &mut out_buf,
                &mut inflate_state,
                stop,
                &mut df,
            );
            let (written, _) = match res {
                Ok(v) => v,
                Err(err) => {
                    drop(df);
                    let _ = stage_fd.unlink_file(OsStr::new(&tmp));
                    return Err(err);
                }
            };
            df.flush()
                .map_err(|err| BundleError::io(format!("Could not flush staged data file: {err}")))?;
            drop(df);
            stage_fd
                .rename_replace_within(OsStr::new(&tmp), OsStr::new(&stage_name))
                .map_err(|err| {
                    let _ = stage_fd.unlink_file(OsStr::new(&tmp));
                    BundleError::io(format!("Could not finalize staged data file: {err}"))
                })?;

            actual_total = actual_total.saturating_add(written);
            if actual_total > MAX_UNPACKED_BYTES {
                return Err(BundleError::too_large(
                    "Unpacked bundle size exceeds the 256 MiB safety limit.",
                ));
            }

            // Read only this single bounded data file (<= 4 MiB) for typed upfront validation, and keep on disk what may
            // stay of it; its buffer goes at once so memory stays bounded.
            let bytes = stage_fd
                .read_file_bounded(OsStr::new(&stage_name), MAX_DATA_FILE_BYTES)
                .map_err(|err| BundleError::io(format!("Could not validate staged data/{rel}: {err}")))?;
            if rel == play_log::FILE {
                // Whole first: only then is it read in one go. What it unpacks to is known before anything is written.
                play_log::check_whole(&bytes).and_then(|()| play_log::decode(&bytes).map(drop)).map_err(|why| BundleError::bad(format!("data/{rel} is invalid: {why}")))?;
            }
            let cleaned = clean_data_entry(rel, &bytes)?;
            if rel.eq_ignore_ascii_case(crate::curator::prefs::FILE) {
                shelves_out = not_shelves(&bytes)?;
            }
            if cleaned != bytes {
                restage(stage_fd, &stage_name, &cleaned)
                    .map_err(|err| BundleError::io(format!("Could not stage data/{rel}: {err}")))?;
            }
            let written = cleaned.len() as u64;

            data_out.push(StagedData {
                rel: rel.to_string(),
                stage_name,
                size: written,
            });
        }
    }

    Ok(StagedBundle {
        saves: saves_out,
        data: data_out,
        own_saves,
        not_shelves: shelves_out,
    })
}

/// Puts other contents in place of a staged file.
fn restage(stage_fd: &DirFd, name: &str, bytes: &[u8]) -> io::Result<()> {
    let (tmp, mut f, _) = stage_fd.create_temp_file(".st-data", 0o600)?;
    let done = f.write_all(bytes).and_then(|()| f.flush());
    drop(f);
    done.and_then(|()| stage_fd.rename_replace_within(OsStr::new(&tmp), OsStr::new(name)).map(|_| ())).inspect_err(|_| {
        let _ = stage_fd.unlink_file(OsStr::new(&tmp));
    })
}

// --- Grouping and atomic restore ----------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct BundleSaveFile {
    rel: String,
    dst_abs: PathBuf,
    dir_rel: PathBuf,
    file_name: String,
    backup_rel: String,
    stage_name: String,
    size: u64,
    sha256: [u8; 32],
}

enum SaveUnit {
    Single {
        file: BundleSaveFile,
        use_own_saves_root: bool,
        /// The clock of the same game, which the bundle doesn't have: one that is here belongs to the save being replaced.
        stale_rtc: Option<String>,
    },
    Pair {
        sram: BundleSaveFile,
        rtc: BundleSaveFile,
        stem: String,
        use_own_saves_root: bool,
    },
    /// A PSP save's slot folder: one save with everything in it.
    Slot {
        /// The `SAVEDATA` folder, below its root and in full, and what a backup calls it.
        parent_rel: PathBuf,
        parent_abs: PathBuf,
        parent_backup: String,
        name: String,
        /// Path in the slot, and the file.
        files: Vec<(PathBuf, BundleSaveFile)>,
        use_own_saves_root: bool,
    },
}

impl SaveUnit {
    fn use_own(&self) -> bool {
        match self {
            SaveUnit::Single { use_own_saves_root, .. } | SaveUnit::Pair { use_own_saves_root, .. } | SaveUnit::Slot { use_own_saves_root, .. } => *use_own_saves_root,
        }
    }

    fn files(&self) -> usize {
        match self {
            SaveUnit::Single { .. } => 1,
            SaveUnit::Pair { .. } => 2,
            SaveUnit::Slot { files, .. } => files.len(),
        }
    }

    /// The game whose lock covers it (`moments::outside`). None for a memory card of a whole console and for the PSP's saves.
    fn base(&self, roots: &Roots, storage: &Path) -> Option<PathBuf> {
        let file = match self {
            SaveUnit::Single { file, .. } => file,
            SaveUnit::Pair { sram, .. } => sram,
            SaveUnit::Slot { .. } => return None,
        };
        let saves = roots.saves.clone().filter(|_| self.use_own()).unwrap_or_else(|| storage.join("roms"));
        outside::base_of_save(&roots.states, &saves, &file.dst_abs)
    }

    /// What it is called in the log.
    fn label(&self) -> &str {
        match self {
            SaveUnit::Single { file, .. } => &file.rel,
            SaveUnit::Pair { sram, .. } => &sram.rel,
            SaveUnit::Slot { name, .. } => name,
        }
    }

    /// Whether a folder it goes to can't be written ([`on_read_only`]).
    fn on_read_only(&self) -> bool {
        match self {
            SaveUnit::Single { file, .. } => file.dst_abs.parent().is_some_and(on_read_only),
            SaveUnit::Pair { sram, .. } => sram.dst_abs.parent().is_some_and(on_read_only),
            SaveUnit::Slot { parent_abs, name, .. } => on_read_only(parent_abs) || on_read_only(&parent_abs.join(name)),
        }
    }
}

/// What lies in a unit's place.
#[derive(Debug, Default, PartialEq)]
struct Lies {
    /// Path, size and time of every file that makes way.
    replaced: Vec<(String, u64, u64)>,
    /// It is the very save that would come: this many files.
    same: Option<usize>,
}

impl Lies {
    fn back_up(&mut self, path: String, bytes: u64, modified: u64) {
        self.replaced.push((path, bytes, modified));
    }
}

/// `…/PSP/SAVEDATA/<slot>/<file>` as the folder the slots lie in, the slot and the path in it.
fn in_psp_slot(rel: &str) -> Option<(String, String, PathBuf)> {
    let parts: Vec<&str> = rel.split('/').collect();
    let i = parts.windows(2).position(|w| w[0].eq_ignore_ascii_case("PSP") && w[1].eq_ignore_ascii_case("SAVEDATA"))?;
    (parts.len() >= i + 4).then(|| (parts[..i + 2].join("/"), parts[i + 2].to_string(), PathBuf::from(parts[i + 3..].join("/"))))
}

fn is_pairable_sram_ext(ext: &str) -> bool {
    matches!(ext, "srm" | "sav")
}

/// Folder for a save whose place another save of the same game takes: kept, and out of the game's way.
const BESIDE_DIR: &str = "other-saves";

/// The folders below the ROMs folder that hold a game of this system (as the shelf or the folder is named) and file name.
type GameFolders = std::collections::HashMap<(String, String), std::collections::BTreeSet<String>>;

fn game_folders(roms: &Path, systems: &[crate::library::System]) -> GameFolders {
    let mut out = GameFolders::new();
    for system in systems {
        for game in &system.games {
            let Some((dir, stem)) = game.path.strip_prefix(roms).ok().and_then(|rel| Some((rel.parent()?.to_str()?, rel.file_stem()?.to_str()?))) else { continue };
            let folder = dir.split('/').next().unwrap_or("");
            for name in [folder, &system.name] {
                out.entry((name.to_ascii_lowercase(), stem.to_ascii_lowercase())).or_default().insert(dir.to_string());
            }
        }
    }
    out
}

/// The systems of this device: what a game of each is started as, and the name of its games folder.
type SystemsHere = Vec<(String, String)>;

/// The folder below the saves folder that a game's save is looked for in: pocket-core goes by the system's name, whatever the
/// folder of the games is called (`Game Boy Advance (GBA)`, `GBA`).
fn own_system_folder(folder: &str, here: &SystemsHere) -> String {
    let named = |name: &str| here.iter().find(|(id, _)| id.eq_ignore_ascii_case(name)).map(|(id, _)| id.clone());
    let low = folder.to_ascii_lowercase();
    if let Some(id) = named(folder).or_else(|| here.iter().find(|(_, f)| f.eq_ignore_ascii_case(folder)).map(|(id, _)| id.clone())) {
        return id;
    }
    let ids = crate::layouts::system_ids(folder);
    match ids.iter().find_map(|id| named(id)) {
        Some(id) => id,
        None if ids.is_empty() || crate::migration::is_system_id(&low) => low,
        None => ids[0].to_string(),
    }
}

/// Where each save goes on this device: in its saves folder (true) or below storage, and the path there; None: it is there
/// once already. Devices differ in where a game looks for its save: beside the game (`roms/gba/RPG/Game.srm`), or in a saves
/// folder without the folders between (`saves/gba/Game.srm`, `POCKET_CORE_SAVE_DIR`), and the PSP's memory stick is
/// `roms/psp` or `saves/psp`. What belongs to one save (SRAM and clock, all of a PSP slot) moves together. When two saves of
/// the bundle meet at one place, the one the old device played with (`from_own`) gets it; the other goes to [`BESIDE_DIR`].
/// Two whose names differ in case alone meet as well: most cards can't hold both.
fn place_saves(own_here: bool, from_own: bool, games: &GameFolders, here: &SystemsHere, saves: &[StagedSave]) -> Vec<Option<(bool, String)>> {
    struct Group<'a> {
        own: bool,
        system: &'a str,
        folders: &'a str,
        /// The save in its folder, for telling two of them apart.
        unit: String,
        beside: bool,
        /// The files: index into `saves` and path in the folder.
        files: Vec<(usize, String)>,
        /// The unit as the bundle spells it, folders included.
        spelled: String,
    }
    let mut out: Vec<Option<(bool, String)>> = saves
        .iter()
        .map(|s| match s.rel.strip_prefix("saves/") {
            Some(inner) if own_here => Some((true, inner.to_string())),
            _ => Some((false, s.rel.clone())),
        })
        .collect();
    // A save without a system has a fixed place; a second one there is kept beside.
    let mut fixed: HashSet<String> = HashSet::new();
    // Each file with its path in the folder and its unit as the bundle spells it.
    type Spelled<'a> = (usize, String, String, crate::backup_saves::GameSave<'a>);
    let mut units: BTreeMap<(bool, String, String, String), Vec<Spelled>> = BTreeMap::new();
    for (i, save) in saves.iter().enumerate() {
        let Some(g) = crate::backup_saves::game_save(&save.rel) else {
            let Some((own, place)) = out[i].take() else { continue };
            let split = place.match_indices('/').nth(usize::from(!own)).map_or(0, |(at, _)| at + 1);
            let mut free = place.clone();
            let mut n = 1;
            while !fixed.insert(free.to_ascii_lowercase()) {
                let number = if n > 1 { format!("{n}/") } else { String::new() };
                free = format!("{}{BESIDE_DIR}/{number}{}", &place[..split], &place[split..]);
                n += 1;
            }
            out[i] = Some((own, free));
            continue;
        };
        let (unit, file) = match g.psp_slot {
            Some(slot) => (format!("PSP/SAVEDATA/{slot}"), format!("PSP/SAVEDATA/{slot}/{}", g.file)),
            None => (g.file.rsplit_once('.').map_or(g.file, |(stem, _)| stem).to_string(), g.file.to_string()),
        };
        let spelled = format!("{}/{}/{unit}", g.system, g.folders);
        let key = (g.own, g.system.to_ascii_lowercase(), g.folders.to_ascii_lowercase(), unit.to_ascii_lowercase());
        units.entry(key).or_default().push((i, file, spelled, g));
    }
    let mut groups: Vec<Group> = Vec::new();
    for ((.., unit), files) in units {
        // One save however its files are spelled, unless two of them are the same but for the case, or two slot folders are:
        // then each spelling is a save of its own.
        let mut names = HashSet::new();
        let clash = !files.iter().all(|(_, file, ..)| names.insert(file.to_ascii_lowercase()))
            || files.iter().any(|(_, _, spelled, g)| g.psp_slot.is_some() && *spelled != files[0].2);
        let first = groups.len();
        // The clocks last: one goes to the save spelled as it is, else to the only save without a clock.
        let is_clock = |file: &str| file.to_ascii_lowercase().ends_with(".rtc");
        let wants_clock = |h: &Group| {
            h.files.iter().any(|(_, f)| f.rsplit_once('.').is_some_and(|(_, ext)| is_pairable_sram_ext(&ext.to_ascii_lowercase()))) && !h.files.iter().any(|(_, f)| is_clock(f))
        };
        let (clocks, mut files): (Vec<Spelled>, Vec<Spelled>) = files.into_iter().partition(|(_, file, _, g)| g.psp_slot.is_none() && is_clock(file));
        let (exact, loose): (Vec<Spelled>, Vec<Spelled>) = clocks.into_iter().partition(|(_, _, spelled, _)| files.iter().any(|(_, _, s, _)| s == spelled));
        files.extend(exact.into_iter().chain(loose));
        for (i, file, spelled, g) in files {
            let holds = |h: &Group| h.files.iter().any(|(_, f)| f.eq_ignore_ascii_case(&file));
            let mut to = groups[first..].iter().position(|h| !clash || h.spelled == spelled && !holds(h));
            if to.is_none() && g.psp_slot.is_none() && is_clock(&file) {
                let mut without = groups[first..].iter().enumerate().filter(|(_, h)| wants_clock(h)).map(|(at, _)| at);
                to = without.next().filter(|_| without.next().is_none());
            }
            match to.map(|at| &mut groups[first + at]) {
                Some(h) => h.files.push((i, file)),
                None => {
                    let beside = g.folders.split('/').next() == Some(BESIDE_DIR);
                    groups.push(Group { own: g.own, system: g.system, folders: g.folders, unit: unit.clone(), beside, files: vec![(i, file)], spelled });
                }
            }
        }
    }
    // The saves the old device used first, and of two in different folders the one nearer to the system's.
    // Then the one whose folder is called as the system is here.
    let folder_here = |g: &Group| if own_here { own_system_folder(g.system, here) } else { g.system.to_ascii_lowercase() };
    groups.sort_by_key(|g| {
        (g.beside, g.own != from_own, g.folders.split('/').filter(|p| !p.is_empty()).count(), !g.system.eq_ignore_ascii_case(&folder_here(g)))
    });

    let join = |parts: &[&str]| parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join("/");
    // Place and save -> the files there.
    let mut taken: std::collections::HashMap<(String, String), Vec<(usize, String)>> = std::collections::HashMap::new();
    for g in groups {
        let base = if own_here { "" } else { "roms" };
        let system = folder_here(&g);
        let psp = g.unit.starts_with("psp/savedata/");
        let home = if g.own == own_here {
            // Also from a saves folder that names a system as its games folder is called.
            join(&[base, if own_here { &system } else { g.system }, g.folders])
        } else if g.beside {
            join(&[base, if own_here { &system } else { g.system }, g.folders])
        } else if system == "ports" {
            // A port names its own folders and files: they stay together.
            join(&[base, &system, g.folders])
        } else if own_here || psp {
            join(&[base, &system])
        } else {
            // A patched game's save carries the patch's key (`softpatch::save_stem`).
            let stem = g.unit.rsplit_once(".patch-").filter(|(_, key)| key.len() == 8).map_or(g.unit.as_str(), |(stem, _)| stem);
            match games.get(&(system.clone(), stem.to_string())) {
                Some(dirs) if dirs.len() == 1 => join(&[base, dirs.iter().next().map_or("", String::as_str)]),
                _ => join(&[base, &system]),
            }
        };
        let mut dir = home;
        let mut n = 1;
        loop {
            let place = (dir.to_ascii_lowercase(), g.unit.clone());
            let Some(there) = taken.get(&place) else {
                for (i, file) in &g.files {
                    out[*i] = Some((own_here, join(&[&dir, file])));
                }
                taken.insert(place, g.files);
                break;
            };
            let same = |(i, file): &(usize, String)| {
                there.iter().any(|(j, f)| f.eq_ignore_ascii_case(file) && (saves[*i].size, saves[*i].sha256) == (saves[*j].size, saves[*j].sha256))
            };
            if g.files.iter().all(same) {
                for (i, _) in &g.files {
                    out[*i] = None;
                }
                break;
            }
            let folders = g.folders.strip_prefix(BESIDE_DIR).unwrap_or(g.folders).trim_start_matches('/');
            let number = if n > 1 { n.to_string() } else { String::new() };
            dir = join(&[base, &system, BESIDE_DIR, &number, folders]);
            n += 1;
        }
    }
    out
}

fn group_save_units(
    roots: &Roots,
    storage: &Path,
    from_own: bool,
    games: &GameFolders,
    here: &SystemsHere,
    saves_raw: Vec<StagedSave>,
) -> (Vec<SaveUnit>, usize) {
    // Group files in the same directory with the same stem to detect SRAM+RTC pairs.
    let mut singles: Vec<SaveUnit> = Vec::new();
    let mut pair_buckets: BTreeMap<
        (bool, PathBuf, String),
        (Option<BundleSaveFile>, Option<BundleSaveFile>, Vec<BundleSaveFile>),
    > = BTreeMap::new();
    let mut slots: BTreeMap<(bool, String, String), SaveUnit> = BTreeMap::new();
    let mut skipped = 0usize;

    // `storage` is resolved; the saves folder has to be too, for a backup to find its files below it.
    let own_root = roots.saves.as_ref().map(|own| own.canonicalize().unwrap_or_else(|_| own.clone()));
    let places = place_saves(own_root.is_some(), from_own, games, here, &saves_raw);

    for (staged, place) in saves_raw.into_iter().zip(places) {
        let rel = staged.rel;
        let Some((use_own, inner_rel)) = place else {
            skipped += 1;
            continue;
        };
        let root_base = own_root.as_deref().filter(|_| use_own).unwrap_or(storage);
        let inner_rel = inner_rel.as_str();
        let p = Path::new(inner_rel);
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
            skipped += 1;
            continue;
        };
        let dir_rel = p.parent().map(Path::to_path_buf).unwrap_or_default();
        let dst_abs = root_base.join(p);
        let backup_rel = dst_abs
            .strip_prefix(storage)
            .map(|r| r.to_string_lossy().into_owned())
            .unwrap_or_else(|_| format!("saves/{inner_rel}"));
        let item = BundleSaveFile {
            rel: rel.clone(),
            dst_abs,
            dir_rel: dir_rel.clone(),
            file_name: fname.to_string(),
            backup_rel,
            stage_name: staged.stage_name,
            size: staged.size,
            sha256: staged.sha256,
        };

        if let Some((parent, slot, inner)) = in_psp_slot(inner_rel) {
            let parent_abs = root_base.join(&parent);
            let parent_backup = parent_abs.strip_prefix(storage).map_or_else(|_| format!("saves/{parent}"), |r| r.to_string_lossy().into_owned());
            let unit = slots.entry((use_own, parent.to_ascii_lowercase(), slot.to_ascii_lowercase())).or_insert_with(|| SaveUnit::Slot {
                parent_rel: PathBuf::from(&parent),
                parent_abs,
                parent_backup,
                name: slot,
                files: Vec::new(),
                use_own_saves_root: use_own,
            });
            if let SaveUnit::Slot { files, .. } = unit {
                files.push((inner, item));
            }
            continue;
        }

        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let stem = p
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();

        if !stem.is_empty() && (is_pairable_sram_ext(&ext) || ext == "rtc") {
            let key = (use_own, dir_rel, stem.to_ascii_lowercase());
            let entry = pair_buckets.entry(key).or_insert((None, None, Vec::new()));
            if ext == "rtc" {
                if entry.1.is_none() {
                    entry.1 = Some(item);
                } else {
                    entry.2.push(item);
                }
            } else if entry.0.is_none() {
                entry.0 = Some(item);
            } else {
                entry.2.push(item);
            }
        } else {
            singles.push(SaveUnit::Single {
                file: item,
                stale_rtc: None,
                use_own_saves_root: use_own,
            });
        }
    }

    let mut units = Vec::new();
    for ((use_own, _, _), (sram_opt, rtc_opt, extras)) in pair_buckets {
        match (sram_opt, rtc_opt) {
            (Some(sram), Some(mut rtc)) => {
                let stem = Path::new(&sram.file_name)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("save")
                    .to_string();
                // Match the SRAM's exact stem case so case-sensitive filesystems find `<stem>.rtc`.
                let rtc_name = format!("{stem}.rtc");
                if rtc.file_name != rtc_name {
                    rtc.file_name = rtc_name.clone();
                    rtc.backup_rel = rtc
                        .backup_rel
                        .rsplit_once('/')
                        .map_or_else(|| rtc_name.clone(), |(dir, _)| format!("{dir}/{rtc_name}"));
                }
                units.push(SaveUnit::Pair {
                    sram,
                    rtc,
                    stem,
                    use_own_saves_root: use_own,
                });
            }
            (Some(sram), None) => {
                let stem = Path::new(&sram.file_name).file_stem().and_then(|s| s.to_str()).map(str::to_string);
                units.push(SaveUnit::Single {
                    stale_rtc: stem.map(|stem| format!("{stem}.rtc")),
                    file: sram,
                    use_own_saves_root: use_own,
                });
            }
            // A clock without its save is no save, and beside the save that is here it would be another one's clock.
            (None, Some(_)) => skipped += 1,
            (None, None) => {}
        }
        for ex in extras {
            units.push(SaveUnit::Single {
                file: ex,
                stale_rtc: None,
                use_own_saves_root: use_own,
            });
        }
    }
    units.extend(singles);
    units.extend(slots.into_values());
    (units, skipped)
}

/// A PSP slot that is here already.
struct OldSlot {
    /// Its folder as it is spelled here.
    name: String,
    /// The save's files: path in the slot, size and time.
    saves: Vec<(PathBuf, u64, u64)>,
    /// What else lies in it (a note, a log): no save, so no backup takes it.
    others: Vec<PathBuf>,
}

fn inspect_slot(savedata: &DirFd, name: &str) -> Result<Option<OldSlot>, BundleError> {
    fn walk(dir: &DirFd, rel: &Path, depth: usize, out: &mut OldSlot) -> Result<(), BundleError> {
        let failed = |e: io::Error| BundleError::io(format!("Could not read the PSP save {}: {e}", rel.display()));
        for e in dir.read_all_entries().map_err(failed)? {
            let path = rel.join(&e.name);
            match e.kind {
                EntryKind::Dir if depth < 10 => walk(&dir.open_subdir(&e.name).map_err(failed)?, &path, depth + 1, out)?,
                EntryKind::File if e.name.to_str().is_some_and(crate::backup_saves::is_allowed_psp_save_filename) => {
                    let (f, id) = dir.open_file_read(&e.name).map_err(failed)?;
                    out.saves.push((path, id.size, f.metadata().ok().map_or(0, |m| seconds(&m))));
                }
                EntryKind::File => out.others.push(path),
                _ => return Err(BundleError::bad(format!("The PSP save {} holds more than plain files.", path.display()))),
            }
        }
        Ok(())
    }
    let Some(entry) = savedata.find_entry_ci(OsStr::new(name)).map_err(|e| BundleError::io(format!("Could not inspect save folder: {e}")))? else {
        return Ok(None);
    };
    let (EntryKind::Dir, Some(here)) = (entry.kind, entry.name.to_str()) else {
        return Err(BundleError::bad(format!("Target {name} is not a folder.")));
    };
    let mut old = OldSlot { name: here.to_string(), saves: Vec::new(), others: Vec::new() };
    let dir = savedata.open_subdir(&entry.name).map_err(|e| BundleError::bad(format!("Target folder is invalid or unsafe: {e}")))?;
    walk(&dir, Path::new(""), 0, &mut old)?;
    Ok(Some(old))
}

/// Whether the slot here holds the very files of the bundle's, and no other save file.
fn same_slot(savedata: &DirFd, old: &OldSlot, files: &[(PathBuf, BundleSaveFile)]) -> Result<bool, BundleError> {
    if old.saves.len() != files.len() || files.iter().any(|(rel, f)| !old.saves.iter().any(|(o, size, _)| o == rel && *size == f.size)) {
        return Ok(false);
    }
    let slot = savedata.open_subdir(OsStr::new(&old.name)).map_err(|e| BundleError::io(format!("Could not open folder: {e}")))?;
    for (rel, f) in files {
        let Some(dir) = open_existing_dir(&slot, rel.parent().unwrap_or(Path::new("")))? else { return Ok(false) };
        if !inspect_existing_save_in_dir(&dir, &f.file_name, f.size, &f.sha256)?.is_some_and(|(_, _, _, same)| same) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Puts the bundle's slot in place of the one here, whole: made complete and synced beside it first, only then does the old
/// one move out of the way. What was in the old one and is no save file moves along.
fn restore_slot(stage: &Path, savedata: &DirFd, created: &[DirFd], name: &str, files: &[(PathBuf, BundleSaveFile)]) -> Result<(), BundleError> {
    let failed = |e: io::Error| BundleError::write(format!("Could not restore the PSP save {name}"), &e);
    let old = inspect_slot(savedata, name)?;
    let tree = stage.join(format!("slot-{}", STAGE_SEQ.fetch_add(1, Ordering::Relaxed)));
    let mut whole: Vec<(PathBuf, u64)> = Vec::new();
    let place = |rel: &Path| -> io::Result<PathBuf> {
        let at = tree.join(rel);
        fs::create_dir_all(at.parent().unwrap_or(&tree))?;
        Ok(at)
    };
    for (rel, f) in files {
        fs::rename(stage.join(&f.stage_name), place(rel).map_err(failed)?).map_err(failed)?;
        whole.push((rel.clone(), f.size));
    }
    if let Some(old) = &old {
        let dir = savedata.open_subdir(OsStr::new(&old.name)).map_err(failed)?;
        for rel in &old.others {
            let (mut from, _) = dir.open_rel_file_read(rel).map_err(failed)?;
            let mut to = fs::OpenOptions::new().write(true).create_new(true).open(place(rel).map_err(failed)?).map_err(failed)?;
            whole.push((rel.clone(), io::copy(&mut from, &mut to).map_err(failed)?));
        }
    }
    let tree_fd = DirFd::open_root_no_follow(&tree).map_err(failed)?;
    let next = format!(".pocket-bundle-next-{}-{}", std::process::id(), STAGE_SEQ.fetch_add(1, Ordering::Relaxed));
    let not_kept = || BundleError::io(format!("Could not restore the PSP save {name}."));
    let ready = match copy_psp_savedir_in_dir(&tree_fd, savedata, created, OsStr::new(&next), &whole, ".pocket-bundle-psp") {
        PspDirCopyOutcome::Copied { files } if files.iter().all(|(_, f)| f.durable) => Ok(()),
        PspDirCopyOutcome::Failed(e) => Err(failed(e)),
        PspDirCopyOutcome::Copied { .. } | PspDirCopyOutcome::AlreadyPresent => Err(not_kept()),
    };
    let done = ready.and_then(|()| {
        let mut guard = MovedAsideGuard::new(savedata);
        if let Some(old) = &old {
            guard.move_dir_aside(&old.name, "slot")?;
        }
        match savedata.rename_no_replace_within(OsStr::new(&next), OsStr::new(name)).map_err(failed)? {
            PublishNoReplace::Published => guard.placed.push(name.to_string()),
            _ => return Err(not_kept()),
        }
        // Not surely on the card: the old one comes back.
        sync_dirs_checked(savedata, created).map_err(failed)?;
        guard.commit();
        Ok(())
    });
    if done.is_err() {
        let _ = savedata.remove_tree_entry(OsStr::new(&next));
    }
    done
}

/// Inspects an existing save file without loading it whole into RAM: returns `(actual_name, size, mtime, matches_staged)`.
fn inspect_existing_save_in_dir(
    dir: &DirFd,
    name: &str,
    staged_size: u64,
    staged_sha256: &[u8; 32],
) -> Result<Option<(String, u64, u64, bool)>, BundleError> {
    let Some(entry) = dir
        .find_entry_ci(OsStr::new(name))
        .map_err(|e| BundleError::io(format!("Could not inspect save folder: {e}")))?
    else {
        return Ok(None);
    };
    if entry.kind != EntryKind::File {
        return Err(BundleError::bad(format!(
            "Target {name} is not a regular file."
        )));
    }
    let actual_name = entry.name.to_string_lossy().into_owned();
    let (mut f, id) = dir
        .open_file_read(&entry.name)
        .map_err(|e| BundleError::io(format!("Could not read existing {name}: {e}")))?;
    if id.size > MAX_SAVE_FILE_BYTES {
        return Err(BundleError::io(format!(
            "Existing {name} is unexpectedly large."
        )));
    }
    let mtime = f.metadata().ok().map_or(0, |m| seconds(&m));
    if id.size != staged_size {
        return Ok(Some((actual_name, id.size, mtime, false)));
    }
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| BundleError::io(format!("Could not read existing {name}: {e}")))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest: [u8; 32] = hasher.finalize().into();
    Ok(Some((actual_name, id.size, mtime, &digest == staged_sha256)))
}

fn open_existing_dir(root: &DirFd, rel: &Path) -> Result<Option<DirFd>, BundleError> {
    if rel.as_os_str().is_empty() {
        return root
            .try_clone()
            .map(Some)
            .map_err(|e| BundleError::io(format!("Could not open folder: {e}")));
    }
    match root.open_rel_dir(rel) {
        Ok(d) => Ok(Some(d)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(BundleError::bad(format!(
            "Target folder is invalid or unsafe: {e}"
        ))),
    }
}

/// Whether an error says that the place can't be written: a read-only file system, or a folder this user may not write.
fn is_unwritable(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::EROFS | libc::EACCES | libc::EPERM))
}

/// Whether a file can't be put into `dir`, or into the nearest folder above it that is there, because it can't be written
/// ([`is_unwritable`]): dArkOS shows the games and most of `bios` read-only. Any other trouble shows when the file is written.
fn on_read_only(dir: &Path) -> bool {
    #[cfg(test)]
    if tests::READ_ONLY.lock().unwrap().iter().any(|d| dir.starts_with(d)) {
        return true;
    }
    let Some(there) = dir.ancestors().find(|d| d.is_dir()) else { return false };
    let Ok(path) = std::ffi::CString::new(there.as_os_str().as_encoded_bytes()) else { return false };
    // SAFETY: the path is a valid C string that lives through the call.
    unsafe { libc::access(path.as_ptr(), libc::R_OK | libc::W_OK | libc::X_OK) == -1 && is_unwritable(&io::Error::last_os_error()) }
}

fn save_history_root(roots: &Roots) -> PathBuf {
    roots
        .saves
        .as_deref()
        .unwrap_or(&roots.roms)
        .join("backup")
        .join(crate::save_history::DIR_NAME)
}

struct TempDirGuard(PathBuf);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct TempFileGuard(PathBuf);
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn make_uploads_dir(roots: &Roots) -> Result<PathBuf, BundleError> {
    let dir = &roots.uploads;
    if fs::symlink_metadata(dir).is_err() {
        fs::create_dir_all(dir)
            .map_err(|e| BundleError::io(format!("Could not create uploads folder: {e}")))?;
    }
    let meta = fs::symlink_metadata(dir)
        .map_err(|e| BundleError::io(format!("Could not access uploads folder: {e}")))?;
    if !meta.is_dir() {
        return Err(BundleError::io("Uploads folder is not a regular directory."));
    }
    dir.canonicalize()
        .map_err(|e| BundleError::io(format!("Could not resolve uploads folder: {e}")))
}

fn move_existing_aside(
    dst_dir: &DirFd,
    target_name: &str,
    kind: EntryKind,
    tag: &str,
) -> Result<Option<(String, String)>, BundleError> {
    let Some(entry) = dst_dir
        .find_entry_ci(OsStr::new(target_name))
        .map_err(|e| BundleError::io(format!("Could not inspect destination folder: {e}")))?
    else {
        return Ok(None);
    };
    if entry.kind != kind {
        return Err(BundleError::bad(format!(
            "Target {target_name} is not a regular {}.",
            if kind == EntryKind::Dir { "folder" } else { "file" }
        )));
    }
    #[cfg(test)]
    if FAIL_MOVE_ASIDE_TAG.with(|t| t.borrow().as_deref() == Some(tag)) {
        let e = io::Error::from_raw_os_error(FAIL_MOVE_ASIDE_ERRNO.get());
        return Err(BundleError::write(format!("Injected failure moving existing {target_name} aside"), &e));
    }
    let actual_name = entry
        .name
        .to_str()
        .ok_or_else(|| BundleError::io("Non-UTF-8 destination filename."))?
        .to_string();
    let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".pocket-bundle-prev-{}-{seq}-{tag}", std::process::id());
    dst_dir
        .rename_replace_within(OsStr::new(&actual_name), OsStr::new(&tmp_name))
        .map_err(|e| BundleError::write(format!("Could not stage existing save {actual_name}"), &e))?;
    Ok(Some((actual_name, tmp_name)))
}

/// Transactional RAII guard covering both old files of a save pair (or single save): if moving the
/// second file aside or any subsequent publish step fails, Drop restores every moved file back to
/// its original name and syncs the directory.
struct MovedAsideGuard<'a> {
    dst_dir: &'a DirFd,
    moved: Vec<(String, String)>,
    /// What was put in their place: it goes before they come back, so old and new never lie side by side.
    placed: Vec<String>,
    committed: bool,
}

impl<'a> MovedAsideGuard<'a> {
    fn new(dst_dir: &'a DirFd) -> Self {
        Self {
            dst_dir,
            moved: Vec::new(),
            placed: Vec::new(),
            committed: false,
        }
    }

    fn move_aside(&mut self, target_name: &str, tag: &str) -> Result<(), BundleError> {
        self.moved.extend(move_existing_aside(self.dst_dir, target_name, EntryKind::File, tag)?);
        Ok(())
    }

    fn move_dir_aside(&mut self, target_name: &str, tag: &str) -> Result<(), BundleError> {
        self.moved.extend(move_existing_aside(self.dst_dir, target_name, EntryKind::Dir, tag)?);
        Ok(())
    }

    fn commit(mut self) {
        self.committed = true;
        for (_, tmp) in &self.moved {
            let _ = self.dst_dir.remove_tree_entry(OsStr::new(tmp));
        }
        if !self.moved.is_empty() {
            let _ = self.dst_dir.sync_checked();
        }
    }
}

impl Drop for MovedAsideGuard<'_> {
    fn drop(&mut self) {
        if !self.committed && !(self.moved.is_empty() && self.placed.is_empty()) {
            for name in &self.placed {
                let _ = self.dst_dir.remove_tree_entry(OsStr::new(name));
            }
            for (orig, tmp) in self.moved.iter().rev() {
                let _ = self
                    .dst_dir
                    .rename_replace_within(OsStr::new(tmp), OsStr::new(orig));
            }
            let _ = self.dst_dir.sync_checked();
        }
    }
}

/// Tracks every data file replaced or created in Step 3 so a mid-batch failure rolls back all
/// earlier data changes atomically.
struct DataRollbackEntry {
    dst_dir: DirFd,
    fname: String,
    rollback_tmp: Option<String>,
}

struct DataRollbackGuard {
    entries: Vec<DataRollbackEntry>,
    committed: bool,
}

impl DataRollbackGuard {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            committed: false,
        }
    }

    fn record(&mut self, dst_dir: DirFd, fname: String, rollback_tmp: Option<String>) {
        self.entries.push(DataRollbackEntry {
            dst_dir,
            fname,
            rollback_tmp,
        });
    }

    fn commit(mut self) {
        self.committed = true;
        for entry in &self.entries {
            if let Some(tmp) = &entry.rollback_tmp {
                let _ = entry.dst_dir.unlink_file(OsStr::new(tmp));
                let _ = entry.dst_dir.sync_checked();
            }
        }
    }
}

impl Drop for DataRollbackGuard {
    fn drop(&mut self) {
        if !self.committed {
            for entry in self.entries.iter().rev() {
                match &entry.rollback_tmp {
                    Some(tmp) => {
                        let _ = entry
                            .dst_dir
                            .rename_replace_within(OsStr::new(tmp), OsStr::new(&entry.fname));
                    }
                    None => {
                        let _ = entry.dst_dir.unlink_file(OsStr::new(&entry.fname));
                    }
                }
                let _ = entry.dst_dir.sync_checked();
            }
        }
    }
}

/// Whether the `.bak` of `fname` is one pocket-ui reads. One the card gives no answer about may be, and so may one that is larger
/// than what is read here: the app itself has no such limit.
fn has_good_copy(dst_dir: &DirFd, fname: &str) -> bool {
    match dst_dir.find_entry_ci(OsStr::new(&format!("{fname}.bak"))) {
        Ok(Some(entry)) if entry.kind == EntryKind::File => {
            let read = dst_dir.open_file_read(&entry.name).and_then(|(f, _)| {
                let mut bytes = Vec::new();
                f.take(MAX_DATA_FILE_BYTES + 1).read_to_end(&mut bytes).map(|_| bytes)
            });
            read.map_or(true, |bytes| bytes.len() as u64 > MAX_DATA_FILE_BYTES || crate::backup::readable(fname, &bytes))
        }
        Ok(_) => false,
        Err(_) => true,
    }
}

/// The first free name to keep a damaged `fname` under, as `fsutil::keep_damaged` names them.
fn free_damaged_name(dst_dir: &DirFd, fname: &str) -> Result<String, BundleError> {
    for n in 1..=99 {
        let name = if n == 1 { format!("{fname}.damaged") } else { format!("{fname}.damaged-{n}") };
        match dst_dir.find_entry_ci(OsStr::new(&name)) {
            Ok(None) => return Ok(name),
            Ok(Some(_)) => {}
            Err(e) => return Err(BundleError::io(format!("Could not inspect data folder: {e}"))),
        }
    }
    Err(BundleError::io(format!("Could not keep the damaged {fname}: too many are kept already.")))
}

fn write_atomic_data_in_dir(
    dst_dir: &DirFd,
    created: &[DirFd],
    fname: &str,
    bytes: &[u8],
    rollback: &mut DataRollbackGuard,
) -> Result<bool, BundleError> {
    // Check existing target without following symlinks.
    let existing = match dst_dir.find_entry_ci(OsStr::new(fname)) {
        Ok(Some(entry)) => {
            if entry.kind != EntryKind::File {
                return Err(BundleError::bad(format!(
                    "Target data file {fname} is not a regular file."
                )));
            }
            let (mut f, id) = dst_dir
                .open_file_read(&entry.name)
                .map_err(|e| BundleError::io(format!("Could not read existing {fname}: {e}")))?;
            if id.size > MAX_DATA_FILE_BYTES {
                return Err(BundleError::too_large(format!(
                    "Existing data file {fname} exceeds the 4 MiB safety limit and cannot be backed up safely."
                )));
            }
            let mut cur = Vec::with_capacity(id.size as usize);
            f.read_to_end(&mut cur)
                .map_err(|e| BundleError::io(format!("Could not read existing {fname}: {e}")))?;
            if cur == bytes {
                return Ok(false);
            }
            Some(cur)
        }
        Ok(None) => None,
        Err(e) => return Err(BundleError::io(format!("Could not inspect data folder: {e}"))),
    };

    // Pre-clone the rollback directory handle BEFORE modifying anything on disk so no failure
    // after `rename_replace_within` can ever skip rollback registration.
    let dir_clone = dst_dir
        .try_clone()
        .map_err(|e| BundleError::io(format!("Could not prepare rollback handle: {e}")))?;

    // Write both `.bak` (durable user backup) and a private rollback snapshot atomically before replacing.
    let mut rollback_tmp_name: Option<String> = None;
    if let Some(prev) = existing {
        // A damaged file is no last good copy: while there is one, that stays, and the damaged one goes beside it.
        let bak_name = if !crate::backup::readable(fname, &prev) && has_good_copy(dst_dir, fname) {
            free_damaged_name(dst_dir, fname)?
        } else {
            format!("{fname}.bak")
        };
        let (bak_tmp, mut bf, _) = dst_dir
            .create_temp_file(".pocket-bundle-bak", 0o644)
            .map_err(|e| BundleError::io(format!("Could not back up {fname}: {e}")))?;
        let bak_ok = (|| -> io::Result<()> {
            bf.write_all(&prev)?;
            bf.sync_all()?;
            drop(bf);
            dst_dir.rename_replace_within(OsStr::new(&bak_tmp), OsStr::new(&bak_name))
        })();
        if let Err(e) = bak_ok {
            let _ = dst_dir.unlink_file(OsStr::new(&bak_tmp));
            return Err(BundleError::io(format!("Could not back up {fname}: {e}")));
        }

        let (rb_tmp, mut rf, _) = dst_dir
            .create_temp_file(".pocket-bundle-rb", 0o600)
            .map_err(|e| BundleError::io(format!("Could not stage rollback for {fname}: {e}")))?;
        let rb_ok = (|| -> io::Result<()> {
            rf.write_all(&prev)?;
            rf.sync_all()?;
            drop(rf);
            Ok(())
        })();
        if let Err(e) = rb_ok {
            let _ = dst_dir.unlink_file(OsStr::new(&rb_tmp));
            return Err(BundleError::io(format!(
                "Could not stage rollback for {fname}: {e}"
            )));
        }
        rollback_tmp_name = Some(rb_tmp);
    }

    // Stage and fsync the new file in a temp file before publishing.
    let (tmp, mut f, _) = dst_dir
        .create_temp_file(".pocket-bundle-data", 0o644)
        .map_err(|e| {
            if let Some(rb) = &rollback_tmp_name {
                let _ = dst_dir.unlink_file(OsStr::new(rb));
            }
            BundleError::io(format!("Could not write {fname}: {e}"))
        })?;
    let staged_ok = (|| -> io::Result<()> {
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        Ok(())
    })();
    if let Err(e) = staged_ok {
        let _ = dst_dir.unlink_file(OsStr::new(&tmp));
        if let Some(rb) = &rollback_tmp_name {
            let _ = dst_dir.unlink_file(OsStr::new(rb));
        }
        return Err(BundleError::io(format!("Could not write {fname}: {e}")));
    }

    // Register the rollback entry BEFORE renaming so any post-rename error (such as directory
    // sync failure) automatically rolls back this file alongside earlier files in the batch.
    rollback.record(dir_clone, fname.to_string(), rollback_tmp_name);

    if let Err(e) = dst_dir.rename_replace_within(OsStr::new(&tmp), OsStr::new(fname)) {
        let _ = dst_dir.unlink_file(OsStr::new(&tmp));
        return Err(BundleError::io(format!("Could not publish {fname}: {e}")));
    }
    #[cfg(test)]
    if FAIL_AFTER_DATA_RENAME_FILE.with(|t| t.borrow().as_deref() == Some(fname)) {
        return Err(BundleError::io(format!(
            "Injected post-rename failure for {fname}."
        )));
    }
    sync_dirs_checked(dst_dir, created)
        .map_err(|e| BundleError::io(format!("Could not sync folder for {fname}: {e}")))?;

    Ok(true)
}

/// `POST /api/migration/bundle`: validates and restores a migration bundle ZIP.
pub fn restore(ctx: &Ctx, req: &Request, body: &mut impl BufRead) -> Response {
    match restore_inner(ctx, req, body) {
        Ok(resp) => resp,
        Err(err) => err.into_response(),
    }
}

fn restore_inner(
    ctx: &Ctx,
    req: &Request,
    body: &mut impl BufRead,
) -> Result<Response, BundleError> {
    // Allow strictly one migration restore at a time across all workers.
    let _restore_lock = ctx
        .shared
        .migration_restore_lock
        .try_lock()
        .map_err(|_| BundleError {
            status: 409,
            message: "Another migration restore is already running.".into(),
            unwritable: false,
        })?;

    let Some(len) = req.content_length else {
        return Err(BundleError {
            status: 411,
            message: "The browser did not say how large the bundle is.".into(),
            unwritable: false,
        });
    };
    if len == 0 {
        return Err(BundleError::bad("The uploaded migration bundle is empty."));
    }
    if len > MAX_UPLOAD_BYTES {
        return Err(BundleError::too_large(
            "The migration bundle is too large (maximum 64 MiB).",
        ));
    }

    let uploads_dir = make_uploads_dir(&ctx.roots)?;
    let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    let zip_path = uploads_dir.join(format!(
        ".migration-bundle-{}-{seq}.upload",
        std::process::id()
    ));
    let _zip_guard = TempFileGuard(zip_path.clone());

    let stop = stopper(ctx);
    let mut upload_file = {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(&zip_path)
        }
        #[cfg(not(unix))]
        {
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&zip_path)
        }
    }
    .map_err(|e| BundleError::io(format!("Could not stage the uploaded bundle: {e}")))?;

    // Receive exact Content-Length bytes bounded by MAX_UPLOAD_BYTES.
    let mut received: u64 = 0;
    let mut buf = vec![0u8; 64 * 1024];
    while received < len {
        if stop() {
            return Err(BundleError::io(if ctx.stopped.load(Ordering::Relaxed) {
                "The web companion was switched off. Nothing was changed."
            } else {
                "A game started. Nothing was changed."
            }));
        }
        let want = ((len - received) as usize).min(buf.len());
        let n = match body.read(&mut buf[..want]) {
            Ok(0) => {
                return Err(BundleError::bad(
                    "The upload was cut off before it finished. Nothing was changed.",
                ))
            }
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(BundleError::bad(format!(
                    "The upload was interrupted ({e}). Nothing was changed."
                )))
            }
        };
        received += n as u64;
        if received > MAX_UPLOAD_BYTES {
            return Err(BundleError::too_large(
                "The migration bundle is too large (maximum 64 MiB).",
            ));
        }
        upload_file
            .write_all(&buf[..n])
            .map_err(|e| BundleError::io(format!("Could not save uploaded bundle: {e}")))?;
    }
    upload_file
        .flush()
        .map_err(|e| BundleError::io(format!("Could not flush uploaded bundle: {e}")))?;

    // Exclusive on-disk staging directory for unpacked entries (auto-cleaned on drop).
    let stage_path = uploads_dir.join(format!(
        ".migration-stage-{}-{}",
        std::process::id(),
        STAGE_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&stage_path)
        .map_err(|e| BundleError::io(format!("Could not create staging folder: {e}")))?;
    let _stage_guard = TempDirGuard(stage_path.clone());
    let stage_fd = DirFd::open_root_no_follow(&stage_path)
        .map_err(|e| BundleError::io(format!("Could not open staging folder: {e}")))?;

    // Stream-unpack to disk, verify allowlists, checksums, size budgets, and typed data schemas
    // before touching any live file.
    let staged = parse_and_stage_bundle(&mut upload_file, received, &stage_fd, &stop)?;
    drop(upload_file);

    if stop() {
        return Err(BundleError::io("A game started. Nothing was changed."));
    }

    let storage = ctx
        .roots
        .roms
        .parent()
        .unwrap_or(Path::new("/"))
        .canonicalize()
        .unwrap_or_else(|_| {
            ctx.roots
                .roms
                .parent()
                .unwrap_or(Path::new("/"))
                .to_path_buf()
        });
    // Saves from a device with a saves folder of its own go beside their games here, wherever those lie.
    let games = if ctx.roots.saves.is_none() && staged.saves.iter().any(|s| s.rel.starts_with("saves/")) {
        // The hidden games too: theirs are saves like any other.
        game_folders(&ctx.roots.roms, &crate::library::load(&ctx.shared.es_systems).unwrap_or_default())
    } else {
        GameFolders::new()
    };
    // With a saves folder here, a save goes where its system's games look for it, whatever the old device called the folder.
    let here: SystemsHere = if ctx.roots.saves.is_some() {
        let systems = crate::library::all_systems(&ctx.shared.es_systems).unwrap_or_default();
        systems.into_iter().map(|s| (s.id, s.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())).collect()
    } else {
        SystemsHere::new()
    };
    // From here to the App's reload nobody else replaces the settings, and while a restore or a reset does, nothing of the bundle
    // comes in: half of it would be lost with the old files, or lie among the restored ones.
    let _writing = crate::backup::try_writing(&ctx.shared.data_dir).ok_or_else(|| BundleError {
        status: 409,
        message: crate::backup::BUSY.into(),
        unwritable: false,
    })?;
    // Switched off here, the play history takes nothing in, whatever the bundle's own settings say.
    let takes_history = crate::curator::prefs::shares_history(&ctx.shared.data_dir);
    if takes_history && staged.data.iter().any(|d| d.rel == play_log::FILE) && play_log::place_refused(&ctx.shared.data_dir) {
        return Err(BundleError::bad(format!("{} on this device is a link, so nothing was changed.", play_log::FILE)));
    }
    if let Some(item) = staged.data.iter().find(|d| takes_history && d.rel == play_log::FILE) {
        let refused = |e: String| BundleError::bad(format!("The play history can't be added to the one here, so nothing was changed: {e}"));
        let bytes = stage_fd.read_file_bounded(OsStr::new(&item.stage_name), MAX_DATA_FILE_BYTES).map_err(|e| refused(e.to_string()))?;
        play_log::decode(&bytes).and_then(|log| play_log::can_merge(&ctx.shared.data_dir, &log)).map_err(refused)?;
    }
    let (mut save_units, mut skipped) = group_save_units(&ctx.roots, &storage, staged.own_saves, &games, &here, staged.saves);

    // Saves with one place on every device (GameCube cards in `bios/GC`) that this device only shows, never writes: they
    // stay in the bundle, and the answer says so. The others are not held up by them.
    let mut not_placed = 0usize;
    save_units.retain(|unit| {
        let keep = !unit.on_read_only();
        if !keep {
            println!("web: {} can't be restored here: its folder is read-only", unit.label());
            not_placed += unit.files();
        }
        keep
    });

    let mut imported_saves = 0usize;
    let mut backup_name: Option<String> = None;

    if !save_units.is_empty() {
        let storage_fd = DirFd::open_root_allow_mount(&storage)
            .map_err(|e| BundleError::io(format!("Could not open storage folder: {e}")))?;
        let own_saves_fd = match &ctx.roots.saves {
            Some(own) if save_units.iter().any(SaveUnit::use_own) => {
                let _ = fs::create_dir_all(own);
                Some(
                    DirFd::open_root_allow_mount(own).map_err(|e| {
                        BundleError::io(format!("Could not open saves folder: {e}"))
                    })?,
                )
            }
            _ => None,
        };

        let history_root = save_history_root(&ctx.roots);
        crate::save_history::guard_external_save_write(
            &history_root,
            BundleError::io,
            |_| -> Result<(), BundleError> {
                // Step 1: Identify every existing save that will be replaced so one single
                // `Before restore` backup covers all of them before any file changes.
                let mut to_backup: Vec<crate::backup_saves::Item> = Vec::new();
                let mut backup_seen: HashSet<String> = HashSet::new();
                let mut skip_unit: Vec<bool> = vec![false; save_units.len()];

                let look = |unit: &SaveUnit| -> Result<Lies, BundleError> {
                    let root_fd = own_saves_fd.as_ref().filter(|_| unit.use_own()).unwrap_or(&storage_fd);
                    let mut found = Lies::default();
                    match unit {
                        SaveUnit::Slot { parent_rel, parent_backup, name, files, .. } => {
                            let Some(savedata) = open_existing_dir(root_fd, parent_rel)? else { return Ok(found) };
                            let Some(old) = inspect_slot(&savedata, name)? else { return Ok(found) };
                            if same_slot(&savedata, &old, files)? {
                                found.same = Some(files.len());
                                return Ok(found);
                            }
                            // The whole slot, also what the new one has no file for.
                            for (rel, bytes, modified) in &old.saves {
                                found.back_up(format!("{parent_backup}/{}/{}", old.name, rel.display()), *bytes, *modified);
                            }
                        }
                        SaveUnit::Single { file, stale_rtc, .. } => {
                            if let Some(dir_fd) = open_existing_dir(root_fd, &file.dir_rel)? {
                                let beside = |actual: &str| {
                                    file.backup_rel
                                        .rsplit_once('/')
                                        .map_or_else(|| actual.to_string(), |(dir, _)| format!("{dir}/{actual}"))
                                };
                                let clock = match stale_rtc {
                                    Some(rtc) => inspect_existing_save_in_dir(&dir_fd, rtc, u64::MAX, &[0; 32])?
                                        .map(|(actual, len, mtime, _)| (actual, len, mtime)),
                                    None => None,
                                };
                                if let Some((actual_name, existing_len, mtime, same)) =
                                    inspect_existing_save_in_dir(
                                        &dir_fd,
                                        &file.file_name,
                                        file.size,
                                        &file.sha256,
                                    )?
                                {
                                    // The same save with another clock beside it is not the same: the clock has to go.
                                    if same && clock.is_none() {
                                        found.same = Some(1);
                                    } else {
                                        found.back_up(beside(&actual_name), existing_len, mtime);
                                    }
                                }
                                if let Some((actual_rtc, len, mtime)) = clock {
                                    found.back_up(beside(&actual_rtc), len, mtime);
                                }
                            }
                        }
                        SaveUnit::Pair { sram, rtc, .. } => {
                            if let Some(dir_fd) = open_existing_dir(root_fd, &sram.dir_rel)? {
                                let beside = |rel: &str, actual: &str| {
                                    rel.rsplit_once('/')
                                        .map_or_else(|| actual.to_string(), |(dir, _)| format!("{dir}/{actual}"))
                                };
                                let ex_sram = inspect_existing_save_in_dir(
                                    &dir_fd,
                                    &sram.file_name,
                                    sram.size,
                                    &sram.sha256,
                                )?;
                                let ex_rtc = inspect_existing_save_in_dir(
                                    &dir_fd,
                                    &rtc.file_name,
                                    rtc.size,
                                    &rtc.sha256,
                                )?;
                                let sram_same = ex_sram.as_ref().is_some_and(|(_, _, _, same)| *same);
                                let rtc_same = ex_rtc.as_ref().is_some_and(|(_, _, _, same)| *same);
                                if sram_same && rtc_same {
                                    found.same = Some(2);
                                } else {
                                    if let Some((actual, len, mtime, _)) = ex_sram {
                                        found.back_up(beside(&sram.backup_rel, &actual), len, mtime);
                                    }
                                    if let Some((actual, len, mtime, _)) = ex_rtc {
                                        found.back_up(beside(&rtc.backup_rel, &actual), len, mtime);
                                    }
                                }
                            }
                        }
                    }
                    Ok(found)
                };
                let mut looked = Vec::with_capacity(save_units.len());
                for (idx, unit) in save_units.iter().enumerate() {
                    let found = look(unit)?;
                    if let Some(files) = found.same {
                        skip_unit[idx] = true;
                        skipped += files;
                    }
                    for (path, bytes, modified) in &found.replaced {
                        if backup_seen.insert(path.clone()) {
                            to_backup.push(crate::backup_saves::Item { path: path.clone(), stored: String::new(), bytes: *bytes, modified: *modified, sha256: None });
                        }
                    }
                    looked.push(found);
                }

                if stop() {
                    return Err(BundleError::io("A game started. Nothing was changed."));
                }

                // What the copy of each of them holds.
                let mut copied: HashMap<String, Option<String>> = HashMap::new();
                if !to_backup.is_empty() {
                    let made = crate::backup_saves::create(
                        &storage,
                        &saves::backup_root(&ctx.roots),
                        &to_backup,
                        crate::backup::Reason::BeforeRestore,
                        crate::recents::now_secs(),
                        crate::update::app_version(),
                        &crate::backup_saves::Progress::default(),
                    )
                    .map_err(|e| {
                        BundleError::io(format!(
                            "Existing saves could not be backed up, so nothing was changed: {e}"
                        ))
                    })?;
                    if !made.manifest.unreadable.is_empty() || made.manifest.items.is_empty() {
                        let _ = fs::remove_dir_all(&made.dir);
                        return Err(BundleError::io(
                            "Existing saves could not be backed up completely, so nothing was changed.",
                        ));
                    }
                    copied.extend(made.manifest.items.iter().map(|i| (i.path.clone(), i.sha256.clone())));
                    backup_name = made
                        .dir
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned());
                }

                #[cfg(test)]
                if let Some(between) = AFTER_COPY.with(|t| t.borrow_mut().take()) {
                    between();
                }

                // Step 2: Apply each non-skipped save unit atomically directly from `stage_fd`.
                for (idx, unit) in save_units.iter().enumerate() {
                    if skip_unit[idx] {
                        continue;
                    }
                    if stop() {
                        return Err(BundleError::io("A game started during restore."));
                    }
                    // Under the game's lock, and only over what is in the copy: a save that was written since stays.
                    let _lock = match unit.base(&ctx.roots, &storage) {
                        Some(base) => match outside::lock_soon(&outside::data_dir(), &base) {
                            Ok(Some(lock)) => Some(lock),
                            Ok(None) => return Err(BundleError::io(crate::save_copy::SAVES_IN_USE)),
                            Err(e) => return Err(BundleError::io(format!("Could not restore {}: {e}", unit.label()))),
                        },
                        None => None,
                    };
                    let as_copied = |path: &String| {
                        let copy = copied.get(path).and_then(Option::as_ref);
                        copy.is_some_and(|sha| crate::signed_data::sha256_file(&storage.join(path)).is_ok_and(|now| now.eq_ignore_ascii_case(sha)))
                    };
                    let now = look(unit)?;
                    if now != looked[idx] || !now.replaced.iter().all(|(path, ..)| as_copied(path)) {
                        return Err(BundleError::io(format!("{} changed during the restore, so it stays as it is.", unit.label())));
                    }
                    let root_fd = own_saves_fd.as_ref().filter(|_| unit.use_own()).unwrap_or(&storage_fd);
                    let dir_rel = match unit {
                        SaveUnit::Single { file, .. } => &file.dir_rel,
                        SaveUnit::Pair { sram, .. } => &sram.dir_rel,
                        SaveUnit::Slot { parent_rel, .. } => parent_rel,
                    };
                    let (dst_dir, created) = match root_fd.ensure_rel_dir(dir_rel) {
                        Ok(made) => made,
                        // As above: one place that can't be written holds nothing else up.
                        Err(e) if is_unwritable(&e) => {
                            println!("web: {} can't be restored here: {e}", unit.label());
                            not_placed += unit.files();
                            continue;
                        }
                        Err(e) => return Err(BundleError::io(format!("Could not prepare save folder: {e}"))),
                    };
                    // How many files were restored, and how many were there already.
                    let done = (|| -> Result<(usize, usize), BundleError> { match unit {
                        SaveUnit::Slot { name, files, .. } => {
                            restore_slot(&stage_path, &dst_dir, &created, name, files)?;
                            Ok((files.len(), 0))
                        }
                        SaveUnit::Pair {
                            sram, rtc, stem, ..
                        } => {
                            // Guard BOTH old SRAM and old RTC before moving the first file aside:
                            // if moving RTC or publishing fails, Drop restores SRAM automatically.
                            let mut guard = MovedAsideGuard::new(&dst_dir);
                            guard.move_aside(&sram.file_name, "sram")?;
                            guard.move_aside(&rtc.file_name, "rtc")?;

                            let siblings = vec![sram.file_name.clone(), rtc.file_name.clone()];
                            let outcome = copy_save_pair_in_dir(
                                &stage_fd,
                                Path::new(&sram.stage_name),
                                sram.size,
                                &stage_fd,
                                Path::new(&rtc.stage_name),
                                rtc.size,
                                &dst_dir,
                                &created,
                                OsStr::new(&sram.file_name),
                                OsStr::new(&rtc.file_name),
                                stem,
                                &siblings,
                                ".pocket-bundle",
                            );
                            match outcome {
                                PairCopyOutcome::Copied { sram: sp, rtc: rp }
                                    if sp.durable && rp.durable =>
                                {
                                    guard.commit();
                                    Ok((2, 0))
                                }
                                PairCopyOutcome::Same => {
                                    guard.commit();
                                    Ok((0, 2))
                                }
                                PairCopyOutcome::Failed(e) => Err(BundleError::write(format!("Could not restore save pair for {stem}"), &e)),
                                outcome => {
                                    // There, but not surely on the card: both go again.
                                    if matches!(outcome, PairCopyOutcome::Copied { .. }) {
                                        guard.placed.extend(siblings);
                                    }
                                    Err(BundleError::io(format!("Could not restore save pair for {stem}.")))
                                }
                            }
                        }
                        SaveUnit::Single { file, stale_rtc, .. } => {
                            let mut guard = MovedAsideGuard::new(&dst_dir);
                            guard.move_aside(&file.file_name, "save")?;
                            // In the backup by now: the clock of the save that goes, not of the one that comes.
                            if let Some(rtc) = stale_rtc {
                                guard.move_aside(rtc, "rtc")?;
                            }

                            let siblings = vec![file.file_name.clone()];
                            let outcome = copy_single_file_in_dir(
                                &stage_fd,
                                Path::new(&file.stage_name),
                                file.size,
                                &dst_dir,
                                &created,
                                OsStr::new(&file.file_name),
                                ".pocket-bundle",
                                true,
                                &siblings,
                            );
                            match outcome {
                                FileCopyOutcome::Copied(p) if p.durable => {
                                    guard.commit();
                                    Ok((1, 0))
                                }
                                FileCopyOutcome::Same => {
                                    guard.commit();
                                    Ok((0, 1))
                                }
                                FileCopyOutcome::Failed(e) => Err(BundleError::write(format!("Could not restore save {}", file.rel), &e)),
                                outcome => {
                                    if matches!(outcome, FileCopyOutcome::Copied(_)) {
                                        guard.placed.extend(siblings);
                                    }
                                    Err(BundleError::io(format!("Could not restore save {}.", file.rel)))
                                }
                            }
                        }
                    } })();
                    match done {
                        Ok((restored, there)) => {
                            imported_saves += restored;
                            skipped += there;
                        }
                        // As above; what was here is back in its place.
                        Err(e) if e.unwritable => {
                            println!("web: {} can't be restored here: {}", unit.label(), e.message);
                            not_placed += unit.files();
                        }
                        Err(e) => return Err(e),
                    }
                }
                Ok(())
            },
        )?;
    }

    // Step 3: Restore allowlisted data files atomically (temp + fsync + .bak + rename) with full
    // rollback if any file in the batch fails.
    let mut imported_data = 0usize;
    if !staged.data.is_empty() {
        let _ = fs::create_dir_all(&ctx.shared.data_dir);
        let data_root_fd = DirFd::open_root_allow_mount(&ctx.shared.data_dir)
            .map_err(|e| BundleError::io(format!("Could not open data folder: {e}")))?;

        // Until this is through no sync reads the smart shelves, which may all go back.
        let _shelves = store::writing(&ctx.shared.data_dir)
            .map_err(|e| BundleError::io(format!("Could not write {}: {e}", store::FILE)))?;
        let mut data_rollback = DataRollbackGuard::new();
        let mut not_shelves = staged.not_shelves;
        let mut history = None;
        for item in &staged.data {
            if stop() {
                return Err(BundleError::io("A game started during restore."));
            }
            if item.rel == play_log::FILE {
                history = Some(item);
                continue;
            }
            let p = Path::new(&item.rel);
            let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
                skipped += 1;
                continue;
            };
            let parent_rel = p.parent().unwrap_or_else(|| Path::new(""));
            let (dst_dir, created) = if parent_rel.as_os_str().is_empty() {
                (
                    data_root_fd.try_clone().map_err(|e| {
                        BundleError::io(format!("Could not open data folder: {e}"))
                    })?,
                    Vec::new(),
                )
            } else {
                data_root_fd.ensure_rel_dir(parent_rel).map_err(|e| {
                    BundleError::io(format!("Could not prepare data folder: {e}"))
                })?
            };
            let bytes = stage_fd
                .read_file_bounded(OsStr::new(&item.stage_name), MAX_DATA_FILE_BYTES)
                .map_err(|e| {
                    BundleError::io(format!("Could not read staged data/{}: {e}", item.rel))
                })?;
            let _ = item.size;
            // Two files here, one in the bundle; the shelves only the first one can have go first, as in every save.
            let mut changed = false;
            if let Some(shelves) = not_shelves.take_if(|_| item.rel.eq_ignore_ascii_case(crate::curator::prefs::FILE)) {
                let file = store::brought_back(shelves, &ctx.shared.data_dir)
                    .map_err(|e| BundleError::io(format!("Could not restore {}: {e}", store::FILE)))?;
                if let Some(file) = file {
                    changed = write_atomic_data_in_dir(&dst_dir, &created, store::FILE, &file, &mut data_rollback)?;
                }
            }
            changed |= write_atomic_data_in_dir(&dst_dir, &created, fname, &bytes, &mut data_rollback)?;
            if changed {
                imported_data += 1;
            } else {
                skipped += 1;
            }
        }
        // The play log is added to, never replaced: this device has recorded its own by now. Last, for the rest can be
        // rolled back when the card takes no more.
        if !takes_history {
            skipped += usize::from(history.take().is_some());
        }
        if let Some(item) = history {
            let failed = |e: String| BundleError::io(format!("Could not add the play history: {e}"));
            let bytes = stage_fd
                .read_file_bounded(OsStr::new(&item.stage_name), MAX_DATA_FILE_BYTES)
                .map_err(|e| failed(e.to_string()))?;
            let log = play_log::decode(&bytes).map_err(failed)?;
            if play_log::merge_into(&ctx.shared.data_dir, log).map_err(|e| failed(e.to_string()))? > 0 {
                imported_data += 1;
            } else {
                skipped += 1;
            }
        }
        data_rollback.commit();
    }

    // Trigger clean live reload in the running App when anything was imported, and report reload
    // failure honestly rather than silently ignoring it.
    if imported_saves > 0 || imported_data > 0 {
        ctx.shared.library_changed();
        if let Err(why) = ctx.shared.edit(Edit::MigrationBundleRestored) {
            eprintln!("web: migration bundle live reload failed: {why}");
            return Ok(Response::json(
                503,
                &json!({
                    "ok": false,
                    "restored": true,
                    "reloaded": false,
                    "imported_saves": imported_saves,
                    "imported_data": imported_data,
                    "backup": backup_name,
                    "skipped": skipped,
                    "not_placed": not_placed,
                    "error": format!(
                        "Files were restored on disk, but pocket-ui could not reload them live ({why}). Restart pocket-ui before changing settings."
                    ),
                }),
            ));
        }
    }

    println!(
        "web: restored migration bundle ({imported_saves} saves, {imported_data} data files, {skipped} skipped{})",
        if backup_name.is_some() { ", previous saves backed up" } else { "" }
    );
    Ok(Response::json(
        200,
        &json!({
            "ok": true,
            "reloaded": true,
            "imported_saves": imported_saves,
            "imported_data": imported_data,
            "backup": backup_name,
            "skipped": skipped,
            "not_placed": not_placed,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::tests::{rig, Answer};

    /// Folders that stand for a read-only file system ([`on_read_only`]).
    pub(super) static READ_ONLY: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

    fn unchunk(body: &[u8]) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let mut at = 0;
        loop {
            let line_end = at + body[at..].windows(2).position(|w| w == b"\r\n")?;
            let n = usize::from_str_radix(std::str::from_utf8(&body[at..line_end]).ok()?.trim(), 16).ok()?;
            at = line_end + 2;
            if n == 0 {
                return Some(out);
            }
            out.extend_from_slice(body.get(at..at + n)?);
            at += n + 2;
        }
    }

    fn whole(a: &Answer) -> Vec<u8> {
        assert_eq!(a.header("transfer-encoding").as_deref(), Some("chunked"), "{}", a.head);
        unchunk(&a.body).expect("a whole chunked body")
    }

    /// Builds a custom raw ZIP archive in memory (supporting stored/deflate, custom Unix modes,
    /// arbitrary names, and forged sizes for negative security tests).
    struct RawZipItem<'a> {
        name: &'a str,
        data: &'a [u8],
        deflate: bool,
        unix_mode: u32,
        declared_uncompressed: Option<u32>,
    }

    fn build_raw_zip(items: &[RawZipItem<'_>]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for item in items {
            let offset = out.len() as u32;
            let (method, payload) = if item.deflate {
                (8u16, miniz_oxide::deflate::compress_to_vec(item.data, 6))
            } else {
                (0u16, item.data.to_vec())
            };
            let crc = crc32fast::hash(item.data);
            let csize = payload.len() as u32;
            let usize_val = item.declared_uncompressed.unwrap_or(item.data.len() as u32);
            let name = item.name.as_bytes();

            // Local file header
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&(1u16 << 11).to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&csize.to_le_bytes());
            out.extend_from_slice(&usize_val.to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name);
            out.extend_from_slice(&payload);

            // Central directory header
            cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            cd.extend_from_slice(&0x031eu16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&(1u16 << 11).to_le_bytes());
            cd.extend_from_slice(&method.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&csize.to_le_bytes());
            cd.extend_from_slice(&usize_val.to_le_bytes());
            cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
            cd.extend_from_slice(&[0u8; 8]);
            cd.extend_from_slice(&(item.unix_mode << 16).to_le_bytes());
            cd.extend_from_slice(&offset.to_le_bytes());
            cd.extend_from_slice(name);
        }
        let cd_offset = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&[0u8; 4]);
        out.extend_from_slice(&(items.len() as u16).to_le_bytes());
        out.extend_from_slice(&(items.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn export_excludes_secrets_savestates_and_backups_and_roundtrips_cleanly() {
        let src = rig("bundle-export", false);
        let roms = src.root.join("roms");
        let data = src.root.join("data");

        // Battery saves (including SRAM+RTC pair)
        fs::write(roms.join("gba/Pokemon.srm"), b"PKMN-SRAM-DATA").unwrap();
        fs::write(roms.join("gba/Pokemon.rtc"), b"PKMN-RTC-DATA").unwrap();
        fs::write(roms.join("gba/Advance Wars (USA).srm"), b"AW-SRAM-DATA").unwrap();

        // Save states and backup folder (MUST BE EXCLUDED)
        fs::create_dir_all(roms.join("savestates/gba")).unwrap();
        fs::write(roms.join("savestates/gba/Advance Wars (USA).pstate"), b"STATE-1").unwrap();
        fs::write(roms.join("savestates/gba/Advance Wars (USA).pstate.png"), b"STATE-PNG").unwrap();
        fs::write(roms.join("gba/Advance Wars (USA).state"), b"LEGACY-STATE").unwrap();
        fs::create_dir_all(roms.join("backup/pocket-ui-saves/old/roms/gba")).unwrap();
        fs::write(roms.join("backup/pocket-ui-saves/old/roms/gba/Old.srm"), b"OLD-BACKUP").unwrap();

        // Allowlisted data files
        fs::create_dir_all(data.join("game-settings/gba")).unwrap();
        fs::create_dir_all(data.join("core-options")).unwrap();
        fs::write(
            data.join("favorites.json"),
            br#"[{"system":"gba","name":"Advance Wars","path":"/roms/gba/Advance Wars (USA).gba"}]"#,
        )
        .unwrap();
        fs::write(
            data.join("recents.json"),
            br#"[{"system":"gba","name":"Advance Wars","path":"/roms/gba/Advance Wars (USA).gba","last_played":1760000200,"play_secs":1800}]"#,
        )
        .unwrap();
        fs::write(data.join("library.json"), br#"{"version":2,"games":{}}"#).unwrap();
        let first_seen = b"pocket-ui first seen 1\t2026-10-01\n2026-10-01\tgba/Advance Wars (USA).gba\n";
        fs::write(data.join("first-seen.tsv"), first_seen).unwrap();
        fs::write(data.join("settings.json"), br#"{"appearance":"dark"}"#).unwrap();
        fs::write(data.join("sounds.json"), br#"{"on":true,"volume":7}"#).unwrap();
        let valid_core_opts = br#"{"core":"mgba","rom":"/roms/gba/Pokemon.gba","options":[{"key":"mgba_frameskip","label":"Frameskip","values":[{"value":"0","label":"0"}],"default":"0","current":"0"}]}"#;
        fs::write(data.join("game-settings/gba/Pokemon.json"), br#"{"scaling":"native","opt.mgba_frameskip":"0","ctl.a":"b"}"#).unwrap();
        fs::write(data.join("core-options/gba.json"), valid_core_opts).unwrap();

        // Secrets, tokens, SSH, Wi-Fi, logs, caches, and symlink (ALL MUST BE EXCLUDED)
        let dummy_token = format!("{}-dummy-secret-value", "tok");
        crate::screenscraper::save_login(&data, &crate::screenscraper::Login {
            user: "Player".into(), password: dummy_token.clone(),
        }).unwrap();
        fs::write(
            data.join("retroachievements.json"),
            format!(r#"{{"token":"{dummy_token}"}}"#),
        )
        .unwrap();
        fs::write(data.join("romm.json"), format!(r#"{{"pass":"{dummy_token}"}}"#)).unwrap();
        fs::write(data.join("web.json"), br#"{"enabled":true}"#).unwrap();
        fs::create_dir_all(data.join("web")).unwrap();
        fs::write(data.join("web/sessions.json"), format!(r#"{{"secret":"{dummy_token}"}}"#)).unwrap();
        fs::write(data.join("sync.json"), format!(r#"{{"key":"{dummy_token}"}}"#)).unwrap();
        fs::write(data.join("wifi.conf"), format!("psk={dummy_token}\n")).unwrap();
        fs::write(data.join("id_ed25519"), format!("PRIVATE-{dummy_token}")).unwrap();
        fs::write(data.join("crash.log"), b"log line").unwrap();
        fs::write(data.join("library-cache.json"), b"{}").unwrap();
        fs::write(data.join("gamelist-cache.json"), b"{}").unwrap();
        let outside_secret = src.root.join("outside.txt");
        fs::write(&outside_secret, &dummy_token).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside_secret, data.join("haptics.json")).unwrap();

        // Unauthenticated request MUST be rejected with 401.
        assert_eq!(src.req("GET", "/api/migration/bundle.zip", &[], b"").status, 401);

        let (cookie, _) = src.pair();
        let resp = src.req("GET", "/api/migration/bundle.zip", &[("Cookie", &cookie)], b"");
        assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(&resp.body));
        let disp = resp.header("content-disposition").unwrap();
        assert!(disp.contains("pocket-migration-") && disp.contains(".zip"), "{disp}");

        let zip_bytes = whole(&resp);
        let zip_str = String::from_utf8_lossy(&zip_bytes);
        assert!(
            !zip_str.contains(&dummy_token),
            "no secret token bytes may ever appear inside the migration bundle ZIP"
        );

        let entries = zip::tests::read_back(&zip_bytes);
        let names: Vec<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
        assert!(names.contains(&"manifest.json"), "{names:?}");
        assert!(!names.contains(&"data/screenscraper/login") && !names.contains(&"data/retroachievements.json"));
        assert!(names.contains(&"saves/roms/gba/Pokemon.srm"), "{names:?}");
        assert!(names.contains(&"saves/roms/gba/Pokemon.rtc"), "{names:?}");
        assert!(names.contains(&"saves/roms/gba/Advance Wars (USA).srm"), "{names:?}");
        assert!(names.contains(&"data/favorites.json"), "{names:?}");
        assert!(names.contains(&"data/recents.json"), "{names:?}");
        assert!(names.contains(&"data/library.json"), "{names:?}");
        assert!(names.contains(&"data/first-seen.tsv"), "{names:?}");
        assert!(names.contains(&"data/settings.json"), "{names:?}");
        assert!(names.contains(&"data/sounds.json"), "{names:?}");
        assert!(names.contains(&"data/game-settings/gba/Pokemon.json"), "{names:?}");
        assert!(names.contains(&"data/core-options/gba.json"), "{names:?}");

        for forbidden in [
            "pstate",
            ".state",
            "backup",
            "screenscraper",
            "retroachievements",
            "romm",
            "web.json",
            "sessions.json",
            "sync.json",
            "wifi.conf",
            "id_ed25519",
            "crash.log",
            "cache.json",
            "haptics.json",
        ] {
            assert!(
                !names.iter().any(|n| n.contains(forbidden)),
                "forbidden entry '{forbidden}' found in bundle: {names:?}"
            );
        }

        let manifest_bytes = &entries.iter().find(|(n, _)| n == "manifest.json").unwrap().1;
        let manifest: Value = serde_json::from_slice(manifest_bytes).unwrap();
        assert_eq!(manifest["version"], 1);
        assert_eq!(manifest["saves"], 3);
        assert_eq!(manifest["data"], 8);
        assert!(manifest["created"].as_u64().unwrap() > 0);

        // Roundtrip restore onto a fresh destination Rig.
        let dst = rig("bundle-restore", false);
        let (edit_tx, edit_rx) = std::sync::mpsc::channel();
        *dst.shared.edits.lock().unwrap() = Some(Box::new(move |e, reply| {
            let _ = reply.claim();
            let _ = edit_tx.send(e);
            let _ = reply.send(Ok(()));
            true
        }));
        let (dst_cookie, dst_csrf) = dst.pair();

        // Auth, CSRF, and cross-origin guards on POST /api/migration/bundle.
        assert_eq!(dst.req("POST", "/api/migration/bundle", &[], &zip_bytes).status, 401);
        assert_eq!(
            dst.req("POST", "/api/migration/bundle", &[("Cookie", &dst_cookie)], &zip_bytes).status,
            403
        );
        assert_eq!(
            dst.req(
                "POST",
                "/api/migration/bundle",
                &[
                    ("Cookie", &dst_cookie),
                    ("X-CSRF-Token", &dst_csrf),
                    ("Origin", "http://evil.example"),
                ],
                &zip_bytes,
            )
            .status,
            403
        );

        let r1 = dst.req(
            "POST",
            "/api/migration/bundle",
            &[("Cookie", &dst_cookie), ("X-CSRF-Token", &dst_csrf)],
            &zip_bytes,
        );
        assert_eq!(r1.status, 200, "{}", String::from_utf8_lossy(&r1.body));
        let j1 = r1.json();
        assert_eq!(j1["ok"], true);
        assert_eq!(j1["imported_saves"], 3);
        assert_eq!(j1["imported_data"], 8);
        assert!(j1["backup"].is_null());
        assert_eq!(j1["skipped"], 0);

        assert_eq!(fs::read(dst.root.join("roms/gba/Pokemon.srm")).unwrap(), b"PKMN-SRAM-DATA");
        assert_eq!(fs::read(dst.root.join("roms/gba/Pokemon.rtc")).unwrap(), b"PKMN-RTC-DATA");
        assert_eq!(
            fs::read(dst.root.join("roms/gba/Advance Wars (USA).srm")).unwrap(),
            b"AW-SRAM-DATA"
        );
        assert_eq!(fs::read(dst.root.join("data/first-seen.tsv")).unwrap(), first_seen);
        let game_settings: Value = serde_json::from_slice(&fs::read(dst.root.join("data/game-settings/gba/Pokemon.json")).unwrap()).unwrap();
        assert_eq!(game_settings, json!({"scaling": "native", "opt.mgba_frameskip": "0", "ctl.a": "b"}));
        let core_options: Value = serde_json::from_slice(&fs::read(dst.root.join("data/core-options/gba.json")).unwrap()).unwrap();
        assert_eq!(core_options, serde_json::from_slice::<Value>(valid_core_opts).unwrap());
        assert_eq!(
            edit_rx.try_recv().ok(),
            Some(Edit::MigrationBundleRestored),
            "restore must notify the running App to reload state"
        );

        // Second restore of the exact same bundle is a clean idempotent no-op.
        let r2 = dst.req(
            "POST",
            "/api/migration/bundle",
            &[("Cookie", &dst_cookie), ("X-CSRF-Token", &dst_csrf)],
            &zip_bytes,
        );
        assert_eq!(r2.status, 200);
        let j2 = r2.json();
        assert_eq!(j2["imported_saves"], 0);
        assert_eq!(j2["imported_data"], 0);
        assert_eq!(j2["skipped"], 11);
        assert!(j2["backup"].is_null());
    }

    /// A browser sends a bundle while a backup is being put back, with the old files gone and the new ones not in yet: it hears
    /// that, nothing of the bundle is on the card, the restore is whole, and the same bundle goes in afterwards.
    #[test]
    fn restore_guard_a_bundle_waits_for_a_restore_of_the_settings() {
        use crate::backup::{self, Reason};
        let dst = rig("bundle-while-restoring", false);
        let (data, root) = (dst.root.join("data"), dst.root.join("backups"));
        fs::write(data.join("favorites.json"), r#"[{"system":"gba","name":"Old","path":"/roms/gba/Old.gba"}]"#).unwrap();
        let old = backup::create(&data, &root, Reason::Manual, 1_792_744_800, "1.1.0").unwrap();
        fs::write(data.join("favorites.json"), r#"[{"system":"gba","name":"Now","path":"/roms/gba/Now.gba"}]"#).unwrap();
        fs::write(dst.root.join("roms/gba/Pokemon.srm"), "HERE").unwrap();
        let item = |name, data| RawZipItem { name, data, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None };
        let bundle = build_raw_zip(&[
            item("manifest.json", br#"{"version":1,"saves":1,"data":2}"#),
            item("saves/roms/gba/Pokemon.srm", b"SENT"),
            item("data/favorites.json", br#"[{"system":"gba","name":"Sent","path":"/roms/gba/Sent.gba"}]"#),
            item("data/sounds.json", br#"{"on":true,"volume":7}"#),
        ]);
        let (cookie, csrf) = dst.pair();
        let send = || dst.req("POST", "/api/migration/bundle", &[("Cookie", &cookie), ("X-CSRF-Token", &csrf)], &bundle);
        let has = |name: &str| fs::read_to_string(data.join("favorites.json")).is_ok_and(|t| t.contains(name));

        let (at_gap, gap) = std::sync::mpsc::channel();
        let (go_on, waits) = std::sync::mpsc::channel::<()>();
        std::thread::scope(|s| {
            let restoring = s.spawn(|| {
                backup::at_step::once("old-files-gone", move || {
                    at_gap.send(()).unwrap();
                    let _ = waits.recv();
                });
                backup::restore(&data, &old.dir, &root, 1_792_748_400, "1.1.0")
            });
            gap.recv().unwrap();
            let heard = send();
            drop(go_on);
            let restored = restoring.join().unwrap();
            assert_eq!((heard.status, heard.json()["error"].as_str()), (409, Some(backup::BUSY)));
            let before = restored.unwrap();
            assert!(fs::read_to_string(before.dir.join("favorites.json")).unwrap().contains("Now"));
        });
        assert!(has("Old") && !data.join("sounds.json").exists(), "the restored files and nothing else");
        assert_eq!(fs::read(dst.root.join("roms/gba/Pokemon.srm")).unwrap(), b"HERE");
        assert!(dst.edits.lock().unwrap().is_empty(), "the App reads nothing again");

        // Now it goes in, and until the App has read it again no restore begins.
        let (during, to) = (std::sync::Arc::new(std::sync::Mutex::new(None)), data.clone());
        let seen = during.clone();
        *dst.shared.edits.lock().unwrap() = Some(Box::new(move |_, tx| {
            *seen.lock().unwrap() = Some(backup::try_writing(&to).is_some());
            tx.send(Ok(())).is_ok()
        }));
        let sent = send();
        assert_eq!(sent.status, 200, "{}", String::from_utf8_lossy(&sent.body));
        assert_eq!(*during.lock().unwrap(), Some(false));
        assert!(has("Sent") && data.join("sounds.json").exists());
        assert_eq!(fs::read(dst.root.join("roms/gba/Pokemon.srm")).unwrap(), b"SENT");
        let before = backup::restore(&data, &old.dir, &root, 1_792_752_000, "1.1.0").unwrap();
        assert!(has("Old") && fs::read_to_string(before.dir.join("favorites.json")).unwrap().contains("Sent"), "and it can be undone");
    }

    #[test]
    fn restore_overwriting_existing_save_creates_before_restore_backup_and_replaces_sram_rtc_atomically() {
        let dst = rig("bundle-overwrite-backup", false);
        fs::write(dst.root.join("roms/gba/Pokemon.srm"), b"OLD-SRAM-V1").unwrap();
        fs::write(dst.root.join("roms/gba/Pokemon.rtc"), b"OLD-RTC-V1").unwrap();
        fs::write(dst.root.join("data/favorites.json"), br#"[{"old":true}]"#).unwrap();

        let manifest = br#"{"version":1,"saves":2,"data":1}"#;
        let bundle = build_raw_zip(&[
            RawZipItem {
                name: "manifest.json",
                data: manifest,
                deflate: false,
                unix_mode: 0o100_644,
                declared_uncompressed: None,
            },
            RawZipItem {
                name: "saves/roms/gba/Pokemon.srm",
                data: b"NEW-SRAM-V2",
                deflate: true,
                unix_mode: 0o100_644,
                declared_uncompressed: None,
            },
            RawZipItem {
                name: "saves/roms/gba/Pokemon.rtc",
                data: b"NEW-RTC-V2",
                deflate: true,
                unix_mode: 0o100_644,
                declared_uncompressed: None,
            },
            RawZipItem {
                name: "data/favorites.json",
                data: br#"[{"system":"gba","name":"Pokemon","path":"/roms/gba/Pokemon.gba"}]"#,
                deflate: true,
                unix_mode: 0o100_644,
                declared_uncompressed: None,
            },
        ]);

        let (cookie, csrf) = dst.pair();
        let resp = dst.req(
            "POST",
            "/api/migration/bundle",
            &[("Cookie", &cookie), ("X-CSRF-Token", &csrf)],
            &bundle,
        );
        assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(&resp.body));
        let body = resp.json();
        assert_eq!(body["imported_saves"], 2);
        assert_eq!(body["imported_data"], 1);
        let backup_name = body["backup"]
            .as_str()
            .expect("automatic BeforeRestore backup must be created before overwriting existing saves");
        assert!(!backup_name.is_empty());

        // Live files now hold the new atomic SRAM+RTC pair and new data file.
        assert_eq!(fs::read(dst.root.join("roms/gba/Pokemon.srm")).unwrap(), b"NEW-SRAM-V2");
        assert_eq!(fs::read(dst.root.join("roms/gba/Pokemon.rtc")).unwrap(), b"NEW-RTC-V2");
        assert_eq!(
            fs::read(dst.root.join("data/favorites.json")).unwrap(),
            br#"[{"system":"gba","name":"Pokemon","path":"/roms/gba/Pokemon.gba"}]"#
        );
        // Replaced data file kept its `.bak` copy.
        assert_eq!(
            fs::read(dst.root.join("data/favorites.json.bak")).unwrap(),
            br#"[{"old":true}]"#
        );

        // BeforeRestore backup holds BOTH old SRAM and old RTC intact.
        let backups = crate::backup_saves::list(&dst.root.join("roms/backup/pocket-ui-saves"));
        assert_eq!(backups.len(), 1);
        assert_eq!(backups[0].manifest.reason, crate::backup::Reason::BeforeRestore);
        let backed_sram = backups[0]
            .manifest
            .items
            .iter()
            .find(|i| i.path == "roms/gba/Pokemon.srm")
            .expect("old SRAM backed up");
        let backed_rtc = backups[0]
            .manifest
            .items
            .iter()
            .find(|i| i.path == "roms/gba/Pokemon.rtc")
            .expect("old RTC backed up");
        assert_eq!(fs::read(backups[0].dir.join(&backed_sram.stored)).unwrap(), b"OLD-SRAM-V1");
        assert_eq!(fs::read(backups[0].dir.join(&backed_rtc.stored)).unwrap(), b"OLD-RTC-V1");
    }

    #[test]
    fn restore_rejects_zip_slip_absolute_paths_symlinks_non_allowlist_and_zip_bombs() {
        let dst = rig("bundle-reject-attacks", false);
        let (cookie, csrf) = dst.pair();
        let manifest = br#"{"version":1,"saves":0,"data":0}"#;

        let post = |bytes: &[u8]| {
            dst.req(
                "POST",
                "/api/migration/bundle",
                &[("Cookie", &cookie), ("X-CSRF-Token", &csrf)],
                bytes,
            )
        };

        // 1. Zip-slip traversal
        let z_slip = build_raw_zip(&[
            RawZipItem { name: "manifest.json", data: manifest, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
            RawZipItem { name: "saves/../../evil.srm", data: b"pwn", deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
        ]);
        assert_eq!(post(&z_slip).status, 400);

        // 2. Absolute path
        let z_abs = build_raw_zip(&[
            RawZipItem { name: "manifest.json", data: manifest, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
            RawZipItem { name: "/etc/passwd", data: b"root", deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
        ]);
        assert_eq!(post(&z_abs).status, 400);

        // 3. Symlink entry (S_IFLNK)
        let z_symlink = build_raw_zip(&[
            RawZipItem { name: "manifest.json", data: manifest, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
            RawZipItem { name: "data/settings.json", data: b"/etc/shadow", deflate: false, unix_mode: 0o120_777, declared_uncompressed: None },
        ]);
        assert_eq!(post(&z_symlink).status, 400);
        assert!(!dst.root.join("data/settings.json").exists());

        // 4. Non-allowlist files (secrets, save states, scripts)
        for bad_path in [
            "data/screenscraper/login",
            "data/retroachievements.json",
            "data/web.json",
            "data/web/sessions.json",
            "saves/roms/savestates/gba/Game.pstate",
            "saves/roms/gba/evil.sh",
            "other/foo.txt",
        ] {
            let z_bad = build_raw_zip(&[
                RawZipItem { name: "manifest.json", data: manifest, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
                RawZipItem { name: bad_path, data: b"{}", deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
            ]);
            assert_eq!(post(&z_bad).status, 400, "must reject non-allowlist path {bad_path}");
        }

        // 5. Missing manifest.json
        let z_no_manifest = build_raw_zip(&[RawZipItem {
            name: "data/settings.json",
            data: b"{}",
            deflate: false,
            unix_mode: 0o100_644,
            declared_uncompressed: None,
        }]);
        assert_eq!(post(&z_no_manifest).status, 400);
        assert!(!dst.root.join("data/settings.json").exists());

        // 6. Zip-bomb: small compressed deflate payload expanding beyond MAX_DATA_FILE_BYTES (4 MiB)
        //    with a forged small declared_uncompressed size (bypasses header check, caught by inflate limit!).
        let bomb_payload = vec![0u8; 5 << 20];
        let z_bomb_forged = build_raw_zip(&[
            RawZipItem { name: "manifest.json", data: manifest, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
            RawZipItem {
                name: "data/settings.json",
                data: &bomb_payload,
                deflate: true,
                unix_mode: 0o100_644,
                declared_uncompressed: Some(128),
            },
        ]);
        let r_bomb1 = post(&z_bomb_forged);
        assert!(matches!(r_bomb1.status, 400 | 413), "forged deflate bomb must be rejected: {}", r_bomb1.status);
        assert!(!dst.root.join("data/settings.json").exists());

        // 7. Declared unpacked budget bomb (> 256 MiB total across entries)
        let z_bomb_total = build_raw_zip(&[
            RawZipItem { name: "manifest.json", data: manifest, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
            RawZipItem { name: "saves/roms/gba/a.srm", data: b"x", deflate: false, unix_mode: 0o100_644, declared_uncompressed: Some(60 << 20) },
            RawZipItem { name: "saves/roms/gba/b.srm", data: b"x", deflate: false, unix_mode: 0o100_644, declared_uncompressed: Some(60 << 20) },
            RawZipItem { name: "saves/roms/gba/c.srm", data: b"x", deflate: false, unix_mode: 0o100_644, declared_uncompressed: Some(60 << 20) },
            RawZipItem { name: "saves/roms/gba/d.srm", data: b"x", deflate: false, unix_mode: 0o100_644, declared_uncompressed: Some(60 << 20) },
            RawZipItem { name: "saves/roms/gba/e.srm", data: b"x", deflate: false, unix_mode: 0o100_644, declared_uncompressed: Some(60 << 20) },
        ]);
        assert_eq!(post(&z_bomb_total).status, 413);
        assert!(!dst.root.join("roms/gba/a.srm").exists());
    }

    /// Whole way out and back in: settings of games whose names hold "key", "log" or "pass", and PSP saves whose files are
    /// named as their games like. Both were left out of the bundle without a word; the tests' games were called Pokemon.
    #[test]
    fn a_bundle_carries_games_and_psp_saves_whatever_they_are_called() {
        let src = rig("bundle-names", false);
        let settings = br#"{"scaling":"native"}"#;
        let mut files: Vec<(String, String, Vec<u8>)> = Vec::new();
        for rel in [
            "game-settings/snes/Donkey Kong Country (USA).json",
            "game-settings/scummvm/Monkey Island.json",
            "game-settings/gba/Password Quest.json",
            "game-settings/psp/Prologue.json",
        ] {
            files.push((format!("data/{rel}"), format!("data/{rel}"), settings.to_vec()));
        }
        for rel in [
            "roms/psp/PSP/SAVEDATA/ULUS10509GAME/00000000.000",
            "roms/psp/PSP/SAVEDATA/ULUS10509GAME/PARAM.SFO",
            "roms/psp/PSP/SAVEDATA/UCES01241/GAMEDATA",
            "roms/psp/PSP/SAVEDATA/UCES01241/MONKEY.BIN",
            "roms/psp/PSP/SAVEDATA/UCES01241/PASSLOG",
            "roms/psp/PSP/SAVEDATA/UCES01241/ICON0.PNG",
        ] {
            files.push((format!("saves/{rel}"), rel.to_string(), rel.as_bytes().to_vec()));
        }
        for (_, at, bytes) in &files {
            let p = src.root.join(at);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, bytes).unwrap();
        }
        // Valid as settings, so only the name can keep them out; and what is no save in a save's folder.
        let secrets = ["wifi", "screenscraper", "retroachievements", "romm", "web", "sessions"];
        for name in secrets {
            fs::write(src.root.join(format!("data/{name}.json")), settings).unwrap();
            fs::write(src.root.join(format!("data/game-settings/snes/{name}.json")), settings).unwrap();
        }
        for name in ["a.key", "a.p12", "a.pem"] {
            fs::write(src.root.join(format!("data/game-settings/snes/{name}")), settings).unwrap();
        }
        for name in ["client.p12", "payload.sh", "wifi.json", "game.ppst", "game.pstate", "id_rsa"] {
            fs::write(src.root.join("roms/psp/PSP/SAVEDATA/UCES01241").join(name), "secret").unwrap();
        }

        let (cookie, _) = src.pair();
        let resp = src.req("GET", "/api/migration/bundle.zip", &[("Cookie", &cookie)], b"");
        assert_eq!(resp.status, 200);
        let bundle = whole(&resp);
        let mut names: Vec<String> = zip::tests::read_back(&bundle).into_iter().map(|(n, _)| n).filter(|n| n != "manifest.json").collect();
        names.sort();
        let mut want: Vec<String> = files.iter().map(|(n, _, _)| n.clone()).collect();
        want.sort();
        assert_eq!(names, want);

        let dst = rig("bundle-names-back", false);
        *dst.shared.edits.lock().unwrap() = Some(Box::new(|_, reply| {
            let _ = reply.claim();
            let _ = reply.send(Ok(()));
            true
        }));
        let (cookie, csrf) = dst.pair();
        let head = [("Cookie", cookie.as_str()), ("X-CSRF-Token", csrf.as_str())];
        let r = dst.req("POST", "/api/migration/bundle", &head, &bundle);
        assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
        for (_, at, bytes) in &files {
            assert_eq!(&fs::read(dst.root.join(at)).unwrap_or_default(), bytes, "{at}");
        }

        let manifest = br#"{"version":1,"saves":0,"data":1}"#;
        let crafted = secrets
            .iter()
            .map(|n| format!("data/game-settings/snes/{n}.json"))
            .chain(["client.p12", "payload.sh", "wifi.json", "game.ppst", "game.pstate"].iter().map(|n| format!("saves/roms/psp/PSP/SAVEDATA/UCES01241/{n}")));
        for name in crafted {
            let z = build_raw_zip(&[
                RawZipItem { name: "manifest.json", data: manifest, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
                RawZipItem { name: &name, data: settings, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
            ]);
            assert_eq!(dst.req("POST", "/api/migration/bundle", &head, &z).status, 400, "{name}");
        }
    }

    #[test]
    fn b1_web_export_and_import_exclude_sensitive_settings_core_options_and_psp_logs() {
        let src = rig("bundle-b1-narrow", false);
        let roms = src.root.join("roms");
        let data = src.root.join("data");

        // Valid files that MUST be included
        let valid_core_opts = br#"{"core":"mgba","rom":"/roms/gba/Pokemon.gba","options":[{"key":"mgba_frameskip","label":"Frameskip","values":[{"value":"0","label":"0"}],"default":"0","current":"0"}]}"#;
        fs::create_dir_all(data.join("game-settings/gba")).unwrap();
        fs::create_dir_all(data.join("core-options/gba")).unwrap();
        fs::create_dir_all(roms.join("psp/PSP/SAVEDATA/ULUS10041")).unwrap();
        fs::write(data.join("game-settings/gba.json"), br#"{"scaling":"native"}"#).unwrap();
        fs::write(data.join("game-settings/gba/Pokemon.json"), br#"{"effect":"grid","opt.mgba_frameskip":"0","ctl.a":"b"}"#).unwrap();
        fs::write(data.join("core-options/gba.json"), valid_core_opts).unwrap();
        fs::write(roms.join("psp/PSP/SAVEDATA/ULUS10041/DATA.BIN"), b"PSP-SAVE-DATA").unwrap();
        fs::write(roms.join("psp/PSP/SAVEDATA/ULUS10041/PARAM.SFO"), b"PSP-SFO").unwrap();
        fs::write(roms.join("psp/PSP/SAVEDATA/ULUS10041/ICON0.PNG"), b"PSP-ICON").unwrap();
        fs::write(roms.join("psp/PSP/SAVEDATA/ULUS10041/SECURE.DAT"), b"PSP-DAT").unwrap();

        // Sensitive/junk/non-schema files that MUST be excluded
        let marker = "LEAK-MARKER-B1-NEVER-EXPORT";
        fs::create_dir_all(data.join("game-settings/backup")).unwrap();
        fs::create_dir_all(data.join("core-options/backup")).unwrap();
        fs::write(data.join("game-settings/secrets.json"), format!(r#"{{"token":"{marker}"}}"#)).unwrap();
        fs::write(data.join("game-settings/backup/old.json"), format!(r#"{{"backup":"{marker}"}}"#)).unwrap();
        fs::write(data.join("game-settings/gba/ssh_key.json"), format!(r#"{{"k":"{marker}"}}"#)).unwrap();
        fs::write(data.join("game-settings/gba/wifi_pass.json"), format!(r#"{{"p":"{marker}"}}"#)).unwrap();
        // Benign filename under a known system holding arbitrary fields (must fail schema check!).
        fs::write(data.join("game-settings/gba/auth.json"), format!(r#"{{"bearer":"{marker}","user":"alice"}}"#)).unwrap();
        fs::write(data.join("core-options/gba/auth.opt"), format!("api_token = \"{marker}\"\n")).unwrap();
        // Arbitrary string map or unknown field in core-options/<system>.json (must fail CoreOptionsFile schema!).
        fs::write(data.join("core-options/snes.json"), format!(r#"{{"arbitrary":"{marker}"}}"#)).unwrap();
        fs::write(data.join("core-options/nes.json"), format!(r#"{{"core":"nestopia","rom":"/roms/nes/A.nes","extra":"{marker}"}}"#)).unwrap();
        fs::write(data.join("core-options/backup/cache.json"), format!(r#"{{"c":"{marker}"}}"#)).unwrap();
        fs::write(data.join("core-options/secrets.json"), format!(r#"{{"s":"{marker}"}}"#)).unwrap();
        // Non-allowlisted files inside PSP SAVEDATA (certificates, keys, logs and so on must stay out).
        fs::write(roms.join("psp/PSP/SAVEDATA/ULUS10041/client.p12"), marker).unwrap();
        fs::write(roms.join("psp/PSP/SAVEDATA/ULUS10041/cert.pem"), marker).unwrap();
        fs::write(roms.join("psp/PSP/SAVEDATA/ULUS10041/priv.key"), marker).unwrap();
        fs::write(roms.join("psp/PSP/SAVEDATA/ULUS10041/debug.log"), marker).unwrap();
        fs::write(roms.join("psp/PSP/SAVEDATA/ULUS10041/scratch.tmp"), marker).unwrap();

        let (cookie, csrf) = src.pair();
        let resp = src.req("GET", "/api/migration/bundle.zip", &[("Cookie", &cookie)], b"");
        assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(&resp.body));
        let zip_bytes = whole(&resp);
        assert!(
            !String::from_utf8_lossy(&zip_bytes).contains(marker),
            "forbidden secret/cache/log/cert bytes leaked into exported bundle"
        );
        let names: Vec<String> = zip::tests::read_back(&zip_bytes)
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        for want in [
            "data/game-settings/gba.json",
            "data/game-settings/gba/Pokemon.json",
            "data/core-options/gba.json",
            "saves/roms/psp/PSP/SAVEDATA/ULUS10041/DATA.BIN",
            "saves/roms/psp/PSP/SAVEDATA/ULUS10041/PARAM.SFO",
            "saves/roms/psp/PSP/SAVEDATA/ULUS10041/ICON0.PNG",
            "saves/roms/psp/PSP/SAVEDATA/ULUS10041/SECURE.DAT",
        ] {
            assert!(names.iter().any(|n| n == want), "missing expected {want} in {names:?}");
        }
        for forbid in [
            "secrets.json",
            "backup/",
            "ssh_key",
            "wifi_pass",
            "auth.json",
            "auth.opt",
            "snes.json",
            "nes.json",
            "cache.json",
            "client.p12",
            "cert.pem",
            "priv.key",
            "debug.log",
            "scratch.tmp",
        ] {
            assert!(
                !names.iter().any(|n| n.contains(forbid)),
                "forbidden entry '{forbid}' exported: {names:?}"
            );
        }

        // Crafted import ZIP with any of these paths/payloads must be rejected with 400 before writing.
        let manifest = br#"{"version":1,"saves":0,"data":1}"#;
        for (bad_entry, bad_payload) in [
            ("data/game-settings/secrets.json", br#"{"scaling":"native"}"#.as_slice()),
            ("data/game-settings/gba/auth.json", br#"{"bearer":"secret"}"#.as_slice()),
            ("data/core-options/backup/cache.json", valid_core_opts.as_slice()),
            ("data/core-options/gba/auth.opt", b"api_token = \"secret\"\n".as_slice()),
            ("data/core-options/gba.json", br#"{"mgba_frameskip":"0"}"#.as_slice()),
            ("data/core-options/gba.json", br#"{"core":"mgba","rom":"/roms/gba/A.gba","extra":"nope"}"#.as_slice()),
            ("data/game-settings/gba/api_token.json", br#"{"scaling":"native"}"#.as_slice()),
            ("saves/roms/psp/PSP/SAVEDATA/ULUS10041/client.p12", b"PKCS12".as_slice()),
            ("saves/roms/psp/PSP/SAVEDATA/ULUS10041/debug.log", b"log".as_slice()),
            ("saves/roms/psp/PSP/SAVEDATA/ULUS10041/temp.tmp", b"tmp".as_slice()),
        ] {
            let z = build_raw_zip(&[
                RawZipItem { name: "manifest.json", data: manifest, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
                RawZipItem { name: bad_entry, data: bad_payload, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
            ]);
            let r = src.req(
                "POST",
                "/api/migration/bundle",
                &[("Cookie", &cookie), ("X-CSRF-Token", &csrf)],
                &z,
            );
            assert_eq!(r.status, 400, "import must reject {bad_entry}: {}", r.status);
        }
    }

    #[cfg(unix)]
    #[test]
    fn b1_parent_dir_symlink_swap_fails_closed_and_pinned_handles_never_reopen_paths() {
        let src = rig("bundle-b1-symlink-swap", false);
        let outside = src.root.join("outside-secret-dir");
        fs::create_dir_all(&outside).unwrap();
        let leaked_token = "OUTSIDE-PARENT-SWAP-SECRET-TOKEN";
        fs::write(outside.join("Pokemon.json"), format!(r#"{{"leak":"{leaked_token}"}}"#)).unwrap();
        fs::write(outside.join("Pokemon.srm"), leaked_token).unwrap();

        // Part 1: Prepare export on real files, THEN swap the parent directory to a symlink
        // pointing outside before streaming the ZIP. Because handles are pinned upfront,
        // `zip::write_pinned` streams the original inode and never opens the symlink target.
        let data = src.root.join("data");
        fs::create_dir_all(data.join("game-settings/gba")).unwrap();
        fs::write(data.join("game-settings/gba/Pokemon.json"), br#"{"scaling":"native"}"#).unwrap();
        let roots = Roots::under(&src.root.join("roms"));
        let prepared = prepare_export(&roots, &data, BundleLimits::default()).unwrap();

        // Swap parent directory `game-settings/gba` -> symlink to `outside`.
        fs::remove_dir_all(data.join("game-settings/gba")).unwrap();
        std::os::unix::fs::symlink(&outside, data.join("game-settings/gba")).unwrap();

        let mut streamed = Vec::new();
        zip::write_pinned(
            &mut streamed,
            &prepared.mem,
            prepared.disk_entries,
            prepared.max_zip_bytes,
            &|| false,
        )
        .unwrap();
        assert!(
            !String::from_utf8_lossy(&streamed).contains(leaked_token),
            "pinned ZIP stream must never read from swapped symlink parent"
        );
        let back = zip::tests::read_back(&streamed);
        let got = back
            .iter()
            .find(|(n, _)| n == "data/game-settings/gba/Pokemon.json")
            .expect("pinned file present");
        assert_eq!(got.1, br#"{"scaling":"native"}"#);

        // Part 2: When a save subdirectory (`roms/gba`) is a symlink to `outside`, export never
        // follows it and leaks zero bytes from `outside`.
        fs::remove_dir_all(src.root.join("roms/gba")).unwrap();
        std::os::unix::fs::symlink(&outside, src.root.join("roms/gba")).unwrap();
        let (cookie, _) = src.pair();
        let resp = src.req("GET", "/api/migration/bundle.zip", &[("Cookie", &cookie)], b"");
        let body_bytes = if resp.status == 200 { whole(&resp) } else { resp.body.clone() };
        assert!(
            !String::from_utf8_lossy(&body_bytes).contains(leaked_token),
            "symlinked save directory must never leak outside file bytes"
        );
        if resp.status == 200 {
            let names: Vec<String> = zip::tests::read_back(&body_bytes).into_iter().map(|(n, _)| n).collect();
            assert!(!names.iter().any(|n| n.contains("Pokemon.srm")), "symlinked save dir leaked entry: {names:?}");
        }

        // Part 3: When an allowlisted root directory (`data/game-settings`) is swapped to a symlink
        // pointing outside, `GET /api/migration/bundle.zip` fails closed (400) and leaks zero bytes.
        fs::remove_dir_all(data.join("game-settings")).unwrap();
        std::os::unix::fs::symlink(&outside, data.join("game-settings")).unwrap();
        let resp_dir_swap = src.req("GET", "/api/migration/bundle.zip", &[("Cookie", &cookie)], b"");
        assert_eq!(resp_dir_swap.status, 400, "symlinked data/game-settings must fail closed");
        assert!(
            !String::from_utf8_lossy(&resp_dir_swap.body).contains(leaked_token),
            "symlinked data/game-settings must never leak outside bytes"
        );
    }

    #[test]
    fn b2_rtc_move_aside_failure_rolls_back_sram_intact() {
        struct ClearFailpoint;
        impl Drop for ClearFailpoint {
            fn drop(&mut self) {
                FAIL_MOVE_ASIDE_TAG.with(|t| *t.borrow_mut() = None);
            }
        }

        let dst = rig("bundle-b2-rtc-rollback", false);
        let gba_dir = dst.root.join("roms/gba");
        fs::write(gba_dir.join("Pokemon.srm"), b"OLD-SRAM-V1").unwrap();
        fs::write(gba_dir.join("Pokemon.rtc"), b"OLD-RTC-V1").unwrap();

        let manifest = br#"{"version":1,"saves":2,"data":0}"#;
        let bundle = build_raw_zip(&[
            RawZipItem { name: "manifest.json", data: manifest, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
            RawZipItem { name: "saves/roms/gba/Pokemon.srm", data: b"NEW-SRAM-V2", deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
            RawZipItem { name: "saves/roms/gba/Pokemon.rtc", data: b"NEW-RTC-V2", deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
        ]);

        // Call restore directly on the test thread so the thread-local failpoint fires deterministically
        // right when `move_existing_aside(..., "rtc")` runs AFTER `Pokemon.srm` was moved aside.
        struct DummyTailnet;
        impl super::super::api::Tailnet for DummyTailnet {
            fn self_node(&self) -> Option<super::super::net::SelfNode> {
                None
            }
            fn whois(&self, _: std::net::SocketAddr) -> Option<super::super::net::Whois> {
                None
            }
        }
        let ctx = Ctx::new(
            dst.shared.clone(),
            Roots::under(&dst.root.join("roms")),
            Box::new(DummyTailnet),
        );
        let req = Request {
            method: "POST".into(),
            path: "/api/migration/bundle".into(),
            query: Vec::new(),
            headers: Vec::new(),
            content_length: Some(bundle.len() as u64),
        };
        FAIL_MOVE_ASIDE_TAG.with(|t| *t.borrow_mut() = Some("rtc".to_string()));
        let _clear = ClearFailpoint;

        let mut cursor = io::BufReader::new(bundle.as_slice());
        let resp = restore(&ctx, &req, &mut cursor);
        assert_eq!(resp.status, 500, "injected RTC failure must fail restore");

        // Old SRAM and old RTC must BOTH still sit intact at their original game paths, with zero
        // stranded `.pocket-bundle-prev-*` temp files left behind.
        assert_eq!(
            fs::read(gba_dir.join("Pokemon.srm")).expect("old SRAM must be rolled back intact"),
            b"OLD-SRAM-V1"
        );
        assert_eq!(
            fs::read(gba_dir.join("Pokemon.rtc")).expect("old RTC must remain intact"),
            b"OLD-RTC-V1"
        );
        let leftovers: Vec<String> = fs::read_dir(&gba_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".pocket-bundle-prev-"))
            .collect();
        assert!(leftovers.is_empty(), "no temp prev files may remain: {leftovers:?}");
    }

    #[test]
    fn b3_typed_validation_rejects_invalid_data_before_writes_and_reports_reload_failure() {
        let dst = rig("bundle-b3-typed-and-reload", false);
        let (cookie, csrf) = dst.pair();
        let orig_favs = br#"[{"system":"gba","name":"Keep Me","path":"/roms/gba/Keep Me.gba"}]"#;
        fs::write(dst.root.join("data/favorites.json"), orig_favs).unwrap();

        let post = |bytes: &[u8]| {
            dst.req(
                "POST",
                "/api/migration/bundle",
                &[("Cookie", &cookie), ("X-CSRF-Token", &csrf)],
                bytes,
            )
        };

        let manifest = br#"{"version":1,"saves":1,"data":1}"#;
        // 1. Structurally invalid favorites.json (`{"wrong": 1}`) alongside a valid save must be
        //    rejected BEFORE writing a single save or data byte.
        for (bad_file, bad_bytes) in [
            ("data/favorites.json", br#"{"wrong": 1}"#.as_slice()),
            ("data/recents.json", br#"{"wrong": 1}"#.as_slice()),
            ("data/library.json", br#"{"wrong": 1}"#.as_slice()),
            ("data/settings.json", br#"[1, 2, 3]"#.as_slice()),
            ("data/sounds.json", br#"{"on": "yes"}"#.as_slice()),
            ("data/haptics.json", br#"{"menu": 123}"#.as_slice()),
            ("data/curator.json", br#"{"lens": "nope"}"#.as_slice()),
            ("data/shelf_space.json", br#"{"limit": "ten"}"#.as_slice()),
            ("data/softpatches.json", br#"[1, 2]"#.as_slice()),
            ("data/controllers.json", br#"{"devices": {"p": {"roles": []}}}"#.as_slice()),
            ("data/fallback.json", br#"{"not":"array"}"#.as_slice()),
            ("data/first-seen.tsv", b"not a valid header\n".as_slice()),
            ("data/game-settings/gba/Pokemon.json", br#"{"scaling": 123}"#.as_slice()),
            ("data/core-options/gba.json", br#"{"wrong": 1}"#.as_slice()),
        ] {
            let z = build_raw_zip(&[
                RawZipItem { name: "manifest.json", data: manifest, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
                RawZipItem { name: "saves/roms/gba/ShouldNotExist.srm", data: b"SAVE", deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
                RawZipItem { name: bad_file, data: bad_bytes, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
            ]);
            let r = post(&z);
            assert_eq!(r.status, 400, "invalid {bad_file} must be rejected with 400");
            assert!(
                !dst.root.join("roms/gba/ShouldNotExist.srm").exists(),
                "invalid {bad_file} must reject before writing any save"
            );
            assert_eq!(
                fs::read(dst.root.join("data/favorites.json")).unwrap(),
                orig_favs,
                "existing favorites.json must stay untouched when {bad_file} is invalid"
            );
        }

        // 2. Existing data file > 4 MiB must NEVER be silently overwritten without a `.bak`.
        let huge_existing = vec![b' '; (MAX_DATA_FILE_BYTES as usize) + 128];
        fs::write(dst.root.join("data/settings.json"), &huge_existing).unwrap();
        let z_settings = build_raw_zip(&[
            RawZipItem { name: "manifest.json", data: br#"{"version":1,"saves":0,"data":1}"#, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
            RawZipItem { name: "data/settings.json", data: br#"{"appearance":"light"}"#, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
        ]);
        let r_huge = post(&z_settings);
        assert_eq!(r_huge.status, 413, "oversized existing data file must be refused instead of skipping .bak");
        assert_eq!(fs::read(dst.root.join("data/settings.json")).unwrap().len(), huge_existing.len());
        fs::remove_file(dst.root.join("data/settings.json")).unwrap();

        // 3. Failed live reload (`shared.edits` returns error / disconnected) must be reported
        //    honestly (503, `ok: false, reloaded: false`) rather than silently returning 200 ok.
        *dst.shared.edits.lock().unwrap() = Some(Box::new(|_, _| false));
        let z_ok = build_raw_zip(&[
            RawZipItem { name: "manifest.json", data: br#"{"version":1,"saves":0,"data":1}"#, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
            RawZipItem { name: "data/settings.json", data: br#"{"appearance":"light"}"#, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
        ]);
        let r_reload_fail = post(&z_ok);
        assert_eq!(r_reload_fail.status, 503, "failed live reload must not silently return 200");
        let j = r_reload_fail.json();
        assert_eq!(j["ok"], false);
        assert_eq!(j["restored"], true);
        assert_eq!(j["reloaded"], false);
        assert!(j["error"].as_str().is_some_and(|s| s.contains("Restart pocket-ui")));
    }

    #[test]
    fn b4_export_enforces_exact_import_limits_including_zip_overhead() {
        // 1. Payload just under 64 MiB so ZIP headers push exact archive size past MAX_UPLOAD_BYTES:
        //    GET /api/migration/bundle.zip MUST refuse with 413 instead of streaming an unimportable ZIP.
        let src = rig("bundle-b4-limits", false);
        let near_limit = (MAX_UPLOAD_BYTES - 16) as usize;
        fs::write(src.root.join("roms/gba/Giant.srm"), vec![0u8; near_limit]).unwrap();
        let (cookie, _) = src.pair();
        let r_zip_overhead = src.req("GET", "/api/migration/bundle.zip", &[("Cookie", &cookie)], b"");
        assert_eq!(
            r_zip_overhead.status, 413,
            "bundle exceeding 64 MiB with ZIP header overhead must be rejected before streaming"
        );
        fs::remove_file(src.root.join("roms/gba/Giant.srm")).unwrap();

        // 2. Oversized allowlisted data file (> 4 MiB) must be refused with 413 instead of silently omitted.
        fs::write(
            src.root.join("data/settings.json"),
            vec![b' '; (MAX_DATA_FILE_BYTES as usize) + 64],
        )
        .unwrap();
        let r_big_data = src.req("GET", "/api/migration/bundle.zip", &[("Cookie", &cookie)], b"");
        assert_eq!(
            r_big_data.status, 413,
            "oversized data file must fail export instead of being silently skipped"
        );
        fs::remove_file(src.root.join("data/settings.json")).unwrap();

        // 3. Exact file-count limit check and exact_stored_zip_size parity check.
        fs::write(src.root.join("roms/gba/One.srm"), b"1111").unwrap();
        fs::write(src.root.join("roms/gba/Two.srm"), b"2222").unwrap();
        fs::write(src.root.join("roms/gba/Three.srm"), b"3333").unwrap();
        let roots = Roots::under(&src.root.join("roms"));
        let tight_files = BundleLimits { max_files: 3, ..BundleLimits::default() };
        let err = prepare_export(&roots, &src.root.join("data"), tight_files)
            .err()
            .expect("4 entries (manifest + 3 saves) must exceed max_files=3");
        assert_eq!(err.status, 413);

        // Exact wire byte length matches `zip::exact_stored_zip_size` down to the single byte.
        let prep = prepare_export(&roots, &src.root.join("data"), BundleLimits::default()).unwrap();
        let expected_len = zip::exact_stored_zip_size(&prep.mem, &prep.disk_entries).unwrap();
        let mut wire = Vec::new();
        zip::write_pinned(&mut wire, &prep.mem, prep.disk_entries, prep.max_zip_bytes, &|| false).unwrap();
        assert_eq!(wire.len() as u64, expected_len);
    }

    #[test]
    fn b5_concurrent_restore_returns_409_and_streaming_stages_to_disk() {
        use std::net::TcpStream;
        use std::sync::mpsc;
        use std::time::Duration;

        let dst = rig("bundle-b5-concurrency-and-stage", false);
        let (cookie, csrf) = dst.pair();

        // 1. Open a real TCP connection for Restore #1 with Content-Length: 4096 and send only
        //    headers + 32 bytes so Worker 1 holds `migration_restore_lock` while waiting for the rest.
        let addr = dst.addr;
        let cookie1 = cookie.clone();
        let csrf1 = csrf.clone();
        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();

        let holder = std::thread::spawn(move || {
            let mut s = TcpStream::connect(addr).unwrap();
            s.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
            let req = format!(
                "POST /api/migration/bundle HTTP/1.1\r\nHost: {addr}\r\nCookie: {cookie1}\r\nX-CSRF-Token: {csrf1}\r\nContent-Length: 4096\r\n\r\n"
            );
            s.write_all(req.as_bytes()).unwrap();
            s.write_all(&[0u8; 32]).unwrap();
            s.flush().unwrap();
            let _ = entered_tx.send(());
            let _ = release_rx.recv_timeout(Duration::from_secs(10));
            drop(s);
        });

        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();

        // Wait until Worker 1 has acquired `migration_restore_lock`.
        let lock_deadline = std::time::Instant::now() + Duration::from_secs(5);
        while dst.shared.migration_restore_lock.try_lock().is_ok() {
            assert!(
                std::time::Instant::now() < lock_deadline,
                "first restore never acquired migration_restore_lock"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        // Send a second concurrent `POST /api/migration/bundle` -> MUST get 409 Conflict!
        let valid_bundle = build_raw_zip(&[
            RawZipItem { name: "manifest.json", data: br#"{"version":1,"saves":1,"data":0}"#, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
            RawZipItem { name: "saves/roms/gba/Concurrent.srm", data: b"OK-SAVE", deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
        ]);
        let r_conflict = dst.req(
            "POST",
            "/api/migration/bundle",
            &[("Cookie", &cookie), ("X-CSRF-Token", &csrf)],
            &valid_bundle,
        );
        assert_eq!(r_conflict.status, 409, "second concurrent restore must return 409 Conflict");
        let conflict_json = r_conflict.json();
        assert_eq!(conflict_json["ok"], false);
        assert!(
            conflict_json["error"]
                .as_str()
                .is_some_and(|m| m.contains("Another migration restore is already running")),
            "unexpected 409 message: {conflict_json}"
        );

        // Release first connection and verify lock is released cleanly so next restore succeeds.
        let _ = release_tx.send(());
        holder.join().unwrap();
        let release_deadline = std::time::Instant::now() + Duration::from_secs(5);
        while dst.shared.migration_restore_lock.try_lock().is_err() {
            assert!(
                std::time::Instant::now() < release_deadline,
                "first restore did not release migration_restore_lock"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        // 2. Stream a deflated 5 MiB save to disk staging and verify roundtrip + clean temp cleanup.
        let big_save: Vec<u8> = (0..(5 << 20)).map(|i| ((i * 31) & 0xFF) as u8).collect();
        let streamed_zip = build_raw_zip(&[
            RawZipItem { name: "manifest.json", data: br#"{"version":1,"saves":1,"data":1}"#, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
            RawZipItem { name: "saves/roms/gba/Streamed.srm", data: &big_save, deflate: true, unix_mode: 0o100_644, declared_uncompressed: None },
            RawZipItem { name: "data/settings.json", data: br#"{"appearance":"dark"}"#, deflate: true, unix_mode: 0o100_644, declared_uncompressed: None },
        ]);

        // Directly verify `parse_and_stage_bundle` writes unpacked payloads onto disk inside `stage_fd`.
        let stage_dir = dst.root.join("direct-stage-check");
        fs::create_dir_all(&stage_dir).unwrap();
        let stage_fd = DirFd::open_root_no_follow(&stage_dir).unwrap();
        let tmp_zip_path = dst.root.join("direct-upload.zip");
        fs::write(&tmp_zip_path, &streamed_zip).unwrap();
        let mut zf = File::open(&tmp_zip_path).unwrap();
        let staged = parse_and_stage_bundle(&mut zf, streamed_zip.len() as u64, &stage_fd, &|| false).unwrap();
        assert_eq!(staged.saves.len(), 1);
        assert_eq!(staged.data.len(), 1);
        assert_eq!(
            fs::metadata(stage_dir.join(&staged.saves[0].stage_name)).unwrap().len(),
            big_save.len() as u64,
            "unpacked save must be staged on disk rather than held in RAM"
        );
        assert!(stage_dir.join(&staged.data[0].stage_name).is_file());

        // End-to-end HTTP restore succeeds and leaves zero staging leftovers in uploads.
        let r_ok = dst.req(
            "POST",
            "/api/migration/bundle",
            &[("Cookie", &cookie), ("X-CSRF-Token", &csrf)],
            &streamed_zip,
        );
        assert_eq!(r_ok.status, 200, "{}", String::from_utf8_lossy(&r_ok.body));
        assert_eq!(fs::read(dst.root.join("roms/gba/Streamed.srm")).unwrap(), big_save);
        let uploads_dir = dst.root.join("roms/.pocket-ui-uploads");
        if uploads_dir.is_dir() {
            let leftovers: Vec<String> = fs::read_dir(&uploads_dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with(".migration-"))
                .collect();
            assert!(leftovers.is_empty(), "staging leftovers remained: {leftovers:?}");
        }
    }

    #[test]
    fn b3_post_rename_data_failure_rolls_back_renamed_and_earlier_files() {
        struct ClearFailpoint;
        impl Drop for ClearFailpoint {
            fn drop(&mut self) {
                FAIL_AFTER_DATA_RENAME_FILE.with(|t| *t.borrow_mut() = None);
            }
        }

        let dst = rig("bundle-b3-post-rename-rb", false);
        let data = dst.root.join("data");
        let orig_favs = br#"[{"system":"gba","name":"Original","path":"/roms/gba/Orig.gba"}]"#;
        let orig_settings = br#"{"appearance":"dark"}"#;
        fs::write(data.join("favorites.json"), orig_favs).unwrap();
        fs::write(data.join("settings.json"), orig_settings).unwrap();

        let bundle = build_raw_zip(&[
            RawZipItem { name: "manifest.json", data: br#"{"version":1,"saves":0,"data":2}"#, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
            RawZipItem { name: "data/favorites.json", data: br#"[{"system":"gba","name":"Updated","path":"/roms/gba/New.gba"}]"#, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
            RawZipItem { name: "data/settings.json", data: br#"{"appearance":"light"}"#, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
        ]);

        struct DummyTailnet;
        impl super::super::api::Tailnet for DummyTailnet {
            fn self_node(&self) -> Option<super::super::net::SelfNode> {
                None
            }
            fn whois(&self, _: std::net::SocketAddr) -> Option<super::super::net::Whois> {
                None
            }
        }
        let ctx = Ctx::new(
            dst.shared.clone(),
            Roots::under(&dst.root.join("roms")),
            Box::new(DummyTailnet),
        );
        let req = Request {
            method: "POST".into(),
            path: "/api/migration/bundle".into(),
            query: Vec::new(),
            headers: Vec::new(),
            content_length: Some(bundle.len() as u64),
        };
        // Inject failure right AFTER `settings.json` has already been renamed over the live file.
        FAIL_AFTER_DATA_RENAME_FILE.with(|t| *t.borrow_mut() = Some("settings.json".to_string()));
        let _clear = ClearFailpoint;

        let mut cursor = io::BufReader::new(bundle.as_slice());
        let resp = restore(&ctx, &req, &mut cursor);
        assert_eq!(resp.status, 500, "post-rename failure must fail restore");

        // BOTH the just-renamed `settings.json` AND the earlier `favorites.json` must be rolled back!
        assert_eq!(
            fs::read(data.join("settings.json")).unwrap(),
            orig_settings,
            "just-renamed settings.json must be rolled back when post-rename sync fails"
        );
        assert_eq!(
            fs::read(data.join("favorites.json")).unwrap(),
            orig_favs,
            "earlier favorites.json in the batch must also be rolled back"
        );
        let leftovers: Vec<String> = fs::read_dir(&data)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".pocket-bundle-rb") || n.starts_with(".pocket-bundle-data"))
            .collect();
        assert!(leftovers.is_empty(), "no temp rollback files may remain: {leftovers:?}");
    }

    #[test]
    fn b3_corrupt_settings_json_with_valid_backup_reports_503_instead_of_silent_fallback() {
        let dst = rig("bundle-b3-strict-reload-503", false);
        let data = dst.root.join("data");
        // Plant a valid settings.json.bak alongside a corrupt settings.json on disk.
        // `Settings::load` would silently fall back to `.bak`; `Settings::load_strict` (used by
        // `App::reload_after_migration_bundle`) MUST report an error so POST returns HTTP 503.
        fs::write(data.join("settings.json.bak"), br#"{"appearance":"dark"}"#).unwrap();
        fs::write(data.join("settings.json"), b"{corrupt-settings-json").unwrap();

        let data_for_edit = data.clone();
        *dst.shared.edits.lock().unwrap() = Some(Box::new(move |e, reply| {
            assert_eq!(e, Edit::MigrationBundleRestored);
            let _ = reply.claim();
            let res = crate::settings::Settings::load_strict(&data_for_edit).map(|_| ());
            let _ = reply.send(res);
            true
        }));

        let (cookie, csrf) = dst.pair();
        let bundle = build_raw_zip(&[
            RawZipItem { name: "manifest.json", data: br#"{"version":1,"saves":0,"data":1}"#, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
            RawZipItem { name: "data/favorites.json", data: br#"[{"system":"gba","name":"Pokemon","path":"/roms/gba/Pokemon.gba"}]"#, deflate: false, unix_mode: 0o100_644, declared_uncompressed: None },
        ]);
        let resp = dst.req(
            "POST",
            "/api/migration/bundle",
            &[("Cookie", &cookie), ("X-CSRF-Token", &csrf)],
            &bundle,
        );
        assert_eq!(
            resp.status, 503,
            "corrupt settings.json during live reload must return 503 even when settings.json.bak is valid: {}",
            String::from_utf8_lossy(&resp.body)
        );
        let j = resp.json();
        assert_eq!(j["ok"], false);
        assert_eq!(j["restored"], true);
        assert_eq!(j["reloaded"], false);
    }

    #[test]
    fn b4_get_export_rejects_corrupt_data_files_so_downloads_are_always_importable() {
        let src = rig("bundle-b4-corrupt-export", false);
        let data = src.root.join("data");
        let (cookie, _) = src.pair();

        // 1. Corrupt favorites.json (`{}` instead of an array) must be rejected by GET before streaming.
        fs::write(data.join("favorites.json"), b"{}").unwrap();
        let r_fav = src.req("GET", "/api/migration/bundle.zip", &[("Cookie", &cookie)], b"");
        assert_eq!(
            r_fav.status, 400,
            "GET must refuse to emit an unimportable ZIP when favorites.json is {{}}"
        );

        // 2. Fix favorites.json, corrupt settings.json (`[1,2,3]`) -> also rejected by GET.
        fs::write(data.join("favorites.json"), b"[]").unwrap();
        fs::write(data.join("settings.json"), b"[1,2,3]").unwrap();
        let r_set = src.req("GET", "/api/migration/bundle.zip", &[("Cookie", &cookie)], b"");
        assert_eq!(
            r_set.status, 400,
            "GET must refuse to emit an unimportable ZIP when settings.json is invalid"
        );

        // 3. Once valid, GET succeeds AND the exact downloaded ZIP imports cleanly via POST!
        fs::write(data.join("settings.json"), br#"{"appearance":"dark"}"#).unwrap();
        let r_ok = src.req("GET", "/api/migration/bundle.zip", &[("Cookie", &cookie)], b"");
        assert_eq!(r_ok.status, 200, "{}", String::from_utf8_lossy(&r_ok.body));
        let zip_bytes = whole(&r_ok);

        let dst = rig("bundle-b4-corrupt-import-ok", false);
        let (dst_cookie, dst_csrf) = dst.pair();
        let r_post = dst.req(
            "POST",
            "/api/migration/bundle",
            &[("Cookie", &dst_cookie), ("X-CSRF-Token", &dst_csrf)],
            &zip_bytes,
        );
        assert_eq!(r_post.status, 200, "{}", String::from_utf8_lossy(&r_post.body));
    }

    #[test]
    fn b4_get_export_rejects_zero_byte_top_level_data_files() {
        let src = rig("bundle-b4-zero-byte-export", false);
        let data = src.root.join("data");
        let (cookie, _) = src.pair();

        // A truncated 0-byte `favorites.json` must fail GET with HTTP 400 instead of being silently dropped.
        fs::write(data.join("favorites.json"), b"").unwrap();
        let r_fav = src.req("GET", "/api/migration/bundle.zip", &[("Cookie", &cookie)], b"");
        assert_eq!(
            r_fav.status, 400,
            "GET must reject a 0-byte favorites.json with HTTP 400: {}",
            String::from_utf8_lossy(&r_fav.body)
        );

        // Fix favorites.json and truncate settings.json to 0 bytes -> also HTTP 400.
        fs::write(data.join("favorites.json"), b"[]").unwrap();
        fs::write(data.join("settings.json"), b"").unwrap();
        let r_set = src.req("GET", "/api/migration/bundle.zip", &[("Cookie", &cookie)], b"");
        assert_eq!(
            r_set.status, 400,
            "GET must reject a 0-byte settings.json with HTTP 400: {}",
            String::from_utf8_lossy(&r_set.body)
        );

        // Fix settings.json and truncate first-seen.tsv to 0 bytes -> also HTTP 400 (consistent with POST).
        fs::write(data.join("settings.json"), br#"{"appearance":"dark"}"#).unwrap();
        fs::write(data.join("first-seen.tsv"), b"").unwrap();
        let r_fs = src.req("GET", "/api/migration/bundle.zip", &[("Cookie", &cookie)], b"");
        assert_eq!(
            r_fs.status, 400,
            "GET must reject a 0-byte first-seen.tsv with HTTP 400: {}",
            String::from_utf8_lossy(&r_fs.body)
        );

        // Once valid, GET succeeds and the downloaded ZIP restores cleanly via POST.
        fs::write(
            data.join("first-seen.tsv"),
            b"pocket-ui first seen 1\t2026-01-01\n",
        )
        .unwrap();
        let r_ok = src.req("GET", "/api/migration/bundle.zip", &[("Cookie", &cookie)], b"");
        assert_eq!(r_ok.status, 200, "{}", String::from_utf8_lossy(&r_ok.body));
        let zip_bytes = whole(&r_ok);

        let dst = rig("bundle-b4-zero-byte-import-ok", false);
        let (dst_cookie, dst_csrf) = dst.pair();
        let r_post = dst.req(
            "POST",
            "/api/migration/bundle",
            &[("Cookie", &dst_cookie), ("X-CSRF-Token", &dst_csrf)],
            &zip_bytes,
        );
        assert_eq!(r_post.status, 200, "{}", String::from_utf8_lossy(&r_post.body));
    }

    /// A server whose games look for their saves in a folder of their own, as with `POCKET_CORE_SAVE_DIR`.
    fn rig_own_saves(name: &str) -> crate::web::tests::Rig {
        crate::web::tests::rig_ctx(name, false, |ctx| ctx.roots.saves = Some(ctx.roots.roms.parent().unwrap().join("saves")))
    }

    fn put(root: &Path, rel: &str, bytes: &[u8]) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, bytes).unwrap();
    }

    fn export(rig: &crate::web::tests::Rig) -> Vec<u8> {
        let (cookie, _) = rig.pair();
        let r = rig.req("GET", "/api/migration/bundle.zip", &[("Cookie", &cookie)], b"");
        assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
        whole(&r)
    }

    fn import(rig: &crate::web::tests::Rig, zip: &[u8]) -> Value {
        let (cookie, csrf) = rig.pair();
        let r = rig.req("POST", "/api/migration/bundle", &[("Cookie", &cookie), ("X-CSRF-Token", &csrf)], zip);
        assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
        r.json()
    }

    /// The files below `dir` with their contents, without the backups.
    fn files_below(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
            for e in fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                let rel = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
                if p.is_dir() && rel != "backup" {
                    walk(base, &p, out);
                } else if p.is_file() {
                    out.insert(rel, fs::read(&p).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(dir, dir, &mut out);
        out
    }

    fn entry(name: &str, data: &[u8]) -> (String, Vec<u8>) {
        (name.to_string(), data.to_vec())
    }

    fn zip_of(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
        let items: Vec<RawZipItem<'_>> =
            entries.iter().map(|(name, data)| RawZipItem { name, data, deflate: true, unix_mode: 0o100_644, declared_uncompressed: None }).collect();
        build_raw_zip(&items)
    }

    /// A password or token written into any of the data files by something else neither leaves a device nor arrives on one,
    /// and what pocket-ui knows in the same file comes along.
    #[test]
    fn a_secret_in_a_settings_file_neither_leaves_nor_arrives() {
        let dirty = [
            ("settings.json", r#"{"appearance":"dark","theme":"shelf","wifi_password":"CANARY","accounts":{"ra_token":"CANARY"}}"#),
            ("sounds.json", r#"{"on":true,"volume":3,"api_key":"CANARY"}"#),
            ("curator.json", r#"{"lens":true,"session":"CANARY"}"#),
            ("favorites.json", r#"[{"system":"gba","name":"A","path":"/r/gba/A.gba","token":"CANARY"}]"#),
            ("recents.json", r#"[{"system":"gba","name":"A","path":"/r/gba/A.gba","last_played":1760000200,"play_secs":5,"token":"CANARY"}]"#),
            ("library.json", r#"{"version":2,"password":"CANARY","games":{"/r/gba/A.gba":{"hidden":true,"rating":4,"login":"CANARY"}}}"#),
        ];
        let src = rig("bundle-secret-out", false);
        for (name, json) in dirty {
            put(&src.root, &format!("data/{name}"), json.as_bytes());
        }
        let zip = export(&src);
        assert!(!String::from_utf8_lossy(&zip).contains("CANARY"), "no secret leaves in the bundle");
        let entries = zip::tests::read_back(&zip);
        for (name, _) in dirty {
            assert!(entries.iter().any(|(n, _)| *n == format!("data/{name}")), "{name} still moves");
        }
        assert_eq!(fs::read_to_string(src.root.join("data/settings.json")).unwrap(), dirty[0].1, "the file here is only read");

        // A bundle from before the filter, or put together by hand.
        let dst = rig("bundle-secret-in", false);
        let mut entries = vec![entry("manifest.json", br#"{"version":1}"#)];
        entries.extend(dirty.iter().map(|(name, json)| entry(&format!("data/{name}"), json.as_bytes())));
        let done = import(&dst, &zip_of(&entries));
        assert_eq!(done["imported_data"], dirty.len(), "{done}");
        for (name, json) in files_below(&dst.root.join("data")) {
            assert!(!String::from_utf8_lossy(&json).contains("CANARY"), "{name} arrived with a secret");
        }
        let settings: Value = serde_json::from_slice(&fs::read(dst.root.join("data/settings.json")).unwrap()).unwrap();
        assert_eq!(settings, json!({"appearance": "dark", "theme": "shelf"}), "what pocket-ui knows arrives");
        let library: Value = serde_json::from_slice(&fs::read(dst.root.join("data/library.json")).unwrap()).unwrap();
        assert_eq!((&library["games"]["/r/gba/A.gba"]["hidden"], &library["games"]["/r/gba/A.gba"]["rating"]), (&json!(true), &json!(4)));
    }

    /// From a device with the saves beside the games to one with a saves folder (dArkOS): every save where the games there
    /// look for it, the replaced one backed up, and a second time nothing changes.
    #[test]
    fn saves_from_beside_the_games_arrive_in_the_saves_folder() {
        let src = rig("bundle-to-own-src", false);
        for (rel, bytes) in [
            ("roms/gba/Pokemon.srm", &b"SRAM"[..]),
            ("roms/gba/Pokemon.rtc", b"CLOCK"),
            ("roms/gba/RPG/Golden Sun.srm", b"SUN"),
            ("roms/psx/Crash.mcr", b"CARD"),
            ("roms/psp/PSP/SAVEDATA/ULUS10041/PARAM.SFO", b"SFO"),
            ("roms/psp/PSP/SAVEDATA/ULUS10041/GAMEDATA/SUB.DAT", b"SUB"),
            ("roms/psp/RPG/PSP/SAVEDATA/ULES00151/DATA.BIN", b"RPG"),
            ("roms/bios/dc/vmu_save_A1.bin", b"VMU"),
            ("roms/bios/GC/USA/01-GALE-SuperSmashBros.gci", b"GCI"),
            ("roms/ports/celeste/saves/0.sav", b"PORT"),
        ] {
            put(&src.root, rel, bytes);
        }
        let zip = export(&src);

        let dst = rig_own_saves("bundle-to-own-dst");
        put(&dst.root, "saves/gba/Pokemon.srm", b"OLDER");
        READ_ONLY.lock().unwrap().push(dst.root.canonicalize().unwrap().join("roms/bios/GC"));
        let done = import(&dst, &zip);
        assert_eq!((&done["imported_saves"], &done["not_placed"]), (&json!(9), &json!(1)), "one read-only folder holds nothing else up: {done}");
        let want: BTreeMap<String, Vec<u8>> = [
            entry("gba/Pokemon.srm", b"SRAM"),
            entry("gba/Pokemon.rtc", b"CLOCK"),
            entry("gba/Golden Sun.srm", b"SUN"),
            entry("psx/Crash.mcr", b"CARD"),
            entry("psp/PSP/SAVEDATA/ULUS10041/PARAM.SFO", b"SFO"),
            entry("psp/PSP/SAVEDATA/ULUS10041/GAMEDATA/SUB.DAT", b"SUB"),
            entry("psp/PSP/SAVEDATA/ULES00151/DATA.BIN", b"RPG"),
            entry("ports/celeste/saves/0.sav", b"PORT"),
        ]
        .into();
        assert_eq!(files_below(&dst.root.join("saves")), want);
        assert!(!dst.root.join("roms/gba/Pokemon.srm").exists() && !dst.root.join("roms/psp").exists(), "nothing beside the games");
        assert_eq!(fs::read(dst.root.join("roms/bios/dc/vmu_save_A1.bin")).unwrap(), b"VMU", "a place that is the same on both");
        let backup = done["backup"].as_str().expect("the older save is backed up");
        let mut kept = Vec::new();
        for (rel, bytes) in files_below(&dst.root) {
            if rel.contains(backup) && bytes == b"OLDER" {
                kept.push(rel);
            }
        }
        assert_eq!(kept.len(), 1, "{backup}: {kept:?}");

        let again = import(&dst, &zip);
        assert_eq!((&again["imported_saves"], &again["backup"]), (&json!(0), &Value::Null), "{again}");
        assert_eq!(files_below(&dst.root.join("saves")), want);
    }

    /// The other way: out of the saves folder to beside the games, in the folder the game is in.
    #[test]
    fn saves_from_a_saves_folder_arrive_beside_the_games() {
        let src = rig_own_saves("bundle-from-own-src");
        for (rel, bytes) in [
            ("saves/gba/Advance Wars (USA).srm", &b"WARS"[..]),
            ("saves/gba/Golden Sun.srm", b"SUN"),
            ("saves/gba/Golden Sun.rtc", b"CLOCK"),
            ("saves/gba/Golden Sun.patch-0a1b2c3d.srm", b"PATCHED"),
            ("saves/gba/Not Here.srm", b"LATER"),
            ("saves/psp/PSP/SAVEDATA/ULUS10041/PARAM.SFO", b"SFO"),
            ("saves/ports/celeste/saves/0.sav", b"PORT"),
        ] {
            put(&src.root, rel, bytes);
        }
        let zip = export(&src);

        let dst = rig("bundle-from-own-dst", false);
        put(&dst.root, "roms/gba/RPG/Golden Sun.gba", b"rom");
        let done = import(&dst, &zip);
        assert_eq!(done["imported_saves"], 7, "{done}");
        for (rel, bytes) in [
            ("gba/Advance Wars (USA).srm", &b"WARS"[..]),
            ("gba/RPG/Golden Sun.srm", b"SUN"),
            ("gba/RPG/Golden Sun.rtc", b"CLOCK"),
            ("gba/RPG/Golden Sun.patch-0a1b2c3d.srm", b"PATCHED"),
            ("gba/Not Here.srm", b"LATER"),
            ("psp/PSP/SAVEDATA/ULUS10041/PARAM.SFO", b"SFO"),
            ("ports/celeste/saves/0.sav", b"PORT"),
        ] {
            assert_eq!(fs::read(dst.root.join("roms").join(rel)).ok().as_deref(), Some(bytes), "{rel}");
        }
        assert!(!dst.root.join("saves").exists(), "no folder nothing reads");
        let again = import(&dst, &zip);
        assert_eq!((&again["imported_saves"], &again["backup"]), (&json!(0), &Value::Null), "{again}");

        // Back to a device with a saves folder: the same files as there were.
        let back = rig_own_saves("bundle-from-own-back");
        import(&back, &export(&dst));
        assert_eq!(files_below(&back.root.join("saves")), files_below(&src.root.join("saves")));
    }

    /// Smart shelves with exclusions move to another Pocket in a field of `curator.json`, the only file older versions let through.
    /// A bundle from one of those leaves the shelves here alone, and one that can't be restored to its end changes none.
    #[test]
    fn shelves_with_exclusions_move_and_an_older_bundle_leaves_them() {
        use crate::curator::{lens::Lens, prefs::Prefs};
        let not: Lens = serde_json::from_str(r#"{"picks":{},"exclude":{"family":["sports"]}}"#).unwrap();
        let src = rig("bundle-not-src", false);
        let data = |rig: &crate::web::tests::Rig| rig.root.join("data");
        let add = |dir: &Path, name: &str, lens: &Lens| Prefs::load(dir).edit(dir, |p| { p.add_shelf(name, lens.clone()); }).unwrap();
        let shown = |dir: &Path| Prefs::load(dir).shelves.into_iter().map(|s| (s.name, s.lens.excludes())).collect::<BTreeMap<_, _>>();
        let all = |shelves: &[(&str, bool)]| shelves.iter().map(|(n, x)| (n.to_string(), *x)).collect::<BTreeMap<_, _>>();
        fs::create_dir_all(data(&src)).unwrap();
        add(&data(&src), "Racing", &Lens::default());
        add(&data(&src), "Calm", &not);
        let zip = export(&src);
        let files: BTreeMap<String, Vec<u8>> = zip::tests::read_back(&zip).into_iter().collect();
        assert!(!files.contains_key("data/smart-shelves.json"), "an older version refuses a file it doesn't know");
        let curator: Value = serde_json::from_slice(&files["data/curator.json"]).unwrap();
        assert_eq!((curator["shelves"].as_array().unwrap().len(), curator[NOT_SHELVES].as_array().unwrap().len()), (1, 1));

        let dst = rig("bundle-not-dst", false);
        import(&dst, &zip);
        let want = all(&[("Racing", false), ("Calm", true)]);
        assert_eq!(shown(&data(&dst)), want);
        assert!(!fs::read_to_string(data(&dst).join("curator.json")).unwrap().contains(NOT_SHELVES));
        assert_eq!(import(&dst, &zip)["imported_data"], 0, "a second time nothing changes");
        import(&dst, &bundle(&[("data/curator.json", br#"{"shelves":[{"name":"Old","lens":{"picks":{}},"pinned":true}]}"#)]));
        assert_eq!(shown(&data(&dst)), all(&[("Old", false), ("Calm", true)]));

        let body = br#"{"shelves":[],"not_shelves":[{"name":"Other","picks":{},"exclude":{"family":["rpg"]},"pinned":true}]}"#;
        FAIL_AFTER_DATA_RENAME_FILE.with(|t| *t.borrow_mut() = Some("curator.json".into()));
        let (refused, _) = restore_here(&dst, &bundle(&[("data/curator.json", body)]));
        FAIL_AFTER_DATA_RENAME_FILE.with(|t| *t.borrow_mut() = None);
        assert_eq!(refused, 500);
        assert_eq!(shown(&data(&dst)), all(&[("Old", false), ("Calm", true)]), "all of it or nothing");
        assert!(store::settled(&data(&dst)).is_some());
    }

    /// The files here are damaged and their last good copies are all there is to read: a bundle that comes through brings its own and
    /// keeps the copies, one that is refused leaves the shelves as they were shown.
    #[test]
    fn a_bundle_never_replaces_the_only_readable_copy() {
        use crate::curator::{lens::Lens, prefs::Prefs};
        let not: Lens = serde_json::from_str(r#"{"picks":{},"exclude":{"family":["sports"]}}"#).unwrap();
        let body = br#"{"shelves":[{"name":"New","lens":{"picks":{}},"pinned":true}],"not_shelves":[{"name":"Other","picks":{},"exclude":{"family":["rpg"]},"pinned":true}]}"#;
        for refused in [true, false] {
            let dst = rig("bundle-only-copy", false);
            let data = dst.root.join("data");
            fs::create_dir_all(&data).unwrap();
            Prefs::load(&data).edit(&data, |p| (p.add_shelf("Racing", Lens::default()), p.add_shelf("Calm", not.clone()))).unwrap();
            let files = ["curator.json", store::FILE];
            let good = files.map(|f| fs::read(data.join(f)).unwrap());
            for (file, good) in files.iter().zip(&good) {
                fs::write(data.join(format!("{file}.bak")), good).unwrap();
                fs::write(data.join(file), &good[..good.len() / 2]).unwrap();
            }
            let shown = || Prefs::load(&data).shelves.into_iter().map(|s| s.name).collect::<std::collections::BTreeSet<_>>();
            let had = shown();
            assert_eq!(had, ["Calm", "Racing"].map(String::from).into());
            if refused {
                FAIL_AFTER_DATA_RENAME_FILE.with(|t| *t.borrow_mut() = Some("curator.json".into()));
            }
            let (status, _) = restore_here(&dst, &bundle(&[("data/curator.json", body)]));
            FAIL_AFTER_DATA_RENAME_FILE.with(|t| *t.borrow_mut() = None);
            assert_eq!(status, if refused { 500 } else { 200 });
            for (file, good) in files.iter().zip(&good) {
                assert!(fs::read(data.join(format!("{file}.bak"))).unwrap() == *good, "{file}: its readable copy, refused {refused}");
                assert!(fs::read(data.join(format!("{file}.damaged"))).unwrap() == good[..good.len() / 2], "{file}: what was damaged is kept too");
            }
            assert_eq!(shown(), if refused { had } else { ["New", "Other"].map(String::from).into() });
        }
    }

    /// A last good copy larger than a bundle's files may be is still the only one to read beside a damaged file: it stays.
    #[test]
    fn a_bundle_never_replaces_a_large_readable_copy() {
        let dst = rig("bundle-large-copy", false);
        let data = dst.root.join("data");
        fs::create_dir_all(&data).unwrap();
        let mut good = br#"[{"system":"gba","name":"Kept","path":"/roms/gba/Kept.gba"}]"#.to_vec();
        good.resize(MAX_DATA_FILE_BYTES as usize + 1, b' ');
        assert!(crate::backup::readable("favorites.json", &good));
        fs::write(data.join("favorites.json.bak"), &good).unwrap();
        fs::write(data.join("favorites.json"), br#"[{"system":"#).unwrap();
        let new = br#"[{"system":"gba","name":"New","path":"/roms/gba/New.gba"}]"#;
        let (status, _) = restore_here(&dst, &bundle(&[("data/favorites.json", new)]));
        assert_eq!(status, 200);
        assert!(fs::read(data.join("favorites.json.bak")).unwrap() == good, "the copy that can be read is gone");
        assert_eq!(fs::read(data.join("favorites.json.damaged")).unwrap(), br#"[{"system":"#);
        assert!(fs::read_to_string(data.join("favorites.json")).unwrap().contains("New"));
    }

    /// Two saves of one game in a bundle: the one the old device played with takes the place, whole, and the other is kept.
    #[test]
    fn two_saves_of_one_game_never_mix_and_none_is_lost() {
        for (own_saves, first, second) in [(true, "saves", "roms"), (false, "roms", "saves")] {
            let zip = zip_of(&[
                entry("manifest.json", json!({"version": 1, "own_saves": own_saves}).to_string().as_bytes()),
                entry(&format!("saves/{first}/gba/Game.srm"), b"PLAYED"),
                entry(&format!("saves/{second}/gba/Game.srm"), b"OTHER"),
                entry(&format!("saves/{second}/gba/Game.rtc"), b"OTHER-CLOCK"),
                entry("saves/roms/gba/Same.srm", b"SAME"),
                entry("saves/saves/gba/Same.srm", b"SAME"),
            ]);
            for (dst, dir) in [(rig_own_saves("bundle-two-own"), "saves"), (rig("bundle-two-beside", false), "roms")] {
                import(&dst, &zip);
                let got: BTreeMap<String, Vec<u8>> = files_below(&dst.root.join(dir)).into_iter().filter(|(rel, _)| rel.contains("Game") || rel.contains("Same")).collect();
                let want: BTreeMap<String, Vec<u8>> = [
                    entry("gba/Game.srm", b"PLAYED"),
                    entry("gba/other-saves/Game.srm", b"OTHER"),
                    entry("gba/other-saves/Game.rtc", b"OTHER-CLOCK"),
                    entry("gba/Same.srm", b"SAME"),
                ]
                .into();
                assert_eq!(got, want, "own_saves {own_saves}, to {dir}");
                assert_eq!(import(&dst, &zip)["imported_saves"], 0, "a second time nothing changes");
            }
        }
    }

    fn session(game: usize, start: u64, secs: u64) -> play_log::Session {
        play_log::Session { game, start, secs, ended: true, tz: 3600, emulator: "mgba".into(), ..Default::default() }
    }

    fn log_of(sessions: Vec<play_log::Session>) -> play_log::Log {
        let game = |n: &str| play_log::Game { path: format!("/storage/roms/gba/{n}.gba"), name: n.into(), system: "gba".into() };
        play_log::build(vec![game("A"), game("B")], sessions, Vec::new(), Vec::new())
    }

    /// The play history comes along and is added to what the new device recorded itself, once.
    #[test]
    fn the_play_history_moves_and_joins_the_one_here() {
        let src = rig("bundle-history-src", false);
        let old = log_of(vec![session(0, 1_760_000_000, 600), session(1, 1_760_100_000, 1200)]);
        put(&src.root, "data/play-log.bin", &play_log::encode(&old));
        let zip = export(&src);
        assert!(zip::tests::read_back(&zip).iter().any(|(n, _)| n == "data/play-log.bin"));

        let dst = rig("bundle-history-dst", false);
        put(&dst.root, "data/play-log.bin", &play_log::encode(&log_of(vec![session(0, 1_770_000_000, 60)])));
        let starts = |root: &Path| play_log::read(&root.join("data")).sessions.iter().map(|s| (s.start, s.secs)).collect::<Vec<_>>();
        assert_eq!(import(&dst, &zip)["imported_data"], 1);
        let all = vec![(1_760_000_000, 600), (1_760_100_000, 1200), (1_770_000_000, 60)];
        assert_eq!(starts(&dst.root), all, "both histories");
        let again = import(&dst, &zip);
        assert_eq!((&again["imported_data"], &again["skipped"]), (&json!(0), &json!(1)), "{again}");
        assert_eq!(starts(&dst.root), all, "nothing counts twice");

        // Switched off, it is private and stays; a damaged one is refused before anything is written.
        put(&src.root, "data/curator.json", br#"{"history":false}"#);
        assert!(!zip::tests::read_back(&export(&src)).iter().any(|(n, _)| n == "data/play-log.bin"));
        let mut torn = play_log::encode(&old);
        torn.truncate(torn.len() - 3);
        let (cookie, csrf) = dst.pair();
        let bad = zip_of(&[entry("manifest.json", br#"{"version":1}"#), entry("saves/roms/gba/New.srm", b"NEW"), entry("data/play-log.bin", &torn)]);
        assert_eq!(dst.req("POST", "/api/migration/bundle", &[("Cookie", &cookie), ("X-CSRF-Token", &csrf)], &bad).status, 400);
        assert!(!dst.root.join("roms/gba/New.srm").exists());
        assert_eq!(starts(&dst.root), all);
    }

    fn bundle(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut all = vec![entry("manifest.json", br#"{"version":1}"#)];
        all.extend(entries.iter().map(|(name, data)| entry(name, data)));
        zip_of(&all)
    }

    /// Whether a backup below `root` holds a file with these contents.
    fn backed_up(root: &Path, bytes: &[u8]) -> bool {
        files_below(&root.join("roms/backup")).values().any(|b| b == bytes)
    }

    /// A PSP slot is one save: the bundle's takes the place of the one here whole, and no file of the older one stays in it.
    #[test]
    fn a_psp_slot_is_replaced_whole() {
        let dst = rig("bundle-slot", false);
        let slot = "roms/psp/PSP/SAVEDATA/ULUS10041";
        for (file, bytes) in [("PARAM.SFO", &b"OLD-SFO"[..]), ("EXTRA.BIN", b"OLD-EXTRA"), ("SUB/OLD.DAT", b"OLD-SUB"), ("note.txt", b"MY NOTE")] {
            put(&dst.root, &format!("{slot}/{file}"), bytes);
        }
        let zip = bundle(&[("saves/roms/psp/PSP/SAVEDATA/ULUS10041/PARAM.SFO", b"NEW-SFO"), ("saves/roms/psp/PSP/SAVEDATA/ULUS10041/SUB/DATA.BIN", b"NEW-DATA")]);
        let done = import(&dst, &zip);
        assert_eq!(done["imported_saves"], 2, "{done}");
        let mut got = files_below(&dst.root.join(slot));
        assert_eq!(got.remove("note.txt").as_deref(), Some(&b"MY NOTE"[..]), "what is no save stays");
        assert_eq!(got, [entry("PARAM.SFO", b"NEW-SFO"), entry("SUB/DATA.BIN", b"NEW-DATA")].into());
        for old in [&b"OLD-SFO"[..], b"OLD-EXTRA", b"OLD-SUB"] {
            assert!(backed_up(&dst.root, old), "{}", String::from_utf8_lossy(old));
        }
        assert_eq!(fs::read_dir(dst.root.join(slot).parent().unwrap()).unwrap().count(), 1, "nothing left beside it");
        let again = import(&dst, &zip);
        assert_eq!((&again["imported_saves"], &again["backup"]), (&json!(0), &Value::Null), "{again}");
    }

    /// A save and its clock are one: a save without a clock takes the older clock away, and a clock alone stays out.
    #[test]
    fn a_clock_never_stays_beside_another_save() {
        let dst = rig("bundle-clock", false);
        for (file, bytes) in [("Pokemon.srm", &b"OLD"[..]), ("Pokemon.rtc", b"OLD-CLOCK"), ("Zelda.srm", b"MINE")] {
            put(&dst.root, &format!("roms/gba/{file}"), bytes);
        }
        let zip = bundle(&[("saves/roms/gba/Pokemon.srm", b"NEW"), ("saves/roms/gba/Zelda.rtc", b"THEIR-CLOCK")]);
        let done = import(&dst, &zip);
        assert_eq!((&done["imported_saves"], &done["skipped"]), (&json!(1), &json!(1)), "{done}");
        let gba = dst.root.join("roms/gba");
        assert_eq!(fs::read(gba.join("Pokemon.srm")).unwrap(), b"NEW");
        assert!(!gba.join("Pokemon.rtc").exists() && !gba.join("Zelda.rtc").exists());
        assert_eq!(fs::read(gba.join("Zelda.srm")).unwrap(), b"MINE");
        assert!(backed_up(&dst.root, b"OLD") && backed_up(&dst.root, b"OLD-CLOCK"));
        assert_eq!(import(&dst, &zip)["imported_saves"], 0);
    }

    /// Names that differ in case alone are two saves on the old device: both leave, and both are kept where only one fits.
    #[test]
    fn saves_that_differ_in_case_alone_are_both_kept() {
        let src = rig("bundle-case-src", false);
        let saves = [("Game.srm", &b"UPPER"[..]), ("Game.rtc", b"UPPER-CLOCK"), ("game.srm", b"lower")];
        for (file, bytes) in saves {
            put(&src.root, &format!("roms/gba/{file}"), bytes);
        }
        let zip = export(&src);
        let names: Vec<String> = zip::tests::read_back(&zip).into_iter().map(|(n, _)| n).collect();
        for (file, _) in saves {
            assert!(names.contains(&format!("saves/roms/gba/{file}")), "{file}: {names:?}");
        }
        for (dst, dir) in [(rig("bundle-case-beside", false), "roms/gba"), (rig_own_saves("bundle-case-own"), "saves/gba")] {
            let done = import(&dst, &zip);
            assert_eq!(done["imported_saves"], 3, "{done}");
            let got: BTreeMap<String, Vec<u8>> = files_below(&dst.root.join(dir)).into_iter().filter(|(rel, _)| !rel.ends_with(".gba")).collect();
            let upper_first = got.contains_key("Game.srm");
            let (upper, lower) = if upper_first { ("", "other-saves/") } else { ("other-saves/", "") };
            let want: BTreeMap<String, Vec<u8>> =
                [entry(&format!("{upper}Game.srm"), b"UPPER"), entry(&format!("{upper}Game.rtc"), b"UPPER-CLOCK"), entry(&format!("{lower}game.srm"), b"lower")].into();
            assert_eq!(got, want, "{dir}");
            assert_eq!(import(&dst, &zip)["imported_saves"], 0, "{dir}: a second time nothing changes");
        }
    }

    /// A games folder with a name of its own (`Game Boy Advance (GBA)`) and a saves folder that goes by the system.
    #[test]
    fn a_games_folder_by_another_name_ends_in_the_systems_saves_folder() {
        let dst = rig_own_saves("bundle-long-folder");
        let done = import(&dst, &bundle(&[("saves/roms/Game Boy Advance (GBA)/Metroid.srm", b"FUSION"), ("saves/roms/GBA/Wario.srm", b"WARIO")]));
        assert_eq!(done["imported_saves"], 2, "{done}");
        assert_eq!(files_below(&dst.root.join("saves")), [entry("gba/Metroid.srm", b"FUSION"), entry("gba/Wario.srm", b"WARIO")].into());
    }

    /// A folder that belongs to another user or is locked is like a read-only one: its save is counted, the others arrive.
    #[test]
    fn a_save_whose_folder_is_locked_holds_no_other_up() {
        use std::os::unix::fs::PermissionsExt;
        for (errno, unwritable) in [(libc::EROFS, true), (libc::EACCES, true), (libc::EPERM, true), (libc::ENOSPC, false), (libc::EIO, false)] {
            assert_eq!(is_unwritable(&io::Error::from_raw_os_error(errno)), unwritable, "{errno}");
        }
        let dst = rig("bundle-locked", false);
        let locked = dst.root.join("roms/snes");
        fs::create_dir_all(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        let done = import(&dst, &bundle(&[("saves/roms/gba/A.srm", b"A"), ("saves/roms/snes/B.srm", b"B"), ("saves/roms/snes/sub/C.srm", b"C")]));
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        // Root writes there all the same.
        // SAFETY: geteuid has no preconditions.
        let left = if unsafe { libc::geteuid() } == 0 { 0 } else { 2 };
        assert_eq!((&done["imported_saves"], &done["not_placed"]), (&json!(3 - left), &json!(left)), "{done}");
        assert_eq!(fs::read(dst.root.join("roms/gba/A.srm")).unwrap(), b"A");
        assert_eq!(locked.join("B.srm").exists(), left == 0);
    }

    /// Play history that is off here, or whose switch can't be read, takes nothing in, and a link in the log's place stops the
    /// whole restore before anything is written.
    #[test]
    fn the_play_history_respects_its_switch_and_never_follows_a_link() {
        let log = play_log::encode(&log_of(vec![session(0, 1_760_000_000, 600)]));
        let zip = bundle(&[("saves/roms/gba/New.srm", b"NEW"), ("data/play-log.bin", &log)]);
        for prefs in [r#"{"history":false}"#, "{damaged"] {
            let dst = rig("bundle-history-off", false);
            put(&dst.root, "data/curator.json", prefs.as_bytes());
            let done = import(&dst, &zip);
            assert_eq!((&done["imported_saves"], &done["imported_data"], &done["skipped"]), (&json!(1), &json!(0), &json!(1)), "{prefs}: {done}");
            assert!(!dst.root.join("data/play-log.bin").exists(), "{prefs}");
            // Nor does one leave.
            put(&dst.root, "data/play-log.bin", &log);
            fs::write(dst.root.join("data/curator.json"), r#"{"history":false}"#).unwrap();
            assert!(!zip::tests::read_back(&export(&dst)).iter().any(|(n, _)| n == "data/play-log.bin"));
        }

        // One numbered up to the end is refused before anything is written, too.
        let dst = rig("bundle-history-numbers", false);
        let mut last = log_of(vec![session(0, 1_760_000_000, 600)]);
        last.sessions[0].id = u32::MAX;
        let (cookie, csrf) = dst.pair();
        let bad = bundle(&[("saves/roms/gba/New.srm", b"NEW"), ("data/play-log.bin", &play_log::encode(&last))]);
        assert_eq!(dst.req("POST", "/api/migration/bundle", &[("Cookie", &cookie), ("X-CSRF-Token", &csrf)], &bad).status, 400);
        assert!(!dst.root.join("roms/gba/New.srm").exists());

        let dst = rig("bundle-history-link", false);
        put(&dst.root, "elsewhere.bin", b"SOMEBODY ELSE'S");
        std::os::unix::fs::symlink(dst.root.join("elsewhere.bin"), dst.root.join("data/play-log.bin")).unwrap();
        let (cookie, csrf) = dst.pair();
        let r = dst.req("POST", "/api/migration/bundle", &[("Cookie", &cookie), ("X-CSRF-Token", &csrf)], &zip);
        assert_eq!(r.status, 400, "{}", String::from_utf8_lossy(&r.body));
        assert_eq!(fs::read(dst.root.join("elsewhere.bin")).unwrap(), b"SOMEBODY ELSE'S");
        assert!(!dst.root.join("roms/gba/New.srm").exists());
    }

    /// A restore on this thread, where the failpoints are.
    fn restore_here(dst: &crate::web::tests::Rig, zip: &[u8]) -> (u16, Value) {
        struct NoTailnet;
        impl super::super::api::Tailnet for NoTailnet {
            fn self_node(&self) -> Option<super::super::net::SelfNode> {
                None
            }
            fn whois(&self, _: std::net::SocketAddr) -> Option<super::super::net::Whois> {
                None
            }
        }
        let ctx = Ctx::new(dst.shared.clone(), Roots::under(&dst.root.join("roms")), Box::new(NoTailnet));
        let req = Request { method: "POST".into(), path: "/api/migration/bundle".into(), query: Vec::new(), headers: Vec::new(), content_length: Some(zip.len() as u64) };
        let resp = restore(&ctx, &req, &mut io::BufReader::new(zip));
        let body = match resp.body {
            super::super::http::Body::Bytes(b) => b,
            _ => Vec::new(),
        };
        (resp.status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    /// A key that is in a settings file twice hides its first value from whoever reads it: the file stays behind, and what
    /// leaves is written anew.
    #[test]
    fn a_key_that_is_there_twice_carries_nothing_out() {
        let src = rig("bundle-twice", false);
        put(&src.root, "data/game-settings/gba/Twice.json", br#"{"scaling":"CANARY","scaling":"native"}"#);
        put(&src.root, "data/game-settings/gba/Token.json", br#"{"opt.mgba_accessToken":"CANARY"}"#);
        put(&src.root, "data/game-settings/gba/Good.json", b"{ \"scaling\" :  \"native\" }\n");
        put(&src.root, "data/core-options/gba.json", br#"{"core":"mgba","rom":"/CANARY","rom":"/roms/gba/A.gba","options":[]}"#);
        let zip = export(&src);
        assert!(!String::from_utf8_lossy(&zip).contains("CANARY"));
        let entries = zip::tests::read_back(&zip);
        let settings: Vec<_> = entries.iter().filter(|(n, _)| n.starts_with("data/")).collect();
        assert_eq!(settings.len(), 1, "{settings:?}");
        assert_eq!((settings[0].0.as_str(), settings[0].1.as_slice()), ("data/game-settings/gba/Good.json", &br#"{"scaling":"native"}"#[..]));
    }

    /// The same save with another clock beside it: the bundle has no clock, so the one here goes, into the backup.
    #[test]
    fn a_clock_goes_even_when_the_save_is_the_same() {
        let dst = rig("bundle-same-clock", false);
        put(&dst.root, "roms/gba/Pokemon.srm", b"SAME");
        put(&dst.root, "roms/gba/Pokemon.rtc", b"OLD-CLOCK");
        let zip = bundle(&[("saves/roms/gba/Pokemon.srm", b"SAME")]);
        assert_eq!(import(&dst, &zip)["imported_saves"], 1);
        assert_eq!(fs::read(dst.root.join("roms/gba/Pokemon.srm")).unwrap(), b"SAME");
        assert!(!dst.root.join("roms/gba/Pokemon.rtc").exists() && backed_up(&dst.root, b"OLD-CLOCK"));
        let again = import(&dst, &zip);
        assert_eq!((&again["imported_saves"], &again["backup"]), (&json!(0), &Value::Null), "{again}");
    }

    /// A clock spelled otherwise than its save stays with it, also when two saves differ in case alone; one that could belong
    /// to either goes with neither.
    #[test]
    fn a_clock_spelled_otherwise_stays_with_its_save() {
        let saves = |files: &[&str]| -> BTreeMap<String, Vec<u8>> {
            let all: Vec<(String, Vec<u8>)> = files.iter().map(|f| (format!("saves/roms/gba/{f}"), f.as_bytes().to_vec())).collect();
            let dst = rig("bundle-clock-case", false);
            import(&dst, &bundle(&all.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect::<Vec<_>>()));
            files_below(&dst.root.join("roms/gba")).into_iter().filter(|(rel, _)| !rel.ends_with(".gba")).collect()
        };
        let folder_of = |got: &BTreeMap<String, Vec<u8>>, file: &str| got.iter().find(|(_, b)| b.as_slice() == file.as_bytes()).map(|(rel, _)| rel.rsplit_once('/').map_or(String::new(), |(d, _)| d.to_string()));
        let got = saves(&["Game.srm", "GAME.rtc"]);
        assert_eq!((got.len(), folder_of(&got, "GAME.rtc")), (2, folder_of(&got, "Game.srm")), "{got:?}");
        assert!(got.contains_key("Game.rtc"), "paired clock must use the SRAM stem case on case-sensitive filesystems: {got:?}");
        let got = saves(&["GAME.rtc", "Game.rtc", "Game.srm", "game.srm"]);
        assert_eq!(got.len(), 4, "{got:?}");
        assert_eq!(folder_of(&got, "Game.rtc"), folder_of(&got, "Game.srm"));
        assert_eq!(folder_of(&got, "GAME.rtc"), folder_of(&got, "game.srm"));
        assert_ne!(folder_of(&got, "Game.srm"), folder_of(&got, "game.srm"));
        assert_eq!(saves(&["GAME.rtc", "Game.srm", "game.srm"]).len(), 2);

        // Existing save/clock spelled differently on a case-sensitive filesystem: backup uses the actual on-disk names.
        let dst = rig("bundle-case-backup", false);
        put(&dst.root, "roms/gba/GAME.SRM", b"OLD-SRAM");
        put(&dst.root, "roms/gba/GAME.RTC", b"OLD-RTC");
        let zip = bundle(&[("saves/roms/gba/Game.srm", b"NEW-SRAM"), ("saves/roms/gba/GAME.rtc", b"NEW-RTC")]);
        let res = import(&dst, &zip);
        assert_eq!(res["imported_saves"], 2, "{res}");
        assert!(backed_up(&dst.root, b"OLD-SRAM") && backed_up(&dst.root, b"OLD-RTC"));
        assert_eq!(fs::read(dst.root.join("roms/gba/Game.srm")).unwrap(), b"NEW-SRAM");
        assert_eq!(fs::read(dst.root.join("roms/gba/Game.rtc")).unwrap(), b"NEW-RTC");
    }

    /// Out of a saves folder that names a system as its games folder is called, into the one the games here look in. One that
    /// lies in the system's own folder already comes first.
    #[test]
    fn a_saves_folder_by_another_name_ends_in_the_systems_too() {
        let dst = rig_own_saves("bundle-long-own");
        let zip = zip_of(&[
            entry("manifest.json", br#"{"version":1,"own_saves":true}"#),
            entry("saves/saves/Game Boy Advance (GBA)/Metroid.srm", b"FUSION"),
            entry("saves/saves/Game Boy Advance (GBA)/Wario.srm", b"OTHER"),
            entry("saves/saves/gba/Wario.srm", b"WARIO"),
        ]);
        assert_eq!(import(&dst, &zip)["imported_saves"], 3);
        let want = [entry("gba/Metroid.srm", b"FUSION"), entry("gba/Wario.srm", b"WARIO"), entry("gba/other-saves/Wario.srm", b"OTHER")];
        assert_eq!(files_below(&dst.root.join("saves")), want.into());
        assert_eq!(import(&dst, &zip)["imported_saves"], 0);
    }

    /// When a folder can't be synced the saves are not surely on the card: what was there comes back alone, nothing of the new
    /// ones beside it.
    #[test]
    fn a_failed_sync_brings_the_old_save_back_alone() {
        struct Mend;
        impl Drop for Mend {
            fn drop(&mut self) {
                crate::fsutil::dir_syncs_fail(false);
            }
        }
        let savedata = "roms/psp/PSP/SAVEDATA";
        let olds = [("roms/gba/game.srm".to_string(), &b"OLD"[..]), (format!("{savedata}/ULUS1/PARAM.SFO"), b"OLD-SFO")];
        let cases: [Vec<(&str, &[u8])>; 3] = [
            vec![("saves/roms/gba/Game.srm", b"NEW")],
            vec![("saves/roms/gba/Game.srm", b"NEW"), ("saves/roms/gba/Game.rtc", b"NEW-CLOCK")],
            vec![("saves/roms/psp/PSP/SAVEDATA/ulus1/PARAM.SFO", b"NEW-SFO"), ("saves/roms/psp/PSP/SAVEDATA/ulus1/DATA.BIN", b"NEW-DATA")],
        ];
        for case in cases {
            let dst = rig("bundle-no-sync", false);
            for (rel, bytes) in &olds {
                put(&dst.root, rel, bytes);
            }
            // From the first save on: the backup before it needs a card that syncs.
            let before = |root: &Path| -> BTreeMap<String, Vec<u8>> { files_below(&root.join("roms")).into_iter().filter(|(rel, _)| !rel.starts_with("backup")).collect() };
            let was = before(&dst.root);
            let zip = bundle(&case);
            crate::card_save_import::set_before_publish_hook(Some(Box::new(|| crate::fsutil::dir_syncs_fail(true))));
            let _mend = Mend;
            let (status, _) = restore_here(&dst, &zip);
            crate::fsutil::dir_syncs_fail(false);
            crate::card_save_import::set_before_publish_hook(None);
            assert_eq!(status, 500);
            assert_eq!(before(&dst.root), was, "{case:?}");
        }
    }

    /// The old slot stays in its place until the new one lies complete beside it.
    #[test]
    fn a_psp_slot_is_whole_beside_the_old_one_before_that_moves() {
        let dst = rig("bundle-slot-staged", false);
        let savedata = dst.root.join("roms/psp/PSP/SAVEDATA");
        put(&dst.root, "roms/psp/PSP/SAVEDATA/ULUS1/PARAM.SFO", b"OLD-SFO");
        let zip = bundle(&[("saves/roms/psp/PSP/SAVEDATA/ULUS1/PARAM.SFO", b"NEW-SFO")]);
        // Right before the new one gets its name, when all of it is on the card.
        let seen = std::rc::Rc::new(std::cell::RefCell::new(None));
        let (look, at) = (seen.clone(), savedata.clone());
        crate::card_save_import::set_before_publish_hook(Some(Box::new(move || *look.borrow_mut() = Some(files_below(&at)))));
        assert_eq!(restore_here(&dst, &zip).0, 200);
        crate::card_save_import::set_before_publish_hook(None);
        let seen = seen.borrow_mut().take().expect("the hook ran");
        assert_eq!(seen.get("ULUS1/PARAM.SFO").map(Vec::as_slice), Some(&b"OLD-SFO"[..]), "{seen:?}");
        assert!(seen.iter().any(|(rel, b)| rel.ends_with("/PARAM.SFO") && b == b"NEW-SFO"), "{seen:?}");
        assert_eq!(files_below(&savedata), [entry("ULUS1/PARAM.SFO", b"NEW-SFO")].into(), "nothing left beside it");
    }

    /// A place that turns out read-only only when it is written: counted, the old save intact, and the next one arrives. A real
    /// error still stops the restore.
    #[test]
    fn a_write_refused_as_read_only_holds_no_other_save_up() {
        struct Clear;
        impl Drop for Clear {
            fn drop(&mut self) {
                FAIL_MOVE_ASIDE_TAG.with(|t| *t.borrow_mut() = None);
                FAIL_MOVE_ASIDE_ERRNO.set(libc::EIO);
            }
        }
        let zip = bundle(&[
            ("saves/roms/gba/A.srm", b"A"),
            ("saves/roms/gba/A.rtc", b"A-CLOCK"),
            ("saves/roms/gba/B.eep", b"B"),
            ("saves/roms/psp/PSP/SAVEDATA/ULUS1/PARAM.SFO", b"NEW-SFO"),
        ]);
        for (tag, left) in [("sram", 2), ("rtc", 2), ("slot", 1)] {
            for (errno, goes_on) in [(libc::EROFS, true), (libc::EACCES, true), (libc::EPERM, true), (libc::EIO, false)] {
                let dst = rig("bundle-late-read-only", false);
                put(&dst.root, "roms/gba/A.srm", b"OLD");
                put(&dst.root, "roms/gba/A.rtc", b"OLD-CLOCK");
                put(&dst.root, "roms/psp/PSP/SAVEDATA/ULUS1/PARAM.SFO", b"OLD-SFO");
                let _clear = Clear;
                FAIL_MOVE_ASIDE_TAG.with(|t| *t.borrow_mut() = Some(tag.to_string()));
                FAIL_MOVE_ASIDE_ERRNO.set(errno);
                let (status, done) = restore_here(&dst, &zip);
                assert_eq!(status == 200, goes_on, "{tag} {errno}: {done}");
                let read = |rel: &str| fs::read(dst.root.join("roms").join(rel)).unwrap_or_default();
                if goes_on {
                    assert_eq!((&done["imported_saves"], &done["not_placed"]), (&json!(4 - left), &json!(left)), "{tag} {errno}: {done}");
                    assert_eq!(read("gba/B.eep"), b"B");
                }
                if tag == "slot" {
                    assert_eq!(files_below(&dst.root.join("roms/psp")), [entry("PSP/SAVEDATA/ULUS1/PARAM.SFO", b"OLD-SFO")].into());
                } else {
                    assert_eq!((read("gba/A.srm"), read("gba/A.rtc")), (b"OLD".to_vec(), b"OLD-CLOCK".to_vec()), "{tag} {errno}");
                }
            }
        }
    }

    /// A play history that can't be joined to the one here is refused before a save is touched; one here that is numbered up to
    /// the end is no hindrance.
    #[test]
    fn the_play_history_is_checked_before_a_save_is_written() {
        let theirs = play_log::encode(&log_of(vec![session(0, 1_760_000_000, 600)]));
        let zip = bundle(&[("saves/roms/gba/New.srm", b"NEW"), ("data/play-log.bin", &theirs)]);
        let dst = rig("bundle-history-high", false);
        let mut own = log_of(vec![session(0, 1_770_000_000, 60)]);
        own.sessions[0].id = (1 << 30) - 1;
        put(&dst.root, "data/play-log.bin", &play_log::encode(&own));
        let done = import(&dst, &zip);
        assert_eq!((&done["imported_saves"], &done["imported_data"]), (&json!(1), &json!(1)), "{done}");
        assert_eq!(play_log::read(&dst.root.join("data")).sessions.len(), 2);

        // Each fits on its own, together they are more than a log holds.
        let long = |from: u64| {
            let game = |i: u64| play_log::Game { path: format!("/r/{from}/{i}.gba"), name: "x".into(), system: "gba".into() };
            let sessions = (0..200).map(|i| play_log::Session { emulator: "e".repeat(2000), ..session(i as usize, from + i * 100, 10) }).collect::<Vec<_>>();
            let many = (0..50).flat_map(|k| sessions.iter().cloned().map(move |s| play_log::Session { start: s.start + k * 100_000, ..s })).collect();
            play_log::encode(&play_log::build((0..200).map(game).collect(), many, Vec::new(), Vec::new()))
        };
        let (own, theirs) = (long(1_760_000_000), long(1_780_000_000));
        assert!(play_log::decode(&own).is_ok() && play_log::decode(&theirs).is_ok(), "each is sound");
        let dst = rig("bundle-history-much", false);
        put(&dst.root, "data/play-log.bin", &own);
        let (status, answer) = restore_here(&dst, &bundle(&[("saves/roms/gba/New.srm", b"NEW"), ("data/play-log.bin", &theirs)]));
        assert_eq!(status, 400, "{answer}");
        assert!(!dst.root.join("roms/gba/New.srm").exists());
        assert_eq!(fs::read(dst.root.join("data/play-log.bin")).unwrap(), own);
    }

    /// The saves of a bundle wait for their game like every other writer.
    #[test]
    fn a_bundle_waits_for_a_games_lock() {
        let zip = bundle(&[("saves/roms/gba/A.srm", b"NEW"), ("saves/roms/gba/A.rtc", b"NEW-CLOCK")]);
        let dst = rig("bundle-lock", false);
        put(&dst.root, "roms/gba/A.srm", b"OLD");
        let roms = dst.root.join("roms");
        crate::moments::tests::locks::waits("bundle", &outside::data_dir(), &roms.join("savestates/gba/A"), &[&roms.join("gba")], &mut || restore_here(&dst, &zip).0 == 200);
        assert_eq!(fs::read(roms.join("gba/A.srm")).unwrap(), b"NEW");
        // On the memory stick no single game is known: nothing to wait for.
        assert_eq!(restore_here(&dst, &bundle(&[("saves/roms/psp/PSP/SAVEDATA/ULUS1/DATA.BIN", b"D"), ("saves/roms/psp/PSP/SAVEDATA/ULUS1/PARAM.SFO", b"S")])).0, 200);
    }

    /// Only what was copied away is replaced: a save written since then, as long as before, stays.
    #[test]
    fn a_save_written_after_its_copy_is_not_replaced() {
        for name in ["A.srm", "A.rtc"] {
            let dst = rig("bundle-drift", false);
            put(&dst.root, "roms/gba/A.srm", b"OLD");
            put(&dst.root, "roms/gba/A.rtc", b"OLD-CLOCK");
            let zip = bundle(&[("saves/roms/gba/A.srm", b"NEW"), ("saves/roms/gba/A.rtc", b"NEW-CLOCK")]);
            let at = dst.root.join("roms/gba").join(name);
            let later = fs::read(&at).unwrap().to_ascii_lowercase();
            let (to, bytes, time) = (at.clone(), later.clone(), fs::metadata(&at).unwrap().modified().unwrap());
            AFTER_COPY.with(|t| {
                *t.borrow_mut() = Some(Box::new(move || {
                    fs::write(&to, bytes).unwrap();
                    fs::File::options().write(true).open(&to).unwrap().set_modified(time).unwrap();
                }))
            });
            let (status, answer) = restore_here(&dst, &zip);
            assert_ne!(status, 200, "{name}: {answer}");
            assert_eq!(fs::read(&at).unwrap(), later, "{name}");
            let other = if name == "A.srm" { ("A.rtc", &b"OLD-CLOCK"[..]) } else { ("A.srm", &b"OLD"[..]) };
            assert_eq!(fs::read(dst.root.join("roms/gba").join(other.0)).unwrap(), other.1, "{name}: the pair stays one");
        }
    }
}
