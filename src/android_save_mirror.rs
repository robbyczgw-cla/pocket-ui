//! Visible Android save mirror (`pocket-ui/` on internal storage or a removable card)
//! with read-safe snapshots of standalone Android emulator saves.
//!
//! Android keeps an app's private files inside `getFilesDir()` and deletes them when the
//! app is uninstalled. Rather than moving the live save directory out of private storage
//! (which risks slow FUSE I/O, mid-play lock failures, or sudden card removal), pocket-ui
//! mirrors saves, save states, and central settings atomically into a visible `pocket-ui/`
//! folder that survives uninstalls, works with Syncthing and PC backups, and restores
//! cleanly on a fresh install or a new handheld.
//!
//! Standalone Android emulators (Dolphin, DuckStation, PPSSPP, NetherSX2 / AetherSX2,
//! Azahar / Citra) keep their own visible folders on shared storage. Read-safe snapshots
//! copy those saves into `pocket-ui/standalone-saves/<emulator>/` without locking or
//! modifying the emulator's own files.

use crate::moments::outside;
use crate::save_transfer::{files_under, is_key, is_psp_system, is_scrap, written_ms, GameEntry, Known, FOLDERS};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Top-level visible mirror folder name on the chosen Android storage volume.
pub const FOLDER: &str = "pocket-ui";
/// Manifest inside the visible mirror folder.
pub const MANIFEST: &str = "mirror.json";
/// Saved base state inside private app files (`getFilesDir()`).
pub const STATE_FILE: &str = "save-mirror-state.json";
/// User mirror preferences inside handheld view data (`files/handheld/`).
pub const PREFS_FILE: &str = "save-mirror.json";
/// Subfolder under `pocket-ui/` for central settings.
pub const SETTINGS_DIR: &str = "settings";
/// Subfolder under `pocket-ui/settings/` for app-level files from `getFilesDir()`.
pub const APP_SETTINGS_SUBDIR: &str = "app";
/// Subfolder under `pocket-ui/` for read-safe standalone emulator snapshots.
pub const STANDALONE_DIR: &str = "standalone-saves";
/// Subfolder under `pocket-ui/` for files a pass replaced that it had not written itself, one dated folder per pass:
/// `earlier-saves/2026-12-21_1704/saves/<key>/Zelda.srm`. Never mirrored, restored or cleared by pocket-ui.
pub const EARLIER_DIR: &str = "earlier-saves";
/// Volume id for internal shared storage (`/storage/emulated/0`).
pub const INTERNAL_VOLUME: &str = "internal";
/// Current manifest format version.
pub const FORMAT: u32 = 1;

const MAX_MIRROR_FILES: usize = 20_000;
const MAX_SETTINGS_DEPTH: usize = 6;
const MAX_STANDALONE_DEPTH: usize = 16;
const MAX_STANDALONE_FILES: usize = 20_000;
/// Bounds standalone snapshots so accidental ROM/ISO images are never copied.
const MAX_STANDALONE_FILE_BYTES: u64 = 128 * 1024 * 1024;

/// The files directly in the handheld view data that are mirrored: [`VIEW_SETTINGS_FILES`] and the smart shelves with exclusions.
/// These are not in that list because it is also what a Web Companion move carries as files (`migration_data`), and an older
/// version refuses a move with a file it doesn't know.
fn mirrored_files() -> impl Iterator<Item = &'static str> {
    VIEW_SETTINGS_FILES.iter().copied().chain([crate::curator::store::FILE])
}

/// Allowlisted central settings files under handheld view data (`files/handheld/`).
/// Tokens, passwords, and caches are excluded by design.
pub const VIEW_SETTINGS_FILES: &[&str] = &[
    "settings.json",
    "sounds.json",
    "haptics.json",
    "curator.json",
    "shelf_space.json",
    "softpatches.json",
    "controllers.json",
    "fallback.json",
    "library.json",
    "favorites.json",
    "recents.json",
];

/// Allowlisted settings directories under handheld view data (`files/handheld/`).
pub const VIEW_SETTINGS_DIRS: &[&str] = &["game-settings", "core-options", "cheats"];

/// Allowlisted app-level settings files under `getFilesDir()`.
pub const APP_SETTINGS_FILES: &[&str] = &["launcher.json"];

/// Known standalone Android emulator save sources.
#[derive(Clone, Copy, Debug)]
pub struct StandaloneEmulator {
    /// Subdirectory name under `pocket-ui/standalone-saves/<id>/`.
    pub id: &'static str,
    /// Human-readable display name.
    pub label: &'static str,
    /// Candidate base directories relative to a storage volume root (checked case-insensitively).
    pub base_dirs: &'static [&'static str],
    /// Save subdirectories inside each base directory (checked case-insensitively).
    pub save_subdirs: &'static [&'static str],
    /// Directory names skipped inside save subdirs (for example Wii system IOS or 3DS installed CIA content).
    pub skip_dirs: &'static [&'static str],
}

pub const STANDALONE_EMULATORS: &[StandaloneEmulator] = &[
    StandaloneEmulator {
        id: "dolphin",
        label: "Dolphin (GC/Wii)",
        base_dirs: &[
            "dolphin-emu",
            "Dolphin",
            "Android/data/org.dolphinemu.dolphinemu/files",
        ],
        save_subdirs: &["GC", "Wii/title", "StateSaves"],
        skip_dirs: &["00000001"],
    },
    StandaloneEmulator {
        id: "duckstation",
        label: "DuckStation (PS1)",
        base_dirs: &[
            "duckstation",
            "DuckStation",
            "Android/data/com.github.stenzek.duckstation/files",
        ],
        save_subdirs: &["memcards", "savestates"],
        skip_dirs: &[],
    },
    StandaloneEmulator {
        id: "ppsspp",
        label: "PPSSPP (PSP)",
        base_dirs: &[
            "PSP",
            "PPSSPP/PSP",
            "Android/data/org.ppsspp.ppsspp/files/PSP",
            "Android/data/org.ppsspp.ppssppgold/files/PSP",
        ],
        save_subdirs: &["SAVEDATA", "PPSSPP_STATE"],
        skip_dirs: &[],
    },
    StandaloneEmulator {
        id: "nethersx2",
        label: "NetherSX2 / AetherSX2 (PS2)",
        base_dirs: &[
            "NetherSX2",
            "AetherSX2",
            "Android/data/xyz.aethersx2.android/files",
            "Android/data/xyz.nethersx2.android/files",
            "Android/data/xyz.aethersx2.tturnip/files",
            "Android/data/xyz.aethersx2.cturnip/files",
        ],
        save_subdirs: &["memcards", "sstates"],
        skip_dirs: &[],
    },
    StandaloneEmulator {
        id: "armsx2",
        label: "ARMSX2 (PS2)",
        base_dirs: &[
            "ARMSX2",
            "armsx2",
            "Android/data/com.armsx2/files",
            "Android/data/come.nanodata.armsx2/files",
            "Android/data/com.armsx2.nightly/files",
        ],
        save_subdirs: &["memcards", "sstates"],
        skip_dirs: &[],
    },
    StandaloneEmulator {
        id: "azahar",
        label: "Azahar / Citra (3DS)",
        base_dirs: &[
            "Azahar",
            "Lime3DS",
            "citra-emu",
            "Citra",
            "Android/data/org.azahar_emu.azahar/files",
            "Android/data/io.github.lime3ds.android/files",
            "Android/data/io.github.azaharplus.android/files",
        ],
        save_subdirs: &["sdmc/Nintendo 3DS", "states"],
        skip_dirs: &["content"],
    },
];

/// User configuration for the visible Android save mirror.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub enabled: bool,
    /// `"internal"` or an external storage volume id (such as `"1234-ABCD"`).
    pub volume: String,
    /// Mirror visible standalone emulator saves into `pocket-ui/standalone-saves/`.
    pub standalone: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            enabled: true,
            volume: INTERNAL_VOLUME.to_string(),
            standalone: true,
        }
    }
}

impl Prefs {
    pub fn load(view_data: &Path) -> Self {
        crate::fsutil::read_json_or_backup(&view_data.join(PREFS_FILE)).unwrap_or_default()
    }

    pub fn save(&self, view_data: &Path) -> io::Result<()> {
        crate::fsutil::write_json(&view_data.join(PREFS_FILE), self)
    }
}

/// One storage volume under `/storage` that can host a visible `pocket-ui/` mirror folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageTarget {
    /// `"internal"` or the volume directory name under `/storage`.
    pub id: String,
    /// Label shown in Settings (`"Internal storage"` or `"Storage card (<id>)"`).
    pub label: String,
    /// Root path of the volume (for example `/storage/emulated/0`).
    pub root: PathBuf,
    /// Mirror directory path (`<root>/pocket-ui`).
    pub mirror_dir: PathBuf,
}

/// Returns every usable Android storage volume under `storage_root` (`/storage`):
/// internal shared storage first, followed by removable cards in sorted order.
/// Skips Android's `self` link, symlinks, and ROCKNIX dual-boot partitions.
pub fn storage_targets(storage_root: &Path) -> Vec<StorageTarget> {
    storage_targets_with(storage_root, &crate::android_volumes::reported())
}

/// [`storage_targets`] with the removable volumes Android `reported`.
pub fn storage_targets_with(storage_root: &Path, reported: &[PathBuf]) -> Vec<StorageTarget> {
    let mut out = Vec::new();
    let emulated = storage_root.join("emulated");
    let internal = emulated.join("0");
    if is_real_dir(&emulated) && is_real_dir(&internal) {
        out.push(StorageTarget {
            id: INTERNAL_VOLUME.to_string(),
            label: "Internal storage".to_string(),
            mirror_dir: internal.join(FOLDER),
            root: internal,
        });
    }
    let cards = crate::android_volumes::merged(storage_root, reported)
        .into_iter()
        .filter_map(|root| Some((crate::android_volumes::id(storage_root, &root)?, root)));
    for (name, path) in cards {
        out.push(StorageTarget {
            label: format!("Storage card ({name})"),
            mirror_dir: path.join(FOLDER),
            id: name,
            root: path,
        });
    }
    out
}

/// Resolves the target selected by `prefs` among the discovered `targets`.
pub fn resolve_target<'a>(prefs: &Prefs, targets: &'a [StorageTarget]) -> Option<&'a StorageTarget> {
    if !prefs.enabled {
        return None;
    }
    targets.iter().find(|t| t.id == prefs.volume)
}

/// Metadata recorded per file in `mirror.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MirrorFileEntry {
    pub ms: u64,
    pub size: u64,
    pub sha: String,
}

/// Per-emulator snapshot summary inside `mirror.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct StandaloneSummary {
    pub label: String,
    pub files: usize,
    pub bytes: u64,
    pub updated: u64,
}

/// Manifest written atomically to `<mirror>/mirror.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MirrorManifest {
    pub format: u32,
    pub app: String,
    pub updated: u64,
    pub games: Vec<GameEntry>,
    pub files: BTreeMap<String, MirrorFileEntry>,
    pub standalone: BTreeMap<String, StandaloneSummary>,
}

impl MirrorManifest {
    pub fn load(mirror_dir: &Path) -> Result<Option<Self>, String> {
        let path = mirror_dir.join(MANIFEST);
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err("The pocket-ui/ folder manifest could not be read.".to_string());
        }
        let file = open_regular_nofollow(&path).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        file.take(16 * 1024 * 1024).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        let manifest: MirrorManifest = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if manifest.app != "pocket-ui" || manifest.format == 0 {
            return Err("The pocket-ui/ folder manifest could not be read.".to_string());
        }
        if manifest.format > FORMAT {
            return Err("This mirror folder was made by a newer pocket-ui. Update the app first.".to_string());
        }
        Ok(Some(manifest))
    }
}

/// Last agreed file state recorded in private app storage (`save-mirror-state.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BaseEntry {
    pub src_ms: u64,
    pub dst_ms: u64,
    pub size: u64,
    pub sha: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MirrorState {
    pub mirror_dir: String,
    pub last_updated: u64,
    pub files: BTreeMap<String, BaseEntry>,
    pub standalone_emulators: Vec<String>,
}

impl MirrorState {
    pub fn load(app_files: &Path) -> Self {
        crate::fsutil::read_json_or_backup(&app_files.join(STATE_FILE)).unwrap_or_default()
    }

    pub fn save(&self, app_files: &Path) -> io::Result<()> {
        crate::fsutil::write_json(&app_files.join(STATE_FILE), self)
    }
}

/// Summary of an existing mirror folder discovered on storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedMirror {
    pub target: StorageTarget,
    pub games: usize,
    pub standalone_emulators: Vec<String>,
    pub has_settings: bool,
    pub updated: u64,
}

/// Said after a pass that put earlier files aside.
pub const EARLIER_KEPT: &str = "Earlier versions are kept in pocket-ui/earlier-saves/.";

/// Outcome of a mirror or restore pass.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub copied_files: usize,
    pub unchanged_files: usize,
    pub bytes: u64,
    pub mirrored_games: usize,
    pub restored_games: usize,
    pub settings_files: usize,
    pub standalone_emulators: Vec<String>,
    pub standalone_files: usize,
    pub preserved_newer: usize,
    pub conflicts: Vec<String>,
    /// Files copied to `earlier-saves/` before a newer one took their place.
    pub kept_earlier: usize,
    /// Games left as they are on this device because they already have saves here (`restore_on_first_access`).
    pub held_games: usize,
    pub symlinks_blocked: usize,
    pub corrupt_skipped: usize,
    pub busy: usize,
    pub failed: usize,
    pub paused: bool,
    pub error: Option<String>,
}

impl Report {
    /// Human-readable status sentence for a mirror pass (English; translated in UI tables).
    pub fn mirror_sentence(&self) -> String {
        if let Some(err) = &self.error {
            return err.clone();
        }
        let mut lines = Vec::new();
        if self.copied_files > 0 {
            if self.mirrored_games == 1 {
                lines.push("Mirrored saves for 1 game to pocket-ui/.".to_string());
            } else if self.mirrored_games > 1 {
                lines.push(format!("Mirrored saves for {} games to pocket-ui/.", self.mirrored_games));
            } else {
                lines.push("Updated pocket-ui/ mirror folder.".to_string());
            }
        } else if self.preserved_newer == 0 && self.conflicts.is_empty() && self.failed == 0 {
            lines.push("Your pocket-ui/ folder is already up to date.".to_string());
        }
        if !self.standalone_emulators.is_empty() {
            if self.standalone_emulators.len() == 1 {
                lines.push("Protected standalone saves for 1 emulator app.".to_string());
            } else {
                lines.push(format!("Protected standalone saves for {} emulator apps.", self.standalone_emulators.len()));
            }
        }
        let skipped = self.preserved_newer + self.conflicts.len();
        if skipped == 1 {
            lines.push("Kept 1 newer or conflicting file in pocket-ui/ untouched.".to_string());
        } else if skipped > 1 {
            lines.push(format!("Kept {skipped} newer or conflicting files in pocket-ui/ untouched."));
        }
        if self.kept_earlier > 0 {
            lines.push(EARLIER_KEPT.to_string());
        }
        if self.failed > 0 {
            lines.push("Some files could not be mirrored. Check storage space and permissions.".to_string());
        }
        lines.join("\n")
    }

    /// Human-readable status sentence for a restore pass (English; translated in UI tables).
    pub fn restore_sentence(&self) -> String {
        if let Some(err) = &self.error {
            return err.clone();
        }
        let mut lines = Vec::new();
        if self.restored_games == 1 {
            lines.push("Restored saves for 1 game from pocket-ui/.".to_string());
        } else if self.restored_games > 1 {
            lines.push(format!("Restored saves for {} games from pocket-ui/.", self.restored_games));
        }
        if self.settings_files > 0 {
            lines.push("Restored pocket-ui settings from pocket-ui/.".to_string());
        }
        let skipped = self.preserved_newer + self.conflicts.len();
        if skipped == 1 {
            lines.push("Kept 1 newer or conflicting file on this device untouched.".to_string());
        } else if skipped > 1 {
            lines.push(format!("Kept {skipped} newer or conflicting files on this device untouched."));
        }
        if self.kept_earlier > 0 {
            lines.push(EARLIER_KEPT.to_string());
        }
        if lines.is_empty() {
            if self.corrupt_skipped > 0 || self.failed > 0 {
                lines.push("Some files in pocket-ui/ could not be restored. Existing saves were kept.".to_string());
            } else {
                lines.push("Everything from pocket-ui/ is already on this device.".to_string());
            }
        }
        lines.join("\n")
    }
}

/// Result of an automatic fresh-install startup restore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartupRestore {
    pub target: StorageTarget,
    pub report: Report,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStamp {
    ms: u64,
    size: u64,
    sha: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CopyDecision {
    Copy,
    InSync,
    PreserveNewer,
    Conflict,
}

/// Core conflict-protection decision: never overwrite a newer file or a three-way conflict. `Copy` over a file that is not
/// the one of the last agreed pass goes through [`Earlier::keep`] first.
fn decide_copy(src: &FileStamp, dst: Option<&FileStamp>, base: Option<&BaseEntry>) -> CopyDecision {
    let Some(dst) = dst else {
        return CopyDecision::Copy;
    };
    if src.sha == dst.sha {
        return CopyDecision::InSync;
    }
    if dst.ms > src.ms {
        return CopyDecision::PreserveNewer;
    }
    if let Some(base) = base {
        let src_changed = src.sha != base.sha;
        let dst_changed = dst.sha != base.sha;
        if src_changed && dst_changed {
            return CopyDecision::Conflict;
        }
        if dst.ms == src.ms {
            return if !dst_changed && src_changed {
                CopyDecision::Copy
            } else {
                CopyDecision::Conflict
            };
        }
        return CopyDecision::Copy;
    }
    if dst.ms == src.ms {
        return CopyDecision::Conflict;
    }
    CopyDecision::Copy
}

// ---- Low-level symlink-safe & atomic filesystem primitives ---------------------------------------------------------

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
static MIRROR_SERIAL: Mutex<()> = Mutex::new(());

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir())
}

/// Opens a regular file without following symlinks on the final component.
fn open_regular_nofollow(path: &Path) -> io::Result<File> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let file = opts.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"));
    }
    Ok(file)
}

/// Validates a relative path under a mirror or data directory (plain components only).
fn valid_rel_path(rel: &str, max_depth: usize) -> bool {
    if rel.is_empty() || rel.len() > 1024 || rel.contains(['\\', '\0']) {
        return false;
    }
    let parts: Vec<&str> = rel.split('/').collect();
    if parts.is_empty() || parts.len() > max_depth {
        return false;
    }
    parts
        .iter()
        .all(|p| !p.is_empty() && *p != "." && *p != ".." && !is_mirror_scrap(p))
}

/// Temporary, partial, or database lock/journal files that must never be snapshotted.
fn is_mirror_scrap(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    is_scrap(&lower)
        || lower.ends_with(".lock")
        || lower.ends_with(".lck")
        || lower.ends_with("-journal")
        || lower.ends_with("-wal")
        || lower.ends_with("-shm")
}

/// Ensures `root` and every component of `rel_parent` below `root` exist as real directories
/// with zero symlinks anywhere in the chain.
fn ensure_real_dir_chain(root: &Path, rel_parent: &Path) -> io::Result<()> {
    match fs::symlink_metadata(root) {
        Ok(m) if m.file_type().is_symlink() => {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "symlink at root"));
        }
        Ok(m) if m.is_dir() => {}
        Ok(_) => {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "root is not a directory"));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // Ensure parent exists and is not a symlink before creating `root`.
            if let Some(parent) = root.parent().filter(|p| !p.as_os_str().is_empty()) {
                if fs::symlink_metadata(parent).is_ok_and(|m| m.file_type().is_symlink()) {
                    return Err(io::Error::new(io::ErrorKind::PermissionDenied, "symlink parent"));
                }
            }
            fs::create_dir_all(root)?;
            if fs::symlink_metadata(root)?.file_type().is_symlink() {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "symlink at root"));
            }
        }
        Err(e) => return Err(e),
    }

    let mut cur = root.to_path_buf();
    for comp in rel_parent.components() {
        let Component::Normal(part) = comp else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid path component"));
        };
        cur.push(part);
        match fs::symlink_metadata(&cur) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "symlink directory"));
            }
            Ok(m) if m.is_dir() => {}
            Ok(_) => {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "file in place of directory"));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&cur)?;
                if fs::symlink_metadata(&cur)?.file_type().is_symlink() {
                    return Err(io::Error::new(io::ErrorKind::PermissionDenied, "symlink directory"));
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Checks that no component from `root` down to `rel` is a symlink.
fn has_symlink_in_chain(root: &Path, rel: &Path) -> bool {
    if fs::symlink_metadata(root).is_ok_and(|m| m.file_type().is_symlink()) {
        return true;
    }
    let mut cur = root.to_path_buf();
    for comp in rel.components() {
        let Component::Normal(part) = comp else {
            return true;
        };
        cur.push(part);
        if fs::symlink_metadata(&cur).is_ok_and(|m| m.file_type().is_symlink()) {
            return true;
        }
    }
    false
}

/// Creates a unique exclusive temporary file beside `target` with `O_CREAT | O_EXCL | O_NOFOLLOW`.
fn create_temp_beside(target: &Path) -> io::Result<(PathBuf, File)> {
    let mut last = io::Error::from(io::ErrorKind::AlreadyExists);
    let base_name = target.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    for _ in 0..16 {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut tmp_name = base_name.clone();
        tmp_name.push(format!(".{}-{seq}.tmp", std::process::id()));
        let tmp = target.with_file_name(tmp_name);
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        }
        match opts.open(&tmp) {
            Ok(file) => return Ok((tmp, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

/// Best-effort directory fsync after atomic rename (tolerates EINVAL on FUSE/FAT).
fn sync_dir_best_effort(dir: &Path) {
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
}

fn sha256_nofollow(path: &Path) -> io::Result<String> {
    use sha2::{Digest, Sha256};
    let mut file = open_regular_nofollow(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn stamp_nofollow(path: &Path) -> io::Result<FileStamp> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "symlink or non-regular file"));
    }
    let ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64);
    let sha = sha256_nofollow(path)?;
    Ok(FileStamp {
        ms,
        size: meta.len(),
        sha,
    })
}

fn stat_ms_size_nofollow(path: &Path) -> io::Result<(u64, u64, SystemTime)> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "symlink or non-regular file"));
    }
    let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
    let ms = mtime
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    Ok((ms, meta.len(), mtime))
}

#[derive(Debug)]
enum AtomicCopyError {
    SymlinkBlocked,
    SourceChanged,
    HashMismatch,
    Io(io::Error),
}

/// Atomically copies `src` into `dst_root/rel` via temp file + `set_modified` + `fsync` + `rename`.
/// Rejects symlinks anywhere on the source or destination path, rejects torn reads when `src`
/// changes mid-copy, and optionally verifies the copied bytes against `expected_sha`.
fn copy_atomic_nofollow(
    src: &Path,
    dst_root: &Path,
    rel: &Path,
    expected_sha: Option<&str>,
) -> Result<(FileStamp, u64), AtomicCopyError> {
    use sha2::{Digest, Sha256};

    let (before_ms, before_size, before_mtime) = stat_ms_size_nofollow(src).map_err(|e| {
        if e.kind() == io::ErrorKind::PermissionDenied {
            AtomicCopyError::SymlinkBlocked
        } else {
            AtomicCopyError::Io(e)
        }
    })?;
    if has_symlink_in_chain(dst_root, rel) {
        return Err(AtomicCopyError::SymlinkBlocked);
    }
    let rel_parent = rel.parent().unwrap_or_else(|| Path::new(""));
    ensure_real_dir_chain(dst_root, rel_parent).map_err(|e| {
        if e.kind() == io::ErrorKind::PermissionDenied {
            AtomicCopyError::SymlinkBlocked
        } else {
            AtomicCopyError::Io(e)
        }
    })?;

    let dst = dst_root.join(rel);
    if let Ok(meta) = fs::symlink_metadata(&dst) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(AtomicCopyError::SymlinkBlocked);
        }
    }

    let mut reader = open_regular_nofollow(src).map_err(|e| {
        if e.kind() == io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(libc::ELOOP) {
            AtomicCopyError::SymlinkBlocked
        } else {
            AtomicCopyError::Io(e)
        }
    })?;
    let (tmp_path, mut tmp_file) = create_temp_beside(&dst).map_err(AtomicCopyError::Io)?;

    let write_result = (|| -> Result<(String, u64), AtomicCopyError> {
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 65_536];
        let mut total = 0u64;
        loop {
            let n = reader.read(&mut buf).map_err(AtomicCopyError::Io)?;
            if n == 0 {
                break;
            }
            tmp_file.write_all(&buf[..n]).map_err(AtomicCopyError::Io)?;
            hasher.update(&buf[..n]);
            total += n as u64;
        }
        drop(reader);
        #[cfg(test)]
        if let Some(hook) = take_mid_copy_hook() {
            hook(src);
        }
        // Verify source did not mutate while reading (read-safe snapshot invariant).
        let (after_ms, after_size, _) = stat_ms_size_nofollow(src).map_err(|_| AtomicCopyError::SourceChanged)?;
        if after_ms != before_ms || after_size != before_size || total != before_size {
            return Err(AtomicCopyError::SourceChanged);
        }
        let sha: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if let Some(want) = expected_sha {
            if sha != want {
                return Err(AtomicCopyError::HashMismatch);
            }
        }
        // Preserve timestamp before fsync + rename so the file is visible with its final mtime atomically.
        let _ = tmp_file.set_modified(before_mtime);
        tmp_file.sync_all().map_err(AtomicCopyError::Io)?;
        drop(tmp_file);
        // Final symlink check on destination before atomic rename.
        if fs::symlink_metadata(&dst).is_ok_and(|m| m.file_type().is_symlink() || !m.is_file()) {
            return Err(AtomicCopyError::SymlinkBlocked);
        }
        fs::rename(&tmp_path, &dst).map_err(AtomicCopyError::Io)?;
        if let Some(parent) = dst.parent() {
            sync_dir_best_effort(parent);
        }
        Ok((sha, total))
    })();

    match write_result {
        Ok((sha, size)) => {
            let dst_ms = written_ms(&dst);
            Ok((
                FileStamp {
                    ms: before_ms,
                    size,
                    sha,
                },
                dst_ms,
            ))
        }
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            Err(err)
        }
    }
}

/// Atomically writes `bytes` to `dst_root/rel` without following symlinks anywhere in the path.
fn write_bytes_atomic_nofollow(dst_root: &Path, rel: &Path, bytes: &[u8]) -> Result<(), AtomicCopyError> {
    if has_symlink_in_chain(dst_root, rel) {
        return Err(AtomicCopyError::SymlinkBlocked);
    }
    let rel_parent = rel.parent().unwrap_or_else(|| Path::new(""));
    ensure_real_dir_chain(dst_root, rel_parent).map_err(|e| {
        if e.kind() == io::ErrorKind::PermissionDenied {
            AtomicCopyError::SymlinkBlocked
        } else {
            AtomicCopyError::Io(e)
        }
    })?;
    let dst = dst_root.join(rel);
    if fs::symlink_metadata(&dst).is_ok_and(|m| m.file_type().is_symlink() || !m.is_file()) {
        return Err(AtomicCopyError::SymlinkBlocked);
    }
    let (tmp_path, mut tmp_file) = create_temp_beside(&dst).map_err(AtomicCopyError::Io)?;
    let done = (|| -> io::Result<()> {
        tmp_file.write_all(bytes)?;
        tmp_file.sync_all()?;
        drop(tmp_file);
        if fs::symlink_metadata(&dst).is_ok_and(|m| m.file_type().is_symlink() || !m.is_file()) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "symlink destination"));
        }
        fs::rename(&tmp_path, &dst)?;
        if let Some(parent) = dst.parent() {
            sync_dir_best_effort(parent);
        }
        Ok(())
    })();
    if let Err(e) = done {
        let _ = fs::remove_file(&tmp_path);
        return Err(if e.kind() == io::ErrorKind::PermissionDenied {
            AtomicCopyError::SymlinkBlocked
        } else {
            AtomicCopyError::Io(e)
        });
    }
    Ok(())
}

/// Where one pass puts the files it is about to replace without having written them: after a reinstall the app no longer
/// knows what it mirrored, and the older of two different saves can be the one with all the progress.
struct Earlier<'a> {
    mirror_dir: &'a Path,
    now: u64,
    /// This pass's dated folder, named with the first file that goes in.
    dir: std::cell::OnceCell<String>,
}

impl<'a> Earlier<'a> {
    fn new(mirror_dir: &'a Path, now: u64) -> Self {
        Self { mirror_dir, now, dir: std::cell::OnceCell::new() }
    }

    /// Copies `file` to `earlier-saves/<date>/<rel>` with its time. True only when the copy is whole and holds exactly
    /// `stamp`'s bytes, and `file` is still that file: only then may it be replaced.
    fn keep(&self, file: &Path, rel: &str, stamp: &FileStamp) -> bool {
        let dir = self.dir.get_or_init(|| {
            let dir = crate::backup::folder_name(&self.mirror_dir.join(EARLIER_DIR), self.now);
            dir.file_name().unwrap_or_default().to_string_lossy().into_owned()
        });
        let to = format!("{EARLIER_DIR}/{dir}/{rel}");
        if let Err(e) = copy_atomic_nofollow(file, self.mirror_dir, Path::new(&to), Some(&stamp.sha)) {
            eprintln!("android_save_mirror: {rel} stays, no copy of it could be made: {e:?}");
            return false;
        }
        stat_ms_size_nofollow(file).is_ok_and(|(ms, size, _)| ms == stamp.ms && size == stamp.size)
    }
}

// ---- Collecting files safely (no symlink traversal) ----------------------------------------------------------------

/// Collects regular files under `dir`, skipping symlinks, scrap files, excluded directory names,
/// and files over `max_file_bytes`. Returns `(rel_parts, abs_path)` and the count of skipped symlinks.
fn walk_regular_files(
    dir: &Path,
    skip_dirs: &[&str],
    max_depth: usize,
    max_files: usize,
    max_file_bytes: u64,
    parts: &mut Vec<String>,
    found: &mut Vec<(Vec<String>, PathBuf)>,
    symlinks_blocked: &mut usize,
) {
    if parts.len() >= max_depth || found.len() >= max_files {
        return;
    }
    if fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
        *symlinks_blocked += 1;
        return;
    }
    let Ok(read) = fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = read.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if found.len() >= max_files {
            break;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else { continue };
        // Before anything is entered: a game's private files and their folder say nothing to anybody else.
        // Nor do a PSP's own fonts and textures, wherever a memory stick is copied from or to.
        if outside::stays_here(&entry.file_name()) || is_psp_system(parts, &name) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        if meta.file_type().is_symlink() {
            *symlinks_blocked += 1;
            continue;
        }
        if meta.is_dir() {
            if skip_dirs.iter().any(|s| s.eq_ignore_ascii_case(&name)) {
                continue;
            }
            parts.push(name);
            walk_regular_files(
                &path,
                skip_dirs,
                max_depth,
                max_files,
                max_file_bytes,
                parts,
                found,
                symlinks_blocked,
            );
            parts.pop();
        } else if meta.is_file() && !is_mirror_scrap(&name) && meta.len() <= max_file_bytes {
            let mut all = parts.clone();
            all.push(name);
            found.push((all, path));
        }
    }
}

/// Checks whether a relative path under `settings/` is in the strict settings allowlist.
pub fn is_allowed_setting_rel(rel: &str) -> bool {
    if !valid_rel_path(rel, MAX_SETTINGS_DEPTH + 2) {
        return false;
    }
    if let Some(app_file) = rel.strip_prefix(&format!("{APP_SETTINGS_SUBDIR}/")) {
        return !app_file.contains('/') && APP_SETTINGS_FILES.contains(&app_file);
    }
    let mut parts = rel.split('/');
    let first = parts.next().unwrap_or("");
    match parts.next() {
        None => mirrored_files().any(|file| file == first),
        // A download lying in a settings folder (Android's cheat database `cheats/cht.pack`, its description and
        // leftovers) is no setting: never mirrored, never restored, the same rule as a settings backup.
        Some(_) => VIEW_SETTINGS_DIRS.contains(&first) && !crate::backup::downloaded(rel),
    }
}

/// Collects allowlisted central settings files from `view_data` and `app_files`.
/// Returns `(mirror_rel_under_pocket_ui, source_path)`.
fn collect_settings(
    app_files: &Path,
    view_data: &Path,
    symlinks_blocked: &mut usize,
) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for file in mirrored_files() {
        let path = view_data.join(file);
        match fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_symlink() => *symlinks_blocked += 1,
            Ok(m) if m.is_file() => out.push((format!("{SETTINGS_DIR}/{file}"), path)),
            _ => {}
        }
    }
    for dir_name in VIEW_SETTINGS_DIRS {
        let dir = view_data.join(dir_name);
        if fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
            *symlinks_blocked += 1;
            continue;
        }
        if !dir.is_dir() {
            continue;
        }
        let mut found = Vec::new();
        walk_regular_files(
            &dir,
            &[],
            MAX_SETTINGS_DEPTH,
            1024,
            8 * 1024 * 1024,
            &mut Vec::new(),
            &mut found,
            symlinks_blocked,
        );
        for (parts, path) in found {
            let rel = format!("{dir_name}/{}", parts.join("/"));
            if is_allowed_setting_rel(&rel) {
                out.push((format!("{SETTINGS_DIR}/{rel}"), path));
            }
        }
    }
    for file in APP_SETTINGS_FILES {
        let path = app_files.join(file);
        match fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_symlink() => *symlinks_blocked += 1,
            Ok(m) if m.is_file() => out.push((format!("{SETTINGS_DIR}/{APP_SETTINGS_SUBDIR}/{file}"), path)),
            _ => {}
        }
    }
    out
}

/// Collects all player saves and states grouped by game key (`<16-hex>`), rejecting symlinks.
fn collect_game_saves(
    app_files: &Path,
    symlinks_blocked: &mut usize,
) -> BTreeMap<String, Vec<(String, PathBuf)>> {
    let mut by_key: BTreeMap<String, Vec<(String, PathBuf)>> = BTreeMap::new();
    for folder in FOLDERS {
        let base = app_files.join(folder);
        if fs::symlink_metadata(&base).is_ok_and(|m| m.file_type().is_symlink()) {
            *symlinks_blocked += 1;
            continue;
        }
        let Ok(read) = fs::read_dir(&base) else { continue };
        let mut entries: Vec<_> = read.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let Some(key) = entry.file_name().to_str().map(str::to_string) else { continue };
            if !is_key(&key) {
                continue;
            }
            let path = entry.path();
            match fs::symlink_metadata(&path) {
                Ok(m) if m.file_type().is_symlink() => {
                    *symlinks_blocked += 1;
                    continue;
                }
                Ok(m) if m.is_dir() => {}
                _ => continue,
            }
            let mut found = Vec::new();
            walk_regular_files(
                &path,
                &[],
                8,
                MAX_MIRROR_FILES,
                MAX_STANDALONE_FILE_BYTES,
                &mut Vec::new(),
                &mut found,
                symlinks_blocked,
            );
            for (parts, file_path) in found {
                by_key
                    .entry(key.clone())
                    .or_default()
                    .push((format!("{folder}/{key}/{}", parts.join("/")), file_path));
            }
        }
    }
    by_key
}

/// Case-insensitive path lookup below `root` that refuses symlinks at every step.
fn resolve_ci_dir_nofollow(root: &Path, rel: &str, symlinks_blocked: &mut usize) -> Option<PathBuf> {
    if !is_real_dir(root) {
        return None;
    }
    let mut cur = root.to_path_buf();
    for segment in rel.split('/').filter(|s| !s.is_empty()) {
        // Check exact segment first without following symlinks, then scan case-insensitively.
        let exact = cur.join(segment);
        match fs::symlink_metadata(&exact) {
            Ok(m) if m.file_type().is_symlink() => {
                *symlinks_blocked += 1;
                return None;
            }
            Ok(m) if m.is_dir() => {
                cur = exact;
                continue;
            }
            _ => {}
        }
        let Ok(read) = fs::read_dir(&cur) else { return None };
        let mut matched = None;
        for entry in read.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_string) else { continue };
            if !name.eq_ignore_ascii_case(segment) {
                continue;
            }
            let p = entry.path();
            match fs::symlink_metadata(&p) {
                Ok(m) if m.file_type().is_symlink() => {
                    *symlinks_blocked += 1;
                    return None;
                }
                Ok(m) if m.is_dir() => {
                    matched = Some(p);
                    break;
                }
                _ => {}
            }
        }
        cur = matched?;
    }
    Some(cur)
}

#[cfg(unix)]
fn dir_identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = fs::symlink_metadata(path).ok()?;
    Some((m.dev(), m.ino()))
}

#[cfg(not(unix))]
fn dir_identity(_path: &Path) -> Option<(u64, u64)> {
    None
}

/// Discovers read-safe standalone emulator save files on `storage_roots` (typically internal storage
/// and removable cards). Missing or unreadable emulator directories are skipped cleanly.
/// Returns `emulator_id -> BTreeMap<rel_under_emulator, source_path>` (newest wins if two base
/// folders exist for the same emulator family).
pub fn discover_standalone_saves(
    storage_roots: &[PathBuf],
    symlinks_blocked: &mut usize,
) -> BTreeMap<&'static str, BTreeMap<String, PathBuf>> {
    let mut out: BTreeMap<&'static str, BTreeMap<String, PathBuf>> = BTreeMap::new();
    for emu in STANDALONE_EMULATORS {
        let mut seen_bases = BTreeSet::new();
        let mut files_for_emu: BTreeMap<String, PathBuf> = BTreeMap::new();
        for volume_root in storage_roots {
            for base_rel in emu.base_dirs {
                let Some(base_dir) = resolve_ci_dir_nofollow(volume_root, base_rel, symlinks_blocked) else {
                    continue;
                };
                if let Some(id) = dir_identity(&base_dir) {
                    if !seen_bases.insert(id) {
                        continue;
                    }
                }
                for sub_rel in emu.save_subdirs {
                    let Some(sub_dir) = resolve_ci_dir_nofollow(&base_dir, sub_rel, symlinks_blocked) else {
                        continue;
                    };
                    let mut found = Vec::new();
                    walk_regular_files(
                        &sub_dir,
                        emu.skip_dirs,
                        MAX_STANDALONE_DEPTH,
                        MAX_STANDALONE_FILES,
                        MAX_STANDALONE_FILE_BYTES,
                        &mut Vec::new(),
                        &mut found,
                        symlinks_blocked,
                    );
                    for (parts, src_path) in found {
                        let rel = format!("{sub_rel}/{}", parts.join("/"));
                        match files_for_emu.get(&rel) {
                            Some(existing) if written_ms(existing) >= written_ms(&src_path) => {}
                            _ => {
                                files_for_emu.insert(rel, src_path);
                            }
                        }
                    }
                }
            }
        }
        if !files_for_emu.is_empty() {
            out.insert(emu.id, files_for_emu);
        }
    }
    out
}

/// Syncs one file from `src` to `dst_root/dst_rel` while enforcing symlink safety, conflict protection,
/// and base-state tracking under `base_key`. When `is_restore` is true, `src` is the mirror file and
/// `dst` is the local private file, so base timestamps are recorded as `(local, mirror)`. A file that is replaced and is
/// not the one of the last agreed pass is copied to `earlier` first; without that copy it stays and counts as a conflict.
#[allow(clippy::too_many_arguments)]
fn sync_one_file(
    src: &Path,
    dst_root: &Path,
    dst_rel: &str,
    base_key: &str,
    is_restore: bool,
    state: &mut MirrorState,
    expected_sha: Option<&str>,
    earlier: &Earlier,
    pause_check: &dyn Fn() -> bool,
    lock: Option<&crate::save_copy::GameLock>,
    report: &mut Report,
) -> Option<MirrorFileEntry> {
    let rel_path = Path::new(dst_rel);
    // A game's private files are never in a mirror of ours, and what another one brought means nothing here.
    if rel_path.components().any(|c| outside::stays_here(c.as_os_str())) {
        return None;
    }
    if has_symlink_in_chain(dst_root, rel_path) {
        report.symlinks_blocked += 1;
        return None;
    }
    let dst = dst_root.join(rel_path);
    if fs::symlink_metadata(&dst).is_ok_and(|m| m.file_type().is_symlink() || !m.is_file()) {
        report.symlinks_blocked += 1;
        return None;
    }

    let (src_ms, src_size, _) = match stat_ms_size_nofollow(src) {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            report.symlinks_blocked += 1;
            return None;
        }
        Err(_) => {
            report.failed += 1;
            return None;
        }
    };

    // Fast path: neither source nor destination changed since our last agreed pass.
    if let Some(base) = state.files.get(base_key) {
        let (want_src_ms, want_dst_ms) = if is_restore {
            (base.dst_ms, base.src_ms)
        } else {
            (base.src_ms, base.dst_ms)
        };
        if let Ok((dst_ms, dst_size, _)) = stat_ms_size_nofollow(&dst) {
            if src_ms == want_src_ms
                && src_size == base.size
                && dst_ms == want_dst_ms
                && dst_size == base.size
                && expected_sha.is_none_or(|want| want == base.sha)
            {
                report.unchanged_files += 1;
                return Some(MirrorFileEntry {
                    ms: dst_ms,
                    size: dst_size,
                    sha: base.sha.clone(),
                });
            }
        }
    }

    if pause_check() {
        report.paused = true;
        return None;
    }

    let src_sha = match sha256_nofollow(src) {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            report.symlinks_blocked += 1;
            return None;
        }
        Err(_) => {
            report.failed += 1;
            return None;
        }
    };
    if let Some(want) = expected_sha {
        if src_sha != want {
            report.corrupt_skipped += 1;
            return None;
        }
    }
    let src_stamp = FileStamp {
        ms: src_ms,
        size: src_size,
        sha: src_sha,
    };

    let dst_stamp = match fs::symlink_metadata(&dst) {
        Ok(m) if m.file_type().is_symlink() || !m.is_file() => {
            report.symlinks_blocked += 1;
            return None;
        }
        Ok(_) => match stamp_nofollow(&dst) {
            Ok(s) => Some(s),
            Err(_) => {
                report.failed += 1;
                return None;
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(_) => {
            report.failed += 1;
            return None;
        }
    };

    let base = state.files.get(base_key);
    match decide_copy(&src_stamp, dst_stamp.as_ref(), base) {
        CopyDecision::InSync => {
            let dst_ms = dst_stamp.as_ref().map_or(src_ms, |d| d.ms);
            let (local_ms, mirror_ms) = if is_restore { (dst_ms, src_ms) } else { (src_ms, dst_ms) };
            state.files.insert(
                base_key.to_string(),
                BaseEntry {
                    src_ms: local_ms,
                    dst_ms: mirror_ms,
                    size: src_size,
                    sha: src_stamp.sha.clone(),
                },
            );
            report.unchanged_files += 1;
            Some(MirrorFileEntry {
                ms: dst_ms,
                size: src_size,
                sha: src_stamp.sha,
            })
        }
        CopyDecision::PreserveNewer => {
            report.preserved_newer += 1;
            dst_stamp.map(|d| MirrorFileEntry {
                ms: d.ms,
                size: d.size,
                sha: d.sha,
            })
        }
        CopyDecision::Conflict => {
            report.conflicts.push(base_key.to_string());
            dst_stamp.map(|d| MirrorFileEntry {
                ms: d.ms,
                size: d.size,
                sha: d.sha,
            })
        }
        CopyDecision::Copy => {
            if pause_check() {
                report.paused = true;
                return None;
            }
            if let Some(d) = dst_stamp.clone().filter(|d| base.is_none_or(|b| b.sha != d.sha)) {
                if !earlier.keep(&dst, base_key, &d) {
                    report.conflicts.push(base_key.to_string());
                    return Some(MirrorFileEntry { ms: d.ms, size: d.size, sha: d.sha });
                }
                report.kept_earlier += 1;
            }
            let done = match lock.filter(|_| is_restore && outside::base_of(&dst).is_some()) {
                Some(lock) => bring_moment(lock, src, &dst, &src_stamp, dst_stamp.as_ref()),
                None => copy_atomic_nofollow(src, dst_root, rel_path, expected_sha),
            };
            match done {
            Ok((copied, dst_ms)) => {
                let (local_ms, mirror_ms) = if is_restore { (dst_ms, copied.ms) } else { (copied.ms, dst_ms) };
                state.files.insert(
                    base_key.to_string(),
                    BaseEntry {
                        src_ms: local_ms,
                        dst_ms: mirror_ms,
                        size: copied.size,
                        sha: copied.sha.clone(),
                    },
                );
                report.copied_files += 1;
                report.bytes += copied.size;
                Some(MirrorFileEntry {
                    ms: dst_ms,
                    size: copied.size,
                    sha: copied.sha,
                })
            }
            Err(AtomicCopyError::SymlinkBlocked) => {
                report.symlinks_blocked += 1;
                None
            }
            Err(AtomicCopyError::SourceChanged) => {
                report.busy += 1;
                None
            }
            Err(AtomicCopyError::HashMismatch) => {
                report.corrupt_skipped += 1;
                None
            }
            Err(AtomicCopyError::Io(e)) => {
                eprintln!("android_save_mirror: io error on {dst_rel}: {e}");
                report.failed += 1;
                None
            }
        }
        }
    }
}

/// A moment of the mirror for the game `lock` holds, checked whole before anything beside the moments here is touched. The
/// Continue that lies there gets a kept name. `there`: what this pass decided on.
fn bring_moment(lock: &crate::save_copy::GameLock, src: &Path, dst: &Path, from: &FileStamp, there: Option<&FileStamp>) -> Result<(FileStamp, u64), AtomicCopyError> {
    let (exclusion, io_error) = (outside::Exclusion::of(lock), |why: String| AtomicCopyError::Io(io::Error::other(why)));
    let as_decided = |here: Option<&outside::Here>| match (here, there) {
        _ if outside::auto_of(dst).as_deref() != Some(dst) => true,
        (None, None) => true,
        (Some(h), Some(t)) => h.path == dst && crate::fsutil::sha256_hex(&h.file) == t.sha,
        // One in the older form lies there: it gets a kept name like any other.
        (Some(h), None) => h.path != dst,
        (None, Some(_)) => false,
    };
    let ticket = match outside::decide_holding(&exclusion, dst, as_decided).map_err(AtomicCopyError::Io)? {
        outside::Decided::Go(t) => t,
        outside::Decided::No | outside::Decided::Busy => return Err(AtomicCopyError::SourceChanged),
    };
    let (file, at) = outside::read_whole(src).map_err(AtomicCopyError::Io)?;
    if file.len() as u64 != from.size || crate::fsutil::sha256_hex(&file) != from.sha {
        return Err(AtomicCopyError::SourceChanged);
    }
    #[cfg(test)]
    if let Some(hook) = take_mid_copy_hook() {
        hook(src);
    }
    if outside::damaged(dst, &file) {
        return Err(AtomicCopyError::HashMismatch);
    }
    match outside::bring_holding(&exclusion, ticket, file, at) {
        outside::Installed::Done => {}
        outside::Installed::Late => return Err(AtomicCopyError::SourceChanged),
        outside::Installed::Nothing(why) | outside::Installed::Unconfirmed(why) => return Err(io_error(why.to_string())),
    }
    let ms = stat_ms_size_nofollow(dst).map_or(from.ms, |s| s.0);
    Ok((from.clone(), ms))
}

// ---- Public Mirror API ---------------------------------------------------------------------------------------------

/// Mirrors saves, save states, allowlisted central settings, and (optionally) visible standalone
/// emulator saves into `mirror_dir` (for example `/storage/emulated/0/pocket-ui`).
///
/// - Never writes into private save folders or standalone emulator directories.
/// - Never follows symlinks on read or write.
/// - Never overwrites newer or conflicting files already present in `mirror_dir`, and never replaces a file it did not
///   write itself (after a reinstall: all of them) without a copy in `earlier-saves/`.
/// - Coordinates per-game locks with the Android player via `save_copy::try_lock_game`.
pub fn mirror_now(
    app_files: &Path,
    view_data: &Path,
    mirror_dir: &Path,
    standalone_roots: &[PathBuf],
    include_standalone: bool,
    known: &[Known],
    now: u64,
) -> Report {
    let _serial = MIRROR_SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    mirror_now_inner(
        app_files,
        view_data,
        mirror_dir,
        standalone_roots,
        include_standalone,
        known,
        now,
        &|| false,
    )
}

/// Non-blocking wrapper for background mirror triggers: skips immediately if a game or update
/// paused background I/O (`background_io::paused()`), or if another mirror or restore pass is
/// already running.
pub fn try_mirror_now(
    app_files: &Path,
    view_data: &Path,
    mirror_dir: &Path,
    standalone_roots: &[PathBuf],
    include_standalone: bool,
    known: &[Known],
    now: u64,
) -> Option<Report> {
    if crate::background_io::paused() {
        return None;
    }
    let Ok(_serial) = MIRROR_SERIAL.try_lock() else {
        return None;
    };
    Some(mirror_now_inner(
        app_files,
        view_data,
        mirror_dir,
        standalone_roots,
        include_standalone,
        known,
        now,
        &crate::background_io::paused,
    ))
}

#[allow(clippy::too_many_arguments)]
fn mirror_now_inner(
    app_files: &Path,
    view_data: &Path,
    mirror_dir: &Path,
    standalone_roots: &[PathBuf],
    include_standalone: bool,
    known: &[Known],
    now: u64,
    pause_check: &dyn Fn() -> bool,
) -> Report {
    let mut report = Report::default();
    if pause_check() {
        report.paused = true;
        return report;
    }
    if let Err(e) = ensure_real_dir_chain(mirror_dir, Path::new("")) {
        if e.kind() == io::ErrorKind::PermissionDenied {
            if fs::symlink_metadata(mirror_dir).is_ok_and(|m| m.file_type().is_symlink()) {
                report.symlinks_blocked += 1;
                report.error = Some("The mirror folder path is a symlink and was refused for safety.".to_string());
            } else {
                report.error = Some("Allow access to all files in Android settings to use the save mirror.".to_string());
            }
        } else {
            report.error = Some("Could not open the pocket-ui/ mirror folder. Check that the storage is available.".to_string());
        }
        return report;
    }

    let earlier = Earlier::new(mirror_dir, now);
    let mut state = MirrorState::load(app_files);
    if state.mirror_dir != mirror_dir.to_string_lossy() {
        // Target volume changed: clear stale base stamps from another volume so conflict protection is accurate.
        state.files.clear();
        state.mirror_dir = mirror_dir.to_string_lossy().into_owned();
    }

    let mut manifest = MirrorManifest::load(mirror_dir)
        .ok()
        .flatten()
        .unwrap_or_else(|| MirrorManifest {
            format: FORMAT,
            app: "pocket-ui".to_string(),
            updated: now,
            ..Default::default()
        });
    manifest.format = FORMAT;
    manifest.app = "pocket-ui".to_string();
    manifest.updated = now;

    // 1. Built-in player saves and save states.
    let games = collect_game_saves(app_files, &mut report.symlinks_blocked);
    let mut game_entries: BTreeMap<String, GameEntry> = manifest
        .games
        .iter()
        .cloned()
        .map(|g| (g.key.clone(), g))
        .collect();

    for (key, files) in &games {
        if pause_check() {
            report.paused = true;
            break;
        }
        // Respect running player lock so we never read a game's files mid-session.
        let lock = match crate::save_copy::try_lock_game(app_files, key) {
            Ok(Some(lock)) => lock,
            Ok(None) => {
                report.busy += 1;
                continue;
            }
            Err(_) => {
                report.failed += 1;
                continue;
            }
        };
        let mut game_had_any = false;
        for (rel, src_path) in files {
            if pause_check() {
                report.paused = true;
                break;
            }
            if let Some(entry) = sync_one_file(src_path, mirror_dir, rel, rel, false, &mut state, None, &earlier, pause_check, None, &mut report) {
                manifest.files.insert(rel.clone(), entry);
                game_had_any = true;
            }
            if report.paused {
                break;
            }
        }
        drop(lock);
        if game_had_any {
            report.mirrored_games += 1;
            let meta = known.iter().find(|k| &k.key == key).map_or_else(
                || {
                    game_entries.get(key).cloned().unwrap_or_else(|| GameEntry {
                        key: key.clone(),
                        ..Default::default()
                    })
                },
                |k| GameEntry {
                    key: key.clone(),
                    system: k.system.clone(),
                    file: k.file.clone(),
                    title: k.title.clone(),
                    core: k.core.clone(),
                },
            );
            game_entries.insert(key.clone(), meta);
        }
        if report.paused {
            break;
        }
    }
    manifest.games = game_entries.into_values().collect();

    // 2. Central settings (allowlisted only, never tokens or caches).
    if !report.paused && !pause_check() {
        let settings = collect_settings(app_files, view_data, &mut report.symlinks_blocked);
        for (rel, src_path) in &settings {
            if pause_check() {
                report.paused = true;
                break;
            }
            if let Some(entry) = sync_one_file(src_path, mirror_dir, rel, rel, false, &mut state, None, &earlier, pause_check, None, &mut report) {
                manifest.files.insert(rel.clone(), entry);
                report.settings_files += 1;
            }
            if report.paused {
                break;
            }
        }
    } else {
        report.paused = true;
    }

    // 3. Standalone Android emulator saves (read-safe snapshots).
    let mut standalone_seen = Vec::new();
    if include_standalone && !report.paused && !pause_check() {
        let discovered = discover_standalone_saves(standalone_roots, &mut report.symlinks_blocked);
        for (emu_id, files) in discovered {
            if pause_check() {
                report.paused = true;
                break;
            }
            let label = STANDALONE_EMULATORS
                .iter()
                .find(|e| e.id == emu_id)
                .map_or(emu_id, |e| e.label);
            let mut emu_files = 0usize;
            let mut emu_bytes = 0u64;
            for (sub_rel, src_path) in files {
                if pause_check() {
                    report.paused = true;
                    break;
                }
                let rel = format!("{STANDALONE_DIR}/{emu_id}/{sub_rel}");
                if let Some(entry) = sync_one_file(&src_path, mirror_dir, &rel, &rel, false, &mut state, None, &earlier, pause_check, None, &mut report) {
                    emu_bytes += entry.size;
                    emu_files += 1;
                    manifest.files.insert(rel, entry);
                }
                if report.paused {
                    break;
                }
            }
            if emu_files > 0 {
                standalone_seen.push(emu_id.to_string());
                report.standalone_files += emu_files;
                manifest.standalone.insert(
                    emu_id.to_string(),
                    StandaloneSummary {
                        label: label.to_string(),
                        files: emu_files,
                        bytes: emu_bytes,
                        updated: now,
                    },
                );
            }
            if report.paused {
                break;
            }
        }
    } else if include_standalone && pause_check() {
        report.paused = true;
    }
    report.standalone_emulators = standalone_seen.clone();

    // Yield immediately before final manifest/state fsyncs if a game or update started,
    // leaving pending marks intact for the next idle window.
    if report.paused || pause_check() {
        report.paused = true;
        return report;
    }

    // 4. Write manifest atomically after all files are safely in place.
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).unwrap_or_default();
    if let Err(err) = write_bytes_atomic_nofollow(mirror_dir, Path::new(MANIFEST), &manifest_bytes) {
        match err {
            AtomicCopyError::SymlinkBlocked => report.symlinks_blocked += 1,
            AtomicCopyError::Io(e) => {
                eprintln!("android_save_mirror: manifest write error: {e}");
                report.failed += 1;
            }
            _ => report.failed += 1,
        }
    }

    // 5. Persist private base state.
    if report.failed == 0 {
        state.last_updated = now;
    }
    state.standalone_emulators = standalone_seen;
    let _ = state.save(app_files);
    // Clear pending notes for mirrored games when no failure occurred.
    if report.failed == 0 && report.busy == 0 {
        let keys: Vec<String> = games.keys().cloned().collect();
        let _ = crate::save_copy::clear_pending(app_files, &keys);
    }
    report
}

// ---- Fresh Install Detection & Safe Restore ------------------------------------------------------------------------

/// Resolves the target key on this device for a mirrored game key:
/// exact key match first, otherwise unique `(system, file, core)` match in `known`,
/// otherwise keeps the original key until its ROM folder is mounted.
fn remap_game_key(
    source_key: &str,
    manifest: Option<&MirrorManifest>,
    known: &[Known],
    claimed: &BTreeSet<String>,
) -> String {
    if known.iter().any(|k| k.key == source_key) {
        return source_key.to_string();
    }
    let Some(entry) = manifest.and_then(|m| m.games.iter().find(|g| g.key == source_key)) else {
        return source_key.to_string();
    };
    if entry.system.is_empty() || entry.file.is_empty() {
        return source_key.to_string();
    }
    let fits: Vec<&Known> = known
        .iter()
        .filter(|k| k.system == entry.system && k.file == entry.file && k.core == entry.core)
        .collect();
    match fits.as_slice() {
        [one] if !claimed.contains(&one.key) => one.key.clone(),
        _ => source_key.to_string(),
    }
}

/// Lists all candidate saves, states, and allowlisted settings present inside `mirror_dir`.
fn scan_mirror_contents(
    mirror_dir: &Path,
    symlinks_blocked: &mut usize,
) -> (BTreeMap<String, Vec<(String, String, PathBuf)>>, Vec<(String, PathBuf)>) {
    let mut games: BTreeMap<String, Vec<(String, String, PathBuf)>> = BTreeMap::new();
    for folder in FOLDERS {
        let base = mirror_dir.join(folder);
        if fs::symlink_metadata(&base).is_ok_and(|m| m.file_type().is_symlink()) {
            *symlinks_blocked += 1;
            continue;
        }
        let Ok(read) = fs::read_dir(&base) else { continue };
        let mut entries: Vec<_> = read.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let Some(key) = entry.file_name().to_str().map(str::to_string) else { continue };
            if !is_key(&key) {
                continue;
            }
            let path = entry.path();
            match fs::symlink_metadata(&path) {
                Ok(m) if m.file_type().is_symlink() => {
                    *symlinks_blocked += 1;
                    continue;
                }
                Ok(m) if m.is_dir() => {}
                _ => continue,
            }
            let mut found = Vec::new();
            walk_regular_files(
                &path,
                &[],
                8,
                MAX_MIRROR_FILES,
                MAX_STANDALONE_FILE_BYTES,
                &mut Vec::new(),
                &mut found,
                symlinks_blocked,
            );
            for (parts, src_path) in found {
                let inner_rel = parts.join("/");
                if valid_rel_path(&inner_rel, 8) {
                    games
                        .entry(key.clone())
                        .or_default()
                        .push((folder.to_string(), inner_rel, src_path));
                }
            }
        }
    }

    let mut settings = Vec::new();
    let settings_root = mirror_dir.join(SETTINGS_DIR);
    if fs::symlink_metadata(&settings_root).is_ok_and(|m| m.file_type().is_symlink()) {
        *symlinks_blocked += 1;
    } else if settings_root.is_dir() {
        let mut found = Vec::new();
        walk_regular_files(
            &settings_root,
            &[],
            MAX_SETTINGS_DEPTH + 2,
            1024,
            8 * 1024 * 1024,
            &mut Vec::new(),
            &mut found,
            symlinks_blocked,
        );
        for (parts, src_path) in found {
            let rel = parts.join("/");
            if is_allowed_setting_rel(&rel) {
                settings.push((rel, src_path));
            }
        }
    }

    (games, settings)
}

/// Safely restores saves, save states, and allowlisted central settings from a visible `pocket-ui/`
/// mirror folder into private storage (`app_files` + `view_data`).
///
/// - Never overwrites a newer or conflicting local save or settings file, and keeps a copy of an older one it replaces in
///   `earlier-saves/`.
/// - Never follows symlinks on read or write.
/// - Verifies file SHA-256 against `mirror.json` when listed, rejecting truncated/corrupt files.
/// - Remaps game keys by `(system, file, core)` when ROMs live on another volume/device.
/// - Holds per-game `save_copy::try_lock_game` locks so restoring never races a running game.
pub fn restore_from_mirror(
    app_files: &Path,
    view_data: &Path,
    mirror_dir: &Path,
    known: &[Known],
    now: u64,
) -> Report {
    let _serial = MIRROR_SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    restore_from_mirror_inner(app_files, view_data, mirror_dir, known, now, Restore::All)
}

/// What a restore may touch.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Restore {
    /// Every file the device lacks or has an older version of.
    All,
    /// Only games without any save here and settings files that don't exist here.
    Missing,
}

/// Whether the game `key` has any save or state on this device.
fn has_local_saves(app_files: &Path, key: &str) -> bool {
    FOLDERS.iter().any(|folder| {
        let mut found = Vec::new();
        walk_regular_files(&app_files.join(folder).join(key), &[], 8, 1, u64::MAX, &mut Vec::new(), &mut found, &mut 0);
        !found.is_empty()
    })
}

fn restore_from_mirror_inner(
    app_files: &Path,
    view_data: &Path,
    mirror_dir: &Path,
    known: &[Known],
    now: u64,
    what: Restore,
) -> Report {
    let mut report = Report::default();
    if fs::symlink_metadata(mirror_dir).is_ok_and(|m| m.file_type().is_symlink()) {
        report.symlinks_blocked += 1;
        report.error = Some("The mirror folder path is a symlink and was refused for safety.".to_string());
        return report;
    }
    if !is_real_dir(mirror_dir) {
        report.error = Some("No pocket-ui/ folder was found on that storage.".to_string());
        return report;
    }

    let manifest = match MirrorManifest::load(mirror_dir) {
        Ok(m) => m,
        Err(why) => {
            report.error = Some(why);
            return report;
        }
    };

    let (games, settings) = scan_mirror_contents(mirror_dir, &mut report.symlinks_blocked);
    if games.is_empty() && settings.is_empty() {
        report.error = Some("No saves or settings were found in pocket-ui/.".to_string());
        return report;
    }

    let earlier = Earlier::new(mirror_dir, now);
    let mut state = MirrorState::load(app_files);
    let mut claimed: BTreeSet<String> = games
        .keys()
        .filter(|k| known.iter().any(|g| &g.key == *k))
        .cloned()
        .collect();

    // 1. Restore saves and save states per game.
    for (src_key, files) in &games {
        let target_key = remap_game_key(src_key, manifest.as_ref(), known, &claimed);
        claimed.insert(target_key.clone());

        let lock = match crate::save_copy::try_lock_game(app_files, &target_key) {
            Ok(Some(lock)) => lock,
            Ok(None) => {
                report.busy += 1;
                continue;
            }
            Err(_) => {
                report.failed += 1;
                continue;
            }
        };

        if what == Restore::Missing && has_local_saves(app_files, &target_key) {
            // Played here before the mirror could be read: the game keeps its new saves, and all the mirror has of it is put
            // aside together now, before the next pass mirrors the new ones over it.
            report.held_games += 1;
            for (folder, inner_rel, src_path) in files {
                let rel = format!("{folder}/{src_key}/{inner_rel}");
                let Ok(stamp) = stamp_nofollow(src_path) else { continue };
                if earlier.keep(src_path, &rel, &stamp) {
                    report.kept_earlier += 1;
                    if *src_key == target_key {
                        // Kept, so a newer save may take its place without a second copy.
                        state.files.insert(rel, BaseEntry { src_ms: 0, dst_ms: stamp.ms, size: stamp.size, sha: stamp.sha });
                    }
                }
            }
            continue;
        }

        let mut restored_any = false;
        for (folder, inner_rel, src_path) in files {
            let mirror_rel = format!("{folder}/{src_key}/{inner_rel}");
            let local_rel = format!("{folder}/{target_key}/{inner_rel}");
            let expected_sha = manifest
                .as_ref()
                .and_then(|m| m.files.get(&mirror_rel))
                .map(|e| e.sha.as_str());
            let before_copied = report.copied_files;
            let _ = sync_one_file(src_path, app_files, &local_rel, &local_rel, true, &mut state, expected_sha, &earlier, &|| false, Some(&lock), &mut report);
            if report.copied_files > before_copied {
                restored_any = true;
            }
        }
        drop(lock);
        if restored_any {
            report.restored_games += 1;
        }
    }

    // 2. Restore allowlisted central settings.
    for (setting_rel, src_path) in &settings {
        let mirror_rel = format!("{SETTINGS_DIR}/{setting_rel}");
        let expected_sha = manifest
            .as_ref()
            .and_then(|m| m.files.get(&mirror_rel))
            .map(|e| e.sha.as_str());
        let (dst_root, dst_rel) = if let Some(app_file) = setting_rel.strip_prefix(&format!("{APP_SETTINGS_SUBDIR}/")) {
            (app_files, app_file.to_string())
        } else {
            (view_data, setting_rel.clone())
        };
        if what == Restore::Missing && fs::symlink_metadata(dst_root.join(&dst_rel)).is_ok() {
            continue;
        }
        let before_copied = report.copied_files;
        let entry = sync_one_file(src_path, dst_root, &dst_rel, &mirror_rel, true, &mut state, expected_sha, &earlier, &|| false, None, &mut report);
        if entry.is_some() && report.copied_files > before_copied {
            report.settings_files += 1;
        }
    }

    // Record mirror directory in state so subsequent mirror passes recognise the restored baseline.
    state.mirror_dir = mirror_dir.to_string_lossy().into_owned();
    if report.failed == 0 {
        state.last_updated = now;
    }
    let _ = state.save(app_files);
    report
}

/// Scans every storage volume under `storage_root` for an existing `pocket-ui/` mirror folder
/// containing saves or allowlisted settings. Returns matches sorted newest-updated first.
pub fn detect_mirrors(storage_root: &Path) -> Vec<DetectedMirror> {
    let mut found = Vec::new();
    for target in storage_targets(storage_root) {
        if !is_real_dir(&target.mirror_dir) {
            continue;
        }
        let manifest = MirrorManifest::load(&target.mirror_dir).ok().flatten();
        let mut symlinks = 0;
        let (games, settings) = scan_mirror_contents(&target.mirror_dir, &mut symlinks);
        let standalone_emulators: Vec<String> = manifest
            .as_ref()
            .map(|m| m.standalone.keys().cloned().collect())
            .unwrap_or_default();
        if games.is_empty() && settings.is_empty() && standalone_emulators.is_empty() {
            continue;
        }
        let updated = manifest.as_ref().map_or(0, |m| m.updated);
        found.push(DetectedMirror {
            target,
            games: games.len(),
            standalone_emulators,
            has_settings: !settings.is_empty(),
            updated,
        });
    }
    found.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.target.id.cmp(&b.target.id)));
    found
}

/// True when this installation has no local saves and has not yet completed onboarding or
/// linked a mirror folder (such as after a reinstall, factory reset, or on a new handheld).
pub fn is_fresh_install(app_files: &Path, view_data: &Path) -> bool {
    if crate::save_transfer::games_with_saves(app_files) > 0 {
        return false;
    }
    if app_files.join(STATE_FILE).exists() || view_data.join(PREFS_FILE).exists() {
        return false;
    }
    let settings_path = view_data.join(crate::settings::FILE);
    if !settings_path.exists() {
        return true;
    }
    !crate::settings::Settings::load(view_data).onboarded
}

/// Checks for an existing `pocket-ui/` mirror on a fresh install and restores saves, save states,
/// and central settings safely without overwriting any newer local data.
pub fn startup_restore_if_fresh(
    app_files: &Path,
    view_data: &Path,
    storage_root: &Path,
    known: &[Known],
    now: u64,
) -> Option<StartupRestore> {
    if !is_fresh_install(app_files, view_data) {
        return None;
    }
    let detected = detect_mirrors(storage_root)
        .into_iter()
        .find(|d| d.games > 0 || d.has_settings)?;
    let report = restore_from_mirror(app_files, view_data, &detected.target.mirror_dir, known, now);
    if report.error.is_none() && (report.copied_files > 0 || report.unchanged_files > 0) {
        let prefs = Prefs {
            enabled: true,
            volume: detected.target.id.clone(),
            standalone: true,
        };
        let _ = prefs.save(view_data);
    }
    Some(StartupRestore {
        target: detected.target,
        report,
    })
}

/// Whether the mirror was never read or written by this installation and may be: the restore of
/// [`restore_on_first_access`] is still due.
pub fn first_access_due(app_files: &Path, view_data: &Path) -> bool {
    !app_files.as_os_str().is_empty() && !app_files.join(STATE_FILE).exists() && Prefs::load(view_data).enabled
}

/// The restore for the first moment the files can be read, however late that is. A fresh install gets everything
/// ([`startup_restore_if_fresh`]). Where games were played first (a folder picked instead of the access, the access given
/// later), only what is missing here comes back: a game with saves here keeps them, and the mirror's saves of it go to
/// `earlier-saves/`. None once a pass has linked this installation with a mirror.
pub fn restore_on_first_access(
    app_files: &Path,
    view_data: &Path,
    storage_root: &Path,
    known: &[Known],
    now: u64,
) -> Option<StartupRestore> {
    if let Some(restored) = startup_restore_if_fresh(app_files, view_data, storage_root, known, now) {
        return Some(restored);
    }
    let _serial = MIRROR_SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    if !first_access_due(app_files, view_data) {
        return None;
    }
    let chosen = view_data.join(PREFS_FILE).exists().then(|| Prefs::load(view_data).volume);
    let mut detected: Vec<DetectedMirror> = detect_mirrors(storage_root).into_iter().filter(|d| d.games > 0 || d.has_settings).collect();
    // The storage the player chose for the mirror first, else the newest mirror.
    detected.sort_by_key(|d| chosen.as_ref() != Some(&d.target.id));
    let found = detected.into_iter().next()?;
    let report = restore_from_mirror_inner(app_files, view_data, &found.target.mirror_dir, known, now, Restore::Missing);
    if report.error.is_none() && chosen.is_none() {
        let prefs = Prefs { volume: found.target.id.clone(), ..Prefs::default() };
        let _ = prefs.save(view_data);
    }
    Some(StartupRestore { target: found.target, report })
}

/// Reads all games listed in an `es_systems.cfg` into `Known` entries for Android key remapping
/// during startup restore (before `App` loads the shelf).
pub fn known_from_es_systems(es_systems_path: &Path, launcher_json: &str) -> Vec<Known> {
    let mut known = Vec::new();
    let gambatte_setting = crate::play_route::gambatte_from_json(launcher_json);
    let systems = crate::library::load(es_systems_path).unwrap_or_default();
    for s in systems {
        for g in s.games {
            let file = g.path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            for gambatte in [false, true] {
                if gambatte && !matches!(s.name.as_str(), "gb" | "gbc") {
                    continue;
                }
                let _ = gambatte_setting;
                if let Some(key) = crate::android_handheld::game_key(&g.path, &s.name, gambatte) {
                    known.push(Known {
                        key,
                        system: s.name.clone(),
                        file: file.clone(),
                        title: g.name.clone(),
                        core: if gambatte { "gambatte".into() } else { String::new() },
                    });
                }
            }
        }
    }
    known
}

/// Checks whether a game has any local save files in `app_files` (used in tests and status summaries).
pub fn local_save_file_count(app_files: &Path) -> usize {
    let mut total = 0;
    for folder in FOLDERS {
        let mut found = Vec::new();
        files_under(&app_files.join(folder), &mut Vec::new(), &mut found);
        total += found.len();
    }
    total
}

/// Helper to set file modification time to `secs` since epoch (used in tests).
#[cfg(test)]
fn set_mtime_secs(path: &Path, secs: u64) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(secs)).unwrap();
}

#[cfg(test)]
type MidCopyHook = Box<dyn FnOnce(&Path)>;

#[cfg(test)]
thread_local! {
    static MID_COPY_HOOK: std::cell::RefCell<Option<MidCopyHook>> = std::cell::RefCell::new(None);
}

#[cfg(test)]
fn set_mid_copy_hook(hook: MidCopyHook) {
    MID_COPY_HOOK.with(|h| *h.borrow_mut() = Some(hook));
}

#[cfg(test)]
fn take_mid_copy_hook() -> Option<MidCopyHook> {
    MID_COPY_HOOK.with(|h| h.borrow_mut().take())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    const ZELDA: &str = "00000000000000aa";
    const MARIO: &str = "00000000000000bb";
    const ZELDA_NEW_DEV: &str = "11111111111111aa";

    fn write_at(root: &Path, rel: &str, bytes: &[u8], secs: u64) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        set_mtime_secs(&path, secs);
    }

    /// A Continue as the card keeps it.
    fn moment(text: &str) -> Vec<u8> {
        crate::state_file::pack(text.as_bytes()).unwrap()
    }

    fn known(key: &str, system: &str, file: &str, title: &str) -> Known {
        Known {
            key: key.into(),
            system: system.into(),
            file: file.into(),
            title: title.into(),
            core: String::new(),
        }
    }

    fn setup_storage(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let storage = dir.join("storage");
        let internal = storage.join("emulated/0");
        let card = storage.join("1234-ABCD");
        fs::create_dir_all(&internal).unwrap();
        fs::create_dir_all(&card).unwrap();
        (storage, internal, card)
    }

    #[test]
    fn storage_targets_finds_internal_and_cards_and_skips_rocknix_and_symlinks() {
        let d = TestDir::new("mirror-volumes");
        let (storage, internal, card) = setup_storage(&d);
        fs::create_dir_all(storage.join("self/primary")).unwrap();
        // ROCKNIX dual-boot card must be skipped.
        let rocknix = storage.join("416aa52f-5e6c-43bf-a961-0131731c1bef");
        fs::create_dir_all(rocknix.join(".config/system")).unwrap();
        // Normal ext4/NTFS card is included.
        let ext4_card = storage.join("9b2f1e3d-4a5b-6c7d-8e9f-0a1b2c3d4e5f");
        fs::create_dir_all(&ext4_card).unwrap();
        // Symlinked fake card must be rejected.
        let real_outside = d.join("outside");
        fs::create_dir_all(&real_outside).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real_outside, storage.join("9999-FEED")).unwrap();

        let targets = storage_targets(&storage);
        let ids: Vec<&str> = targets.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["internal", "1234-ABCD", "9b2f1e3d-4a5b-6c7d-8e9f-0a1b2c3d4e5f"]);
        assert_eq!(targets[0].mirror_dir, internal.join("pocket-ui"));
        assert_eq!(targets[1].mirror_dir, card.join("pocket-ui"));

        // A card under a label counts once Android reports it; ROCKNIX's stays out.
        let label = storage.join("SDCARD1");
        fs::create_dir_all(&label).unwrap();
        assert_eq!(storage_targets_with(&storage, &[]).len(), 3);
        let targets = storage_targets_with(&storage, &[label.clone(), rocknix]);
        let ids: Vec<&str> = targets.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["internal", "1234-ABCD", "9b2f1e3d-4a5b-6c7d-8e9f-0a1b2c3d4e5f", "SDCARD1"]);
        assert_eq!(targets[3].mirror_dir, label.join("pocket-ui"));
    }

    #[test]
    fn atomic_mirror_copies_saves_states_and_central_settings_and_excludes_secrets() {
        let d = TestDir::new("mirror-atomic");
        let app_files = d.join("files");
        let view_data = app_files.join("handheld");
        let mirror_dir = d.join("storage/emulated/0/pocket-ui");
        fs::create_dir_all(&view_data).unwrap();

        // Private saves, states, settings, and sensitive/scrap files.
        write_at(&app_files, &format!("saves/{ZELDA}/Zelda.srm"), b"zelda-hearts-12", 1_000);
        write_at(&app_files, &format!("states/{ZELDA}/Zelda.pstate.auto.z"), &moment("zelda-auto"), 2_000);
        write_at(&app_files, &format!("states/{ZELDA}/Zelda.pstate1.png"), b"png-thumb", 1_500);
        write_at(&app_files, &format!("states/{ZELDA}/Zelda.pstate2.tmp"), b"half-written", 2_100);
        write_at(&app_files, "launcher.json", br#"{"gameboy_gambatte":true}"#, 1_200);
        // Secret token that must NEVER be mirrored.
        write_at(&app_files, "achievements/account.json", br#"{"token":"secret-token"}"#, 1_200);
        write_at(&view_data, "settings.json", br#"{"onboarded":true,"theme":"cabinet"}"#, 1_300);
        write_at(&view_data, "favorites.json", br#"[{"name":"Zelda"}]"#, 1_400);
        write_at(&view_data, "game-settings/gba.json", br#"{"scaling":"native"}"#, 1_450);
        write_at(&view_data, "romm.json", br#"{"token":"never-mirror-me"}"#, 1_450);

        let games = vec![known(ZELDA, "gba", "Zelda.gba", "The Legend of Zelda")];
        let report = mirror_now(&app_files, &view_data, &mirror_dir, &[], false, &games, 1_762_000_000);
        assert_eq!(report.error, None);
        assert_eq!(report.mirrored_games, 1);
        assert_eq!(report.copied_files, 7); // 3 game files + launcher.json + 3 view settings
        assert_eq!(report.settings_files, 4);
        assert_eq!(report.failed, 0);

        // Verify contents and preserved timestamps.
        assert_eq!(fs::read(mirror_dir.join(format!("saves/{ZELDA}/Zelda.srm"))).unwrap(), b"zelda-hearts-12");
        assert_eq!(fs::read(mirror_dir.join(format!("states/{ZELDA}/Zelda.pstate.auto.z"))).unwrap(), moment("zelda-auto"));
        assert_eq!(fs::read(mirror_dir.join("settings/settings.json")).unwrap(), br#"{"onboarded":true,"theme":"cabinet"}"#);
        assert_eq!(fs::read(mirror_dir.join("settings/app/launcher.json")).unwrap(), br#"{"gameboy_gambatte":true}"#);
        assert_eq!(fs::read(mirror_dir.join("settings/game-settings/gba.json")).unwrap(), br#"{"scaling":"native"}"#);
        // Timestamp ordering (state newer than battery save) survives intact.
        assert_eq!(written_ms(&mirror_dir.join(format!("saves/{ZELDA}/Zelda.srm"))) / 1000, 1_000);
        assert_eq!(written_ms(&mirror_dir.join(format!("states/{ZELDA}/Zelda.pstate.auto.z"))) / 1000, 2_000);
        // Scrap and secrets are absent.
        assert!(!mirror_dir.join(format!("states/{ZELDA}/Zelda.pstate2.tmp")).exists());
        assert!(!mirror_dir.join("settings/romm.json").exists());
        assert!(!mirror_dir.join("achievements/account.json").exists());

        // No leftover .tmp files anywhere inside mirror_dir.
        let mut all_mirror = Vec::new();
        let mut sym = 0;
        walk_regular_files(&mirror_dir, &[], 12, 1000, u64::MAX, &mut Vec::new(), &mut all_mirror, &mut sym);
        assert!(!all_mirror.iter().any(|(_, p)| p.to_string_lossy().ends_with(".tmp")));

        // Manifest is valid and records game metadata + SHA-256 entries.
        let manifest = MirrorManifest::load(&mirror_dir).unwrap().expect("manifest present");
        assert_eq!(manifest.format, FORMAT);
        assert_eq!(manifest.games.len(), 1);
        assert_eq!(manifest.games[0].file, "Zelda.gba");
        assert!(manifest.files.contains_key(&format!("saves/{ZELDA}/Zelda.srm")));

        // Second pass with no changes performs zero writes (Syncthing-friendly).
        let second = mirror_now(&app_files, &view_data, &mirror_dir, &[], false, &games, 1_762_000_010);
        assert_eq!(second.copied_files, 0);
        assert_eq!(second.unchanged_files, 7);
        assert_eq!(second.preserved_newer, 0);
        assert!(second.conflicts.is_empty());
    }

    #[test]
    fn conflict_protection_never_overwrites_newer_or_divergent_saves() {
        let d = TestDir::new("mirror-conflicts");
        let app_files = d.join("files");
        let view_data = app_files.join("handheld");
        let mirror_dir = d.join("storage/emulated/0/pocket-ui");
        fs::create_dir_all(&view_data).unwrap();

        let save_rel = format!("saves/{ZELDA}/Zelda.srm");
        let mario_rel = format!("saves/{MARIO}/Mario.srm");
        write_at(&app_files, &save_rel, b"v1-old-local", 1_000);
        write_at(&app_files, &mario_rel, b"mario-v1", 1_000);

        let games = vec![
            known(ZELDA, "gba", "Zelda.gba", "Zelda"),
            known(MARIO, "snes", "Mario.sfc", "Mario"),
        ];
        let first = mirror_now(&app_files, &view_data, &mirror_dir, &[], false, &games, 1_762_000_000);
        assert_eq!(first.copied_files, 2);

        // Case 1: External Syncthing/other handheld places a NEWER save in mirror_dir.
        write_at(&mirror_dir, &save_rel, b"v2-newer-from-other-handheld", 5_000);
        // Local still has older v1 -> mirror must NEVER overwrite v2!
        let r1 = mirror_now(&app_files, &view_data, &mirror_dir, &[], false, &games, 1_762_000_100);
        assert_eq!(fs::read(mirror_dir.join(&save_rel)).unwrap(), b"v2-newer-from-other-handheld");
        assert_eq!(r1.preserved_newer, 1);
        assert_eq!(r1.copied_files, 0);

        // Case 2: Both local and mirror diverge from base (local has even newer timestamp,
        // but mirror was also modified externally -> true three-way conflict -> NEVER overwrite!).
        write_at(&mirror_dir, &mario_rel, b"mario-edited-externally", 2_000);
        write_at(&app_files, &mario_rel, b"mario-edited-locally", 3_000);
        let r2 = mirror_now(&app_files, &view_data, &mirror_dir, &[], false, &games, 1_762_000_200);
        assert_eq!(fs::read(mirror_dir.join(&mario_rel)).unwrap(), b"mario-edited-externally");
        assert!(r2.conflicts.contains(&mario_rel), "three-way divergence must be flagged as conflict: {r2:?}");

        // Case 3: Restore direction must NEVER overwrite a newer local save either.
        write_at(&app_files, &save_rel, b"v3-newest-local-progress", 9_000);
        let restore = restore_from_mirror(&app_files, &view_data, &mirror_dir, &games, 1_762_000_300);
        assert_eq!(fs::read(app_files.join(&save_rel)).unwrap(), b"v3-newest-local-progress");
        assert!(restore.preserved_newer >= 1, "restore must preserve newer local save: {restore:?}");
    }

    /// The bytes and times of all files below `dir`, by path.
    fn all_files(dir: &Path) -> BTreeMap<String, (Vec<u8>, u64)> {
        let (mut found, mut sym) = (Vec::new(), 0);
        walk_regular_files(dir, &[], 16, 1000, u64::MAX, &mut Vec::new(), &mut found, &mut sym);
        found.into_iter().map(|(parts, p)| (parts.join("/"), (fs::read(&p).unwrap(), written_ms(&p) / 1000))).collect()
    }

    /// A mirror with 40 hours of Zelda, Mario beside it, and favourites, as the installation before this one left it; and
    /// the app installed again, Zelda played for a minute before the files could be read.
    fn reinstalled_and_played(d: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf, Vec<Known>) {
        let (storage, internal, _card) = setup_storage(d);
        let mirror_dir = internal.join("pocket-ui");
        let games = vec![known(ZELDA, "gba", "Zelda.gba", "Zelda"), known(MARIO, "snes", "Mario.sfc", "Mario")];
        let (old_files, old_data) = (d.join("old/files"), d.join("old/files/handheld"));
        write_at(&old_files, &format!("saves/{ZELDA}/Zelda.srm"), b"40-hour-zelda", 1_000);
        write_at(&old_files, &format!("states/{ZELDA}/Zelda.pstate.auto.z"), &moment("boss-door"), 2_000);
        write_at(&old_files, &format!("saves/{MARIO}/Mario.srm"), b"mario-all-stars", 1_100);
        write_at(&old_data, "favorites.json", br#"[{"name":"Zelda"}]"#, 1_200);
        let first = mirror_now(&old_files, &old_data, &mirror_dir, &[], false, &games, 1_762_000_000);
        assert_eq!((first.copied_files, first.failed), (4, 0));

        let (files, data) = (d.join("new/files"), d.join("new/files/handheld"));
        write_at(&files, &format!("saves/{ZELDA}/Zelda.srm"), b"one-minute", 9_000);
        write_at(&data, "settings.json", br#"{"onboarded":true}"#, 8_000);
        write_at(&data, "favorites.json", b"[]", 8_500);
        assert!(!is_fresh_install(&files, &data));
        (storage, mirror_dir, files, data, games)
    }

    /// The app is installed again, a folder picked instead of All files access, a game played for a minute, the access given
    /// later: the next background pass replaced the mirror's 40-hour save with the one-minute one, and nothing of it was left.
    /// No test had a mirror this installation knows nothing about; the conflict tests all began with a pass of their own.
    #[test]
    fn a_mirror_from_before_a_reinstall_is_never_replaced_without_a_copy() {
        let d = TestDir::new("mirror-reinstall");
        let (_storage, mirror_dir, files, data, games) = reinstalled_and_played(&d);
        let before = all_files(&mirror_dir);
        mirror_now(&files, &data, &mirror_dir, &[], false, &games, 1_762_100_000);
        let after = all_files(&mirror_dir);
        assert_eq!(after[&format!("saves/{ZELDA}/Zelda.srm")].0, b"one-minute", "the new progress is protected too");
        for (rel, was) in before.iter().filter(|(rel, _)| *rel != MANIFEST) {
            assert!(after.iter().any(|(at, f)| f == was && at.ends_with(rel.as_str())), "{rel} is gone: {:?}", after.keys());
        }
        // Once is enough: the next saves are this installation's own.
        write_at(&files, &format!("saves/{ZELDA}/Zelda.srm"), b"two-minutes", 9_500);
        mirror_now(&files, &data, &mirror_dir, &[], false, &games, 1_762_200_000);
        let last = all_files(&mirror_dir);
        assert_eq!(last[&format!("saves/{ZELDA}/Zelda.srm")].0, b"two-minutes");
        assert_eq!(last.len(), after.len(), "{:?}", last.keys());
    }

    /// The same for every kind of file a pass writes: a copy that can't be made leaves the mirror's file in place.
    #[test]
    fn without_a_copy_the_mirrors_file_stays() {
        let d = TestDir::new("mirror-no-copy");
        let (_storage, mirror_dir, files, data, games) = reinstalled_and_played(&d);
        fs::write(mirror_dir.join("earlier-saves"), b"a file in the folder's place").unwrap();
        let report = mirror_now(&files, &data, &mirror_dir, &[], false, &games, 1_762_100_000);
        assert_eq!(fs::read(mirror_dir.join(format!("saves/{ZELDA}/Zelda.srm"))).unwrap(), b"40-hour-zelda");
        assert_eq!(fs::read(mirror_dir.join("settings/favorites.json")).unwrap(), br#"[{"name":"Zelda"}]"#);
        assert_eq!(report.conflicts.len(), 2, "{report:?}");
    }

    /// Restore from folder on a device with an older save of its own: that one is kept as well.
    #[test]
    fn a_restore_keeps_a_copy_of_the_older_save_it_replaces() {
        let d = TestDir::new("mirror-restore-older");
        let (_storage, mirror_dir, files, data, games) = reinstalled_and_played(&d);
        write_at(&files, &format!("saves/{ZELDA}/Zelda.srm"), b"own-older-save", 500);
        restore_from_mirror(&files, &data, &mirror_dir, &games, 1_762_100_000);
        assert_eq!(fs::read(files.join(format!("saves/{ZELDA}/Zelda.srm"))).unwrap(), b"40-hour-zelda");
        assert!(all_files(&mirror_dir).values().any(|f| f == &(b"own-older-save".to_vec(), 500)));
    }

    /// The first moment the files can be read brings back what is missing, also after games were played: Mario returns, Zelda
    /// keeps its new save, and Zelda's old save and state lie together in one dated folder, copied once.
    #[test]
    fn access_given_after_playing_restores_what_is_missing() {
        let d = TestDir::new("mirror-late-access");
        let (storage, mirror_dir, files, data, games) = reinstalled_and_played(&d);
        assert!(first_access_due(&files, &data));
        let restored = restore_on_first_access(&files, &data, &storage, &games, 1_762_100_000).expect("a mirror is there");
        assert_eq!((restored.report.restored_games, restored.report.held_games, restored.report.kept_earlier), (1, 1, 2), "{restored:?}");
        assert_eq!(fs::read(files.join(format!("saves/{MARIO}/Mario.srm"))).unwrap(), b"mario-all-stars");
        assert_eq!(fs::read(files.join(format!("saves/{ZELDA}/Zelda.srm"))).unwrap(), b"one-minute");
        assert!(!files.join(format!("states/{ZELDA}")).exists(), "no old state beside the new save");
        assert_eq!(fs::read(data.join("favorites.json")).unwrap(), b"[]");

        assert!(!first_access_due(&files, &data));
        assert!(restore_on_first_access(&files, &data, &storage, &games, 1_762_100_100).is_none(), "once");
        mirror_now(&files, &data, &mirror_dir, &[], false, &games, 1_762_100_200);
        let after = all_files(&mirror_dir);
        assert_eq!(after[&format!("saves/{ZELDA}/Zelda.srm")].0, b"one-minute");
        let old: Vec<&String> = after.iter().filter(|(_, f)| f.0 == b"40-hour-zelda" || f.0 == moment("boss-door")).map(|(p, _)| p).filter(|p| p.starts_with(EARLIER_DIR)).collect();
        assert_eq!(old.len(), 2, "{:?}", after.keys());
        assert_eq!(old[0].split('/').nth(1), old[1].split('/').nth(1), "one folder: {old:?}");
    }

    /// Save mirror turned off by the player: nothing is restored on its own.
    #[test]
    fn a_mirror_turned_off_restores_nothing_on_its_own() {
        let d = TestDir::new("mirror-late-off");
        let (storage, _mirror_dir, files, data, games) = reinstalled_and_played(&d);
        Prefs { enabled: false, ..Prefs::default() }.save(&data).unwrap();
        assert!(restore_on_first_access(&files, &data, &storage, &games, 1_762_100_000).is_none());
        assert!(!files.join(format!("saves/{MARIO}")).exists());
    }

    /// A PSP's fonts, plugins and textures are no saves: they don't go into the mirror, don't come out of an older one, and
    /// don't make a game one that has saves here. A 3DS's `nand` and a Wii's `title` are.
    #[test]
    fn a_psps_system_folders_are_neither_mirrored_nor_brought_back() {
        const PSP: &str = "00000000000000cc";
        const OTHER: &str = "00000000000000dd";
        let d = TestDir::new("mirror-psp-system");
        let (files, data, mirror_dir) = (d.join("files"), d.join("files/handheld"), d.join("storage/pocket-ui"));
        fs::create_dir_all(&data).unwrap();
        for name in ["NAND", "nand", "PLUGINS", "TEXTURES", "SAVEDATA"] {
            write_at(&files, &format!("saves/{PSP}/PSP/{name}/x/DATA.BIN"), name.as_bytes(), 1_000);
        }
        write_at(&files, &format!("saves/{OTHER}/nand/data/save.bin"), b"3ds", 1_000);
        write_at(&files, &format!("saves/{OTHER}/Wii/title/save.bin"), b"wii", 1_000);
        mirror_now(&files, &data, &mirror_dir, &[], false, &[], 2_000);
        let saves: Vec<String> = all_files(&mirror_dir).into_keys().filter(|n| n.starts_with("saves/")).collect();
        assert_eq!(saves, [format!("saves/{PSP}/PSP/SAVEDATA/x/DATA.BIN"), format!("saves/{OTHER}/Wii/title/save.bin"), format!("saves/{OTHER}/nand/data/save.bin")]);

        // An older mirror has them.
        write_at(&mirror_dir, &format!("saves/{PSP}/PSP/NAND/x/DATA.BIN"), b"theirs", 1_000);
        let fresh = d.join("fresh");
        fs::create_dir_all(fresh.join("handheld")).unwrap();
        write_at(&fresh, &format!("saves/{PSP}/PSP/NAND/own.pgf"), b"own", 1_000);
        assert!(!has_local_saves(&fresh, PSP), "fonts alone are no save");
        let report = restore_from_mirror(&fresh, &fresh.join("handheld"), &mirror_dir, &[], 3_000);
        assert_eq!(report.failed, 0, "{report:?}");
        assert_eq!(fs::read(fresh.join(format!("saves/{PSP}/PSP/SAVEDATA/x/DATA.BIN"))).unwrap(), b"SAVEDATA");
        assert_eq!(fs::read(fresh.join(format!("saves/{PSP}/PSP/NAND/own.pgf"))).unwrap(), b"own");
        assert!(!fresh.join(format!("saves/{PSP}/PSP/NAND/x")).exists());
        assert!(mirror_dir.join(format!("saves/{PSP}/PSP/NAND/x/DATA.BIN")).exists(), "it stays in the mirror");
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_never_followed_on_read_write_or_restore() {
        let d = TestDir::new("mirror-symlinks");
        let app_files = d.join("files");
        let view_data = app_files.join("handheld");
        let mirror_dir = d.join("storage/emulated/0/pocket-ui");
        let outside = d.join("outside");
        fs::create_dir_all(&view_data).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let secret = outside.join("secret.txt");
        let victim = outside.join("victim.txt");
        fs::write(&secret, b"TOP-SECRET").unwrap();
        fs::write(&victim, b"DO-NOT-TOUCH").unwrap();

        // 1. Source symlink inside private saves -> must NOT copy secret into mirror.
        fs::create_dir_all(app_files.join(format!("saves/{ZELDA}"))).unwrap();
        std::os::unix::fs::symlink(&secret, app_files.join(format!("saves/{ZELDA}/stolen.srm"))).unwrap();
        // Valid save beside it -> must still be mirrored cleanly.
        write_at(&app_files, &format!("saves/{ZELDA}/legit.srm"), b"legit-save", 1_000);

        // 2. Destination file symlink inside mirror -> must NOT overwrite external victim.
        fs::create_dir_all(mirror_dir.join(format!("saves/{MARIO}"))).unwrap();
        std::os::unix::fs::symlink(&victim, mirror_dir.join(format!("saves/{MARIO}/Mario.srm"))).unwrap();
        write_at(&app_files, &format!("saves/{MARIO}/Mario.srm"), b"attacker-payload", 5_000);

        // 3. Destination intermediate directory symlink (settings -> outside).
        let outside_settings = outside.join("escaped-settings");
        fs::create_dir_all(&outside_settings).unwrap();
        std::os::unix::fs::symlink(&outside_settings, mirror_dir.join("settings")).unwrap();
        write_at(&view_data, "settings.json", br#"{"onboarded":true}"#, 2_000);

        let games = vec![
            known(ZELDA, "gba", "Zelda.gba", "Zelda"),
            known(MARIO, "snes", "Mario.sfc", "Mario"),
        ];
        let report = mirror_now(&app_files, &view_data, &mirror_dir, &[], false, &games, 1_762_000_000);

        assert!(report.symlinks_blocked >= 3, "expected all symlink attacks blocked: {report:?}");
        assert!(!mirror_dir.join(format!("saves/{ZELDA}/stolen.srm")).exists(), "source symlink must not be copied");
        assert_eq!(fs::read(mirror_dir.join(format!("saves/{ZELDA}/legit.srm"))).unwrap(), b"legit-save");
        assert_eq!(fs::read(&victim).unwrap(), b"DO-NOT-TOUCH", "destination file symlink target must stay untouched");
        assert!(!outside_settings.join("settings.json").exists(), "destination dir symlink must not escape mirror");

        // 4. Symlink inside mirror during restore -> must NOT copy external file into app_files.
        let fresh_files = d.join("fresh-files");
        let fresh_data = fresh_files.join("handheld");
        fs::create_dir_all(&fresh_data).unwrap();
        std::os::unix::fs::symlink(&secret, mirror_dir.join(format!("saves/{ZELDA}/injected.srm"))).unwrap();
        let restore = restore_from_mirror(&fresh_files, &fresh_data, &mirror_dir, &games, 1_762_000_100);
        assert!(restore.symlinks_blocked >= 1);
        assert!(!fresh_files.join(format!("saves/{ZELDA}/injected.srm")).exists());
        assert_eq!(fs::read(fresh_files.join(format!("saves/{ZELDA}/legit.srm"))).unwrap(), b"legit-save");
    }

    #[test]
    fn fresh_install_detects_mirror_on_card_remaps_keys_and_restores_settings() {
        let d = TestDir::new("mirror-fresh-restore");
        let (storage, _internal, card) = setup_storage(&d);
        let mirror_dir = card.join("pocket-ui");

        // Handheld A: mirror saves, states, and central settings onto removable card.
        let dev_a_files = d.join("dev-a/files");
        let dev_a_data = dev_a_files.join("handheld");
        fs::create_dir_all(&dev_a_data).unwrap();
        write_at(&dev_a_files, &format!("saves/{ZELDA}/Zelda.srm"), b"40-hour-zelda", 1_000);
        write_at(&dev_a_files, &format!("states/{ZELDA}/Zelda.pstate.auto.z"), &moment("boss-door"), 2_000);
        write_at(&dev_a_files, "launcher.json", br#"{"preferred_apps":{"ps2":"xyz.aethersx2.android"}}"#, 1_500);
        write_at(&dev_a_data, "settings.json", br#"{"onboarded":true,"theme":"shelf","language":"de"}"#, 1_600);
        write_at(&dev_a_data, "favorites.json", br#"[{"system":"gba","name":"Zelda"}]"#, 1_700);
        write_at(&dev_a_data, "game-settings/gba.json", br#"{"look":"lcd"}"#, 1_800);
        // A smart shelf that excludes something is in no other file.
        let not_shelf = br#"{"version":1,"shelves":[{"tag":"00112233445566778899aabbccddeeff","body":{"name":"No sports","picks":{},"exclude":{"family":["sports"]},"pinned":true}}],"gone":[],"dropped":[]}"#;
        write_at(&dev_a_data, "smart-shelves.json", not_shelf, 1_850);

        let dev_a_games = vec![known(ZELDA, "gba", "Zelda.gba", "Zelda")];
        let mirrored = mirror_now(&dev_a_files, &dev_a_data, &mirror_dir, &[], false, &dev_a_games, 1_762_000_000);
        assert_eq!(mirrored.error, None);
        assert_eq!(mirrored.mirrored_games, 1);

        // Plant an unlisted/untrusted file inside mirror settings to prove restore ignores it.
        write_at(&mirror_dir, "settings/untrusted.json", br#"{"evil":true}"#, 1_900);

        // Handheld B: fresh install where Zelda has a DIFFERENT document key (different volume/folder).
        let dev_b_files = d.join("dev-b/files");
        let dev_b_data = dev_b_files.join("handheld");
        fs::create_dir_all(&dev_b_data).unwrap();
        assert!(is_fresh_install(&dev_b_files, &dev_b_data));

        let dev_b_games = vec![known(ZELDA_NEW_DEV, "gba", "Zelda.gba", "Zelda")];
        let restored = startup_restore_if_fresh(&dev_b_files, &dev_b_data, &storage, &dev_b_games, 1_762_001_000)
            .expect("fresh install must detect mirror on removable card");
        assert_eq!(restored.target.id, "1234-ABCD");
        assert_eq!(restored.report.error, None);
        assert_eq!(restored.report.restored_games, 1);
        assert_eq!(restored.report.settings_files, 5);
        assert_eq!(fs::read(dev_b_data.join("smart-shelves.json")).unwrap(), not_shelf);
        assert_eq!(crate::curator::prefs::Prefs::load(&dev_b_data).shelves[0].name, "No sports");

        // Verify saves & states arrived under Device B's remapped key with preserved mtimes.
        assert_eq!(fs::read(dev_b_files.join(format!("saves/{ZELDA_NEW_DEV}/Zelda.srm"))).unwrap(), b"40-hour-zelda");
        assert_eq!(fs::read(dev_b_files.join(format!("states/{ZELDA_NEW_DEV}/Zelda.pstate.auto.z"))).unwrap(), moment("boss-door"));
        assert_eq!(written_ms(&dev_b_files.join(format!("saves/{ZELDA_NEW_DEV}/Zelda.srm"))) / 1000, 1_000);
        assert_eq!(written_ms(&dev_b_files.join(format!("states/{ZELDA_NEW_DEV}/Zelda.pstate.auto.z"))) / 1000, 2_000);
        // Central settings restored, untrusted file ignored.
        assert_eq!(fs::read(dev_b_data.join("settings.json")).unwrap(), br#"{"onboarded":true,"theme":"shelf","language":"de"}"#);
        assert_eq!(fs::read(dev_b_data.join("favorites.json")).unwrap(), br#"[{"system":"gba","name":"Zelda"}]"#);
        assert_eq!(fs::read(dev_b_data.join("game-settings/gba.json")).unwrap(), br#"{"look":"lcd"}"#);
        assert_eq!(fs::read(dev_b_files.join("launcher.json")).unwrap(), br#"{"preferred_apps":{"ps2":"xyz.aethersx2.android"}}"#);
        assert!(!dev_b_data.join("untrusted.json").exists());
        // Mirror prefs now point back at the discovered card automatically.
        let prefs = Prefs::load(&dev_b_data);
        assert!(prefs.enabled && prefs.volume == "1234-ABCD");

        // Second startup is no longer fresh and returns None.
        assert!(!is_fresh_install(&dev_b_files, &dev_b_data));
        assert!(startup_restore_if_fresh(&dev_b_files, &dev_b_data, &storage, &dev_b_games, 1_762_001_100).is_none());
    }

    #[test]
    fn restore_rejects_corrupted_or_truncated_mirror_files() {
        let d = TestDir::new("mirror-corrupt-restore");
        let app_files = d.join("dev-a/files");
        let view_data = app_files.join("handheld");
        let mirror_dir = d.join("storage/emulated/0/pocket-ui");
        fs::create_dir_all(&view_data).unwrap();
        write_at(&app_files, &format!("saves/{ZELDA}/Zelda.srm"), b"whole-save-bytes", 1_000);

        let games = vec![known(ZELDA, "gba", "Zelda.gba", "Zelda")];
        mirror_now(&app_files, &view_data, &mirror_dir, &[], false, &games, 1_762_000_000);

        // Corrupt the mirrored save without updating mirror.json (simulates cut Syncthing transfer).
        write_at(&mirror_dir, &format!("saves/{ZELDA}/Zelda.srm"), b"cut", 1_000);

        let fresh_files = d.join("dev-b/files");
        let fresh_data = fresh_files.join("handheld");
        fs::create_dir_all(&fresh_data).unwrap();
        let report = restore_from_mirror(&fresh_files, &fresh_data, &mirror_dir, &games, 1_762_000_100);
        assert_eq!(report.corrupt_skipped, 1);
        assert_eq!(report.restored_games, 0);
        assert!(!fresh_files.join(format!("saves/{ZELDA}/Zelda.srm")).exists());
    }

    #[test]
    fn standalone_emulator_saves_are_snapshotted_and_missing_emulators_skipped() {
        let d = TestDir::new("mirror-standalone");
        let (_storage, internal, _card) = setup_storage(&d);
        let app_files = d.join("files");
        let view_data = app_files.join("handheld");
        let mirror_dir = internal.join("pocket-ui");
        fs::create_dir_all(&view_data).unwrap();

        // Populate all 5 standalone emulator families under /storage/emulated/0.
        write_at(&internal, "dolphin-emu/GC/MemoryCardA.USA.raw", b"gc-memcard", 1_000);
        write_at(&internal, "dolphin-emu/Wii/title/00010000/524d4745/data/banner.bin", b"wii-galaxy", 1_100);
        // Wii system IOS under 00000001 must be excluded.
        write_at(&internal, "dolphin-emu/Wii/title/00000001/00000002/data/ios.bin", b"wii-ios", 1_100);
        write_at(&internal, "dolphin-emu/StateSaves/RMGE01.s01", b"dolphin-state", 1_200);

        write_at(&internal, "duckstation/memcards/shared_card_1.mcd", b"ps1-card", 1_300);
        write_at(&internal, "duckstation/savestates/SLUS-00001_1.sav", b"ps1-state", 1_350);

        write_at(&internal, "PSP/SAVEDATA/ULUS10041/DATA.BIN", b"psp-save", 1_400);
        write_at(&internal, "PSP/PPSSPP_STATE/ULUS10041_1.ppst", b"psp-state", 1_450);

        write_at(&internal, "NetherSX2/memcards/Mcd001.ps2", b"ps2-40h-save", 1_500);
        write_at(&internal, "NetherSX2/sstates/SLUS-20062.01.p2s", b"ps2-state", 1_550);

        write_at(
            &internal,
            "Azahar/sdmc/Nintendo 3DS/00000000000000000000000000000000/00000000000000000000000000000000/title/00040000/00030800/data/00000001/save.dat",
            b"3ds-save",
            1_600,
        );
        // Installed 3DS CIA content binary must be excluded.
        write_at(
            &internal,
            "Azahar/sdmc/Nintendo 3DS/00000000000000000000000000000000/00000000000000000000000000000000/title/00040000/00030800/content/00000000.app",
            b"huge-3ds-rom",
            1_600,
        );
        write_at(&internal, "Azahar/states/0004000000030800.cst", b"3ds-state", 1_650);

        // Lock/temp files inside emulator dirs must be ignored.
        write_at(&internal, "NetherSX2/memcards/Mcd001.ps2.lock", b"lock", 1_650);

        let roots = vec![internal.clone()];
        let report = mirror_now(&app_files, &view_data, &mirror_dir, &roots, true, &[], 1_762_000_000);
        assert_eq!(report.error, None);
        assert_eq!(
            report.standalone_emulators,
            vec!["azahar", "dolphin", "duckstation", "nethersx2", "ppsspp"]
        );
        assert_eq!(report.standalone_files, 11);

        // Verify snapshots landed under pocket-ui/standalone-saves/<emulator>/...
        assert_eq!(fs::read(mirror_dir.join("standalone-saves/dolphin/GC/MemoryCardA.USA.raw")).unwrap(), b"gc-memcard");
        assert_eq!(fs::read(mirror_dir.join("standalone-saves/dolphin/Wii/title/00010000/524d4745/data/banner.bin")).unwrap(), b"wii-galaxy");
        assert!(!mirror_dir.join("standalone-saves/dolphin/Wii/title/00000001/00000002/data/ios.bin").exists());
        assert_eq!(fs::read(mirror_dir.join("standalone-saves/duckstation/memcards/shared_card_1.mcd")).unwrap(), b"ps1-card");
        assert_eq!(fs::read(mirror_dir.join("standalone-saves/ppsspp/SAVEDATA/ULUS10041/DATA.BIN")).unwrap(), b"psp-save");
        assert_eq!(fs::read(mirror_dir.join("standalone-saves/nethersx2/memcards/Mcd001.ps2")).unwrap(), b"ps2-40h-save");
        assert!(!mirror_dir.join("standalone-saves/nethersx2/memcards/Mcd001.ps2.lock").exists());
        assert_eq!(
            fs::read(mirror_dir.join("standalone-saves/azahar/sdmc/Nintendo 3DS/00000000000000000000000000000000/00000000000000000000000000000000/title/00040000/00030800/data/00000001/save.dat")).unwrap(),
            b"3ds-save"
        );
        assert!(!mirror_dir.join("standalone-saves/azahar/sdmc/Nintendo 3DS/00000000000000000000000000000000/00000000000000000000000000000000/title/00040000/00030800/content/00000000.app").exists());

        // Source emulator folder stays completely untouched (read-only).
        assert!(!internal.join("NetherSX2/.pocket-ui-lock").exists());
        assert_eq!(fs::read(internal.join("NetherSX2/memcards/Mcd001.ps2")).unwrap(), b"ps2-40h-save");

        // Newer standalone snapshot in mirror is NEVER overwritten by an older source file.
        write_at(&mirror_dir, "standalone-saves/nethersx2/memcards/Mcd001.ps2", b"ps2-60h-newer", 9_000);
        let r2 = mirror_now(&app_files, &view_data, &mirror_dir, &roots, true, &[], 1_762_000_100);
        assert_eq!(fs::read(mirror_dir.join("standalone-saves/nethersx2/memcards/Mcd001.ps2")).unwrap(), b"ps2-60h-newer");
        assert_eq!(r2.preserved_newer, 1);

        // Missing emulators are cleanly skipped with NO empty directories created.
        let sparse_dir = d.join("sparse");
        let sparse_internal = sparse_dir.join("emulated/0");
        let sparse_mirror = sparse_internal.join("pocket-ui");
        let sparse_files = d.join("sparse-files");
        let sparse_data = sparse_files.join("handheld");
        fs::create_dir_all(&sparse_data).unwrap();
        write_at(&sparse_internal, "PSP/SAVEDATA/GAME1/SAVE.BIN", b"only-psp", 2_000);
        let sparse_report = mirror_now(&sparse_files, &sparse_data, &sparse_mirror, &[sparse_internal], true, &[], 1_762_000_200);
        assert_eq!(sparse_report.standalone_emulators, vec!["ppsspp"]);
        assert!(sparse_mirror.join("standalone-saves/ppsspp/SAVEDATA/GAME1/SAVE.BIN").exists());
        for absent in ["dolphin", "duckstation", "nethersx2", "azahar"] {
            assert!(!sparse_mirror.join(format!("standalone-saves/{absent}")).exists(), "{absent} should not be created");
        }
    }

    #[cfg(unix)]
    #[test]
    fn standalone_symlink_inside_emulator_folder_is_never_followed() {
        let d = TestDir::new("mirror-standalone-symlink");
        let (_storage, internal, _card) = setup_storage(&d);
        let app_files = d.join("files");
        let view_data = app_files.join("handheld");
        let mirror_dir = internal.join("pocket-ui");
        let outside = d.join("outside");
        fs::create_dir_all(&view_data).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let secret = outside.join("private.key");
        fs::write(&secret, b"PRIVATE-SECRET").unwrap();
        write_at(&internal, "NetherSX2/memcards/real.ps2", b"real-ps2-save", 1_000);
        std::os::unix::fs::symlink(&secret, internal.join("NetherSX2/memcards/evil.ps2")).unwrap();

        let report = mirror_now(&app_files, &view_data, &mirror_dir, &[internal], true, &[], 1_762_000_000);
        assert!(report.symlinks_blocked >= 1);
        assert!(mirror_dir.join("standalone-saves/nethersx2/memcards/real.ps2").exists());
        assert!(!mirror_dir.join("standalone-saves/nethersx2/memcards/evil.ps2").exists());
    }

    #[test]
    fn torn_read_while_emulator_writes_keeps_previous_good_snapshot_and_leaves_no_tmp() {
        let d = TestDir::new("mirror-torn-read");
        let (_storage, internal, _card) = setup_storage(&d);
        let app_files = d.join("files");
        let view_data = app_files.join("handheld");
        let mirror_dir = internal.join("pocket-ui");
        fs::create_dir_all(&view_data).unwrap();

        let src_rel = "NetherSX2/memcards/Mcd001.ps2";
        write_at(&internal, src_rel, b"good-v1-backup", 1_000);
        let first = mirror_now(&app_files, &view_data, &mirror_dir, &[internal.clone()], true, &[], 1_762_000_000);
        assert_eq!(first.standalone_files, 1);

        // Update source to v2, then simulate the emulator mutating it mid-read during snapshot copy.
        write_at(&internal, src_rel, b"in-flight-v2", 2_000);
        set_mid_copy_hook(Box::new(|src: &Path| {
            fs::write(src, b"mutated-mid-copy-v3").unwrap();
            set_mtime_secs(src, 3_000);
        }));
        let second = mirror_now(&app_files, &view_data, &mirror_dir, &[internal.clone()], true, &[], 1_762_000_100);
        assert_eq!(second.busy, 1, "mutated source must be detected as busy/torn: {second:?}");
        // Previous good snapshot must stay intact, and no .tmp files may remain.
        let snap = mirror_dir.join("standalone-saves/nethersx2/memcards/Mcd001.ps2");
        assert_eq!(fs::read(&snap).unwrap(), b"good-v1-backup");
        let entries: Vec<String> = fs::read_dir(snap.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["Mcd001.ps2"], "no .tmp leftovers allowed: {entries:?}");

        // Next pass (now stable) captures v3 cleanly.
        let third = mirror_now(&app_files, &view_data, &mirror_dir, &[internal], true, &[], 1_762_000_200);
        assert_eq!(third.busy, 0);
        assert_eq!(fs::read(&snap).unwrap(), b"mutated-mid-copy-v3");
    }

    #[test]
    fn running_game_lock_skips_game_without_blocking() {
        let d = TestDir::new("mirror-busy-lock");
        let app_files = d.join("files");
        let view_data = app_files.join("handheld");
        let mirror_dir = d.join("storage/emulated/0/pocket-ui");
        fs::create_dir_all(&view_data).unwrap();
        write_at(&app_files, &format!("saves/{ZELDA}/Zelda.srm"), b"playing-now", 1_000);

        let _lock = crate::save_copy::try_lock_game(&app_files, ZELDA).unwrap().expect("acquired game lock");
        let report = mirror_now(&app_files, &view_data, &mirror_dir, &[], false, &[], 1_762_000_000);
        assert_eq!(report.busy, 1);
        assert_eq!(report.copied_files, 0);
        assert!(!mirror_dir.join(format!("saves/{ZELDA}/Zelda.srm")).exists());
    }

    #[test]
    fn file_source_rule_mirror_prefs_state_and_manifest() {
        let d = TestDir::new("mirror-file-rule");
        let prefs_seed = serde_json::to_vec(&Prefs {
            enabled: true,
            volume: "1234-ABCD".into(),
            standalone: false,
        })
        .unwrap();
        for (label, bytes) in crate::file_faults::faults(&prefs_seed) {
            let dir = d.join(format!("prefs-{label}"));
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join(PREFS_FILE);
            if let Some(b) = bytes {
                fs::write(&path, b).unwrap();
            }
            let got = Prefs::load(&dir);
            if label == "valid" {
                assert_eq!(got.volume, "1234-ABCD");
                assert!(!got.standalone);
            }
        }

        let state_seed = serde_json::to_vec(&MirrorState {
            mirror_dir: "/storage/emulated/0/pocket-ui".into(),
            last_updated: 1_762_000_000,
            ..Default::default()
        })
        .unwrap();
        for (label, bytes) in crate::file_faults::faults(&state_seed) {
            let dir = d.join(format!("state-{label}"));
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join(STATE_FILE);
            if let Some(b) = bytes {
                fs::write(&path, b).unwrap();
            }
            let got = MirrorState::load(&dir);
            if label == "valid" {
                assert_eq!(got.last_updated, 1_762_000_000);
            }
        }

        let manifest_seed = serde_json::to_vec(&MirrorManifest {
            format: FORMAT,
            app: "pocket-ui".into(),
            updated: 1_762_000_000,
            ..Default::default()
        })
        .unwrap();
        for (label, bytes) in crate::file_faults::faults(&manifest_seed) {
            let dir = d.join(format!("manifest-{label}"));
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join(MANIFEST);
            if let Some(b) = bytes {
                fs::write(&path, b).unwrap();
            }
            let got = MirrorManifest::load(&dir);
            if label == "valid" {
                assert_eq!(got.unwrap().unwrap().updated, 1_762_000_000);
            }
        }
    }

    /// The class behind "cheats/ is an allowed settings folder": Android's downloaded cheat database (`cheat_data::android_pack`,
    /// its description and a download's leftovers) lies in that folder beside the per-game switches, and the account files of
    /// RetroAchievements and RomM lie beside the settings. None of them is a setting: the mirror never copies them out and a
    /// restore never writes them back, whatever a mirror folder holds. The pack here is small on purpose, so no size cap is
    /// what keeps it out.
    #[test]
    fn mirror_and_restore_never_carry_the_cheat_database_or_account_secrets() {
        let d = TestDir::new("mirror-no-downloads-no-secrets");
        let app_files = d.join("files");
        let view_data = app_files.join("handheld");
        let mirror_dir = d.join("storage/emulated/0/pocket-ui");
        fs::create_dir_all(&view_data).unwrap();
        let pack = crate::cheat_data::android_pack(&view_data);
        let pack_rel = pack.strip_prefix(&view_data).unwrap().to_str().unwrap().to_string();
        write_at(&view_data, &pack_rel, b"PUICHT01-local-pack", 1_000);
        write_at(&view_data, "cheats/download.json", br#"{"sha256":"x"}"#, 1_000);
        write_at(&view_data, "cheats/.legacy.part", b"half", 1_000);
        write_at(&view_data, "cheats/gba/Zelda.json", br#"{"on":[1]}"#, 1_100);
        let ra = crate::achievements::account::FILE;
        write_at(&view_data, ra, br#"{"token":"ra-secret"}"#, 1_200);
        write_at(&app_files, ra, br#"{"token":"ra-secret"}"#, 1_200);
        let romm = crate::romm::dir(&view_data);
        let romm_rel = romm.strip_prefix(&view_data).unwrap().to_str().unwrap().to_string();
        write_at(&view_data, &format!("{romm_rel}/account.json"), br#"{"password":"romm-secret"}"#, 1_200);
        write_at(&view_data, &format!("{romm_rel}/token"), b"romm-token", 1_200);

        let report = mirror_now(&app_files, &view_data, &mirror_dir, &[], false, &[], 1_762_000_000);
        assert_eq!(report.error, None);
        assert_eq!(
            fs::read(mirror_dir.join("settings/cheats/gba/Zelda.json")).unwrap(),
            br#"{"on":[1]}"#,
            "the per-game cheat switches are settings and are mirrored"
        );
        let mut mirrored = Vec::new();
        let mut sym = 0;
        walk_regular_files(&mirror_dir, &[], 12, 1000, u64::MAX, &mut Vec::new(), &mut mirrored, &mut sym);
        for (parts, path) in &mirrored {
            let rel = parts.join("/");
            let bytes = fs::read(path).unwrap();
            assert!(!rel.ends_with("cht.pack") && !rel.ends_with("download.json") && !rel.ends_with(".part"), "download mirrored: {rel}");
            assert!(!rel.contains(ra) && !rel.contains("romm"), "account file mirrored: {rel}");
            for secret in [&b"ra-secret"[..], b"romm-secret", b"romm-token", b"PUICHT01"] {
                assert!(!bytes.windows(secret.len()).any(|w| w == secret), "{rel} carries a secret or the pack");
            }
        }

        // A mirror folder that holds them anyway (another tool, an older build): a restore leaves them out and the local
        // pack untouched.
        for (rel, bytes) in [
            (format!("settings/{pack_rel}"), &b"PUICHT01-foreign"[..]),
            ("settings/cheats/download.json".to_string(), b"{}"),
            (format!("settings/{ra}"), br#"{"token":"foreign"}"#),
            (format!("settings/{romm_rel}/account.json"), br#"{"password":"foreign"}"#),
        ] {
            write_at(&mirror_dir, &rel, bytes, 5_000);
        }
        let fresh_files = d.join("dev-b/files");
        let fresh_data = fresh_files.join("handheld");
        fs::create_dir_all(&fresh_data).unwrap();
        let restored = restore_from_mirror(&fresh_files, &fresh_data, &mirror_dir, &[], 1_762_000_100);
        assert_eq!(restored.error, None);
        assert_eq!(fs::read(fresh_data.join("cheats/gba/Zelda.json")).unwrap(), br#"{"on":[1]}"#, "switches come back");
        assert!(!crate::cheat_data::android_pack(&fresh_data).exists(), "a restore never writes the cheat database");
        assert!(!fresh_data.join("cheats/download.json").exists());
        assert!(!fresh_data.join(ra).exists() && !fresh_files.join(ra).exists());
        assert!(!crate::romm::dir(&fresh_data).exists());
        let again = restore_from_mirror(&app_files, &view_data, &mirror_dir, &[], 1_762_000_200);
        assert_eq!(again.error, None);
        assert_eq!(fs::read(&pack).unwrap(), b"PUICHT01-local-pack", "the downloaded pack stays as it is");
    }

    #[test]
    fn armsx2_standalone_saves_and_extended_user_configs_mirror_and_restore() {
        let d = TestDir::new("mirror-armsx2-configs");
        let app_files = d.join("files");
        let view_data = app_files.join("handheld");
        let vol_root = d.join("storage/emulated/0");
        let mirror_dir = vol_root.join("pocket-ui");
        fs::create_dir_all(&view_data).unwrap();

        // All 4 newly allowlisted user config files mirror and restore cleanly.
        for (name, body) in [
            ("shelf_space.json", br#"{"open":true}"#.as_slice()),
            ("softpatches.json", br#"{"gba/game.gba":"patch.ips"}"#.as_slice()),
            ("controllers.json", br#"{"order":["pad1"]}"#.as_slice()),
            ("fallback.json", br#"{"ps2/ssx3.chd":"armsx2"}"#.as_slice()),
        ] {
            write_at(&view_data, name, body, 1_000);
        }
        // ARMSX2 saves under all 3 official package IDs are discovered and snapshotted.
        for pkg in ["com.armsx2", "come.nanodata.armsx2", "com.armsx2.nightly"] {
            let sub_root = d.join(format!("vol-{pkg}"));
            let sub_mirror = sub_root.join("pocket-ui");
            write_at(&sub_root, &format!("Android/data/{pkg}/files/memcards/Mcd001.ps2"), b"PS2-MEMCARD", 1_100);
            write_at(&sub_root, &format!("Android/data/{pkg}/files/sstates/SLUS.01.p2s"), b"PS2-STATE", 1_100);
            let rep = mirror_now(&app_files, &view_data, &sub_mirror, &[sub_root], true, &[], 1_762_000_000);
            assert_eq!(rep.error, None, "pkg={pkg}");
            assert_eq!(fs::read(sub_mirror.join("standalone-saves/armsx2/memcards/Mcd001.ps2")).unwrap(), b"PS2-MEMCARD", "pkg={pkg}");
            assert_eq!(fs::read(sub_mirror.join("standalone-saves/armsx2/sstates/SLUS.01.p2s")).unwrap(), b"PS2-STATE", "pkg={pkg}");
        }

        let report = mirror_now(&app_files, &view_data, &mirror_dir, &[vol_root], false, &[], 1_762_000_000);
        assert_eq!(report.error, None);
        let fresh_files = d.join("fresh/files");
        let fresh_view = fresh_files.join("handheld");
        fs::create_dir_all(&fresh_view).unwrap();
        let restored = restore_from_mirror(&fresh_files, &fresh_view, &mirror_dir, &[], 1_762_000_100);
        assert_eq!(restored.error, None);
        for name in ["shelf_space.json", "softpatches.json", "controllers.json", "fallback.json"] {
            assert_eq!(fs::read(fresh_view.join(name)).unwrap(), fs::read(view_data.join(name)).unwrap(), "{name} restored");
        }
    }

    #[test]
    fn background_mirror_skips_when_background_io_is_paused() {
        let _lock = crate::covers::READER_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let d = TestDir::new("mirror-paused-skip");
        let app_files = d.join("files");
        let view_data = app_files.join("handheld");
        let mirror_dir = d.join("storage/emulated/0/pocket-ui");
        fs::create_dir_all(&view_data).unwrap();
        let key = "a1b2c3d4e5f60708";
        write_at(&app_files, &format!("saves/{key}/Game.srm"), b"SAVE-BYTES", 1_000);
        crate::save_copy::mark_pending(&app_files, key).unwrap();

        let _pause = crate::background_io::pause_for_update();
        assert!(crate::background_io::paused());
        let skipped = try_mirror_now(&app_files, &view_data, &mirror_dir, &[], false, &[], 1_762_000_000);
        assert!(skipped.is_none(), "background mirror must skip immediately while background_io::paused()");
        assert!(!mirror_dir.join(format!("saves/{key}/Game.srm")).exists(), "no save file should be copied while paused");
        assert!(!mirror_dir.join(MANIFEST).exists(), "mirror.json must not be written while paused");
        assert_eq!(crate::save_copy::pending(&app_files), vec![key.to_string()], "pending key stays queued");
    }

    #[test]
    fn background_mirror_aborts_mid_run_without_final_fsync_or_clearing_pending() {
        let d = TestDir::new("mirror-paused-mid");
        let app_files = d.join("files");
        let view_data = app_files.join("handheld");
        let mirror_dir = d.join("storage/emulated/0/pocket-ui");
        fs::create_dir_all(&view_data).unwrap();
        let key1 = "1111111111111111";
        let key2 = "2222222222222222";
        write_at(&app_files, &format!("saves/{key1}/First.srm"), b"FIRST", 1_000);
        write_at(&app_files, &format!("saves/{key2}/Second.srm"), b"SECOND", 1_000);
        crate::save_copy::mark_pending(&app_files, key1).unwrap();
        crate::save_copy::mark_pending(&app_files, key2).unwrap();

        // Pause triggers once the first game's save has been copied.
        let mirrored_first = mirror_dir.join(format!("saves/{key1}/First.srm"));
        let rep = mirror_now_inner(
            &app_files,
            &view_data,
            &mirror_dir,
            &[],
            false,
            &[],
            1_762_000_000,
            &|| mirrored_first.exists(),
        );
        assert!(rep.paused, "mirror pass must abort when pause fires mid-run");
        assert!(mirrored_first.exists(), "first game finished before pause");
        assert!(!mirror_dir.join(format!("saves/{key2}/Second.srm")).exists(), "second game must not start once paused");
        assert!(!mirror_dir.join(MANIFEST).exists(), "final manifest fsync must be skipped when paused");
        assert_eq!(crate::save_copy::pending(&app_files).len(), 2, "pending keys must stay queued until a full pass");

        // Next idle pass completes cleanly without re-copying the already mirrored first game.
        let done = mirror_now(&app_files, &view_data, &mirror_dir, &[], false, &[], 1_762_000_100);
        assert!(!done.paused);
        assert_eq!(done.unchanged_files, 1);
        assert_eq!(done.copied_files, 1);
        assert!(mirror_dir.join(format!("saves/{key2}/Second.srm")).exists());
        assert!(mirror_dir.join(MANIFEST).exists());
        assert!(crate::save_copy::pending(&app_files).is_empty());
    }

    /// The mirror's Continue goes through every promise of a writer from outside (`moments::tests::from_outside`).
    #[test]
    fn a_continue_of_the_mirror_keeps_what_every_writer_from_outside_promises() {
        use crate::moments::tests::from_outside::{check, Route, Source};
        check("mirror", &|set, file| {
            let d = TestDir::in_memory("mirror-moment");
            let (files, mirror_dir) = (d.join("files"), d.join("storage/emulated/0/pocket-ui"));
            let view_data = files.join("handheld");
            fs::create_dir_all(&view_data).unwrap();
            let rel = format!("states/{ZELDA}/Zelda.pstate.auto.z");
            write_at(&mirror_dir, &rel, file, 1_762_000_000);
            let base = files.join(format!("states/{ZELDA}/Zelda"));
            set(&base);
            let from = mirror_dir.join(&rel);
            let data = files.clone();
            Route {
                keep: Box::new(d),
                base,
                data,
                rotates: false,
                source: Source::File(Box::new(move |p| p == from)),
                run: Box::new(move || {
                    let games = [known(ZELDA, "gba", "Zelda.gba", "Zelda")];
                    restore_from_mirror(&files, &view_data, &mirror_dir, &games, 1_762_100_000).restored_games == 1
                }),
            }
        });
    }

    /// A game's private files and the mark stay in the app's folder, and one in somebody's mirror means nothing here.
    #[test]
    fn private_names_never_leave() {
        let d = TestDir::new("mirror-private");
        let (files, mirror_dir) = (d.join("files"), d.join("storage/emulated/0/pocket-ui"));
        let data = files.join("handheld");
        fs::create_dir_all(&data).unwrap();
        let private = ["Zelda.pstate.auto.z.held", ".pui-0123456789abcdef-1.new", ".pui-empty/notes.txt", ".pui-empty/a/b.srm"].map(|n| format!("states/{ZELDA}/{n}"));
        write_at(&files, &format!("states/{ZELDA}/Zelda.pstate.auto.z"), &moment("A"), 2_000);
        for name in &private {
            write_at(&files, name, b"private", 2_000);
        }
        let games = [known(ZELDA, "gba", "Zelda.gba", "Zelda")];
        assert_eq!(mirror_now(&files, &data, &mirror_dir, &[], false, &games, 1_762_000_000).copied_files, 1);
        assert!(mirror_dir.join(format!("states/{ZELDA}/Zelda.pstate.auto.z")).exists());
        for name in &private {
            assert!(!mirror_dir.join(name).exists(), "{name}");
            write_at(&mirror_dir, name, b"another phone's", 3_000);
            fs::remove_file(files.join(name)).unwrap();
        }
        restore_from_mirror(&files, &data, &mirror_dir, &games, 1_762_100_000);
        for name in &private {
            assert!(!files.join(name).exists(), "{name}");
        }
    }
}
