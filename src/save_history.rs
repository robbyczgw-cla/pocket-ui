//! Automatic battery-save history (Option A, 0.8.1): keeps older versions of in-game battery saves
//! (`.srm`/`.sav` and paired `.rtc`) in an isolated folder outside synced save trees so an
//! accidental overwrite can be rolled back from the game card.
//!
//! Design invariants:
//! - **Isolated storage**: `/storage/roms/backup/pocket-ui-history` (or `<POCKET_CORE_SAVE_DIR>/backup/pocket-ui-history`
//!   on dArkOS / NextUI Brick). Never shared by Syncthing or Pocket Sync, never touched by Storage's
//!   clean-ups, never backed up recursively by `backup_saves`.
//! - **Physical save identity**: keyed by the save file's canonical relative path (not an arbitrary
//!   ROM-only hash), FAT32/exFAT-safe (sanitized names, case-insensitive hash, no symlinks/hardlinks,
//!   Unix timestamps stored in `index.json` rather than relying on FAT32's 2 s `mtime`).
//! - **Never loses the current save**: every restore writes the current active save into history as
//!   `Reason::BeforeRestore` first; a failure aborts with zero changes. Multi-file restore uses a
//!   persistent journal (`.restore-tx.json`) recovered idempotently on startup and before game launch.
//! - **Never deletes user saves/states**: pruning deletes only history entries inside
//!   `<history_root>/saves/` once limits are exceeded. Active auto-states superseded by a battery
//!   restore (including both NDS core namespaces) are parked to `slots::retry_auto_path` (same-dir
//!   rename, never deleted).
//! - **Off the game/UI thread**: `HistoryWorker` runs captures on its own non-coalescing worker thread
//!   (separate from `SaveWriter`, so Quit's `saver.wait()` never stalls on history writes; Brick builds
//!   use `fsutil::write_atomic_bulk` with `IdleIo` + `Pacer`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::moments::outside::{self, Exclusion};

/// Default history root on ROCKNIX and TrimUI Brick standalone (beside `backup/pocket-ui` and
/// `backup/pocket-ui-saves`, already ignored by Syncthing `/backup`, Pocket Sync `SKIP_DIRS`, and
/// `backup_saves::NEVER`).
pub const DEFAULT_ROOT: &str = "/storage/roms/backup/pocket-ui-history";
pub const DIR_NAME: &str = "pocket-ui-history";
pub const MANIFEST: &str = "index.json";
pub const RESTORE_TX: &str = ".restore-tx.json";

/// Maximum kept battery-save versions per game.
pub const MAX_VERSIONS_PER_GAME: usize = 10;
/// Maximum total bytes across all battery-save histories (powers of 1000, matching `storage.rs`).
pub const GLOBAL_CAP_BYTES: u64 = 64_000_000;
/// Minimum free bytes required on the history filesystem before writing routine captures.
pub const MIN_FREE_BYTES: u64 = 64_000_000;
/// Minimum gap between periodic in-session captures of the same game (15 minutes).
pub const PERIODIC_COOLDOWN_SECS: u64 = 15 * 60;
/// Maximum size of a single battery save accepted into history (matches `pocket_sync::MAX_SAVE`).
pub const MAX_SAVE_BYTES: u64 = 16 << 20;
/// Small safety spare required even for `BeforeRestore` emergency backups.
const RESTORE_SPARE_BYTES: u64 = 64 * 1024;

/// Global process-wide lock + cross-process tmpfs `flock` serializing history capture, pruning,
/// restore, recovery, and delete across `pocket-core` (including fast-switch overlap) and `pocket-ui`
/// with zero SD-card writes.
static HISTORY_LOCK: Mutex<()> = Mutex::new(());

struct HistoryGuard {
    _mem: MutexGuard<'static, ()>,
    #[cfg(unix)]
    _flock: crate::fsutil::FlockGuard,
}

fn history_lock_path(history_root: &Path) -> PathBuf {
    let mut h = Sha256::new();
    h.update(history_root.to_string_lossy().as_bytes());
    let d = h.finalize();
    let tag: String = d[..8].iter().map(|b| format!("{b:02x}")).collect();
    std::env::temp_dir().join(format!("pocket-ui-save-history-{tag}.lock"))
}

fn lock_history(history_root: &Path) -> io::Result<HistoryGuard> {
    let mem = HISTORY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    #[cfg(unix)]
    let flock = {
        let lock_path = history_lock_path(history_root);
        if let Some(parent) = lock_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let f = fs::OpenOptions::new().create(true).read(true).write(true).open(&lock_path)?;
        crate::fsutil::FlockGuard::wait(f)?
    };
    Ok(HistoryGuard {
        _mem: mem,
        #[cfg(unix)]
        _flock: flock,
    })
}

/// Verify `path` lies strictly inside `root` (no `..`, no symlinks in any component from `root` down).
fn verify_no_symlinks_under(root: &Path, path: &Path) -> io::Result<()> {
    let rel = path
        .strip_prefix(root)
        .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "path outside root"))?;
    let mut cur = root.to_path_buf();
    if let Ok(m) = fs::symlink_metadata(&cur) {
        if m.file_type().is_symlink() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "symlink in root"));
        }
    }
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => {
                cur.push(part);
                if let Ok(m) = fs::symlink_metadata(&cur) {
                    if m.file_type().is_symlink() {
                        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "symlink in path"));
                    }
                }
            }
            Component::CurDir => {}
            _ => return Err(io::Error::new(io::ErrorKind::PermissionDenied, "unsafe path component")),
        }
    }
    Ok(())
}

fn sha256_bytes(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_file(path: &Path) -> io::Result<String> {
    let m = fs::symlink_metadata(path)?;
    if !m.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"));
    }
    Ok(sha256_bytes(&fs::read(path)?))
}

/// The default root for battery-save history on this device.
pub fn default_root() -> PathBuf {
    if let Some(saves) = own_saves_dir() {
        return saves.join("backup").join(DIR_NAME);
    }
    PathBuf::from(DEFAULT_ROOT)
}

/// The save root used to derive relative save keys (`POCKET_CORE_SAVE_DIR` when set, else `/storage/roms`).
pub fn default_save_root() -> PathBuf {
    own_saves_dir().unwrap_or_else(|| PathBuf::from("/storage/roms"))
}

/// Whether `path` lies strictly inside `save_root` without parent-directory traversal, symlinks,
/// or crossing a mount boundary (such as a second card mounted under `/storage/roms/gba` or a
/// removable ArkOS card at `/storage/games-external`). Keeps battery-save history and its restore
/// journal on the exact same storage root/volume as `default_root()`.
pub fn is_under_save_root(save_root: &Path, path: &Path) -> bool {
    let Ok(mounts) = read_mountinfo() else { return false };
    is_under_save_root_with_mounts(save_root, path, &mounts)
}

fn is_under_save_root_with_mounts(save_root: &Path, path: &Path, mounts: &[MountEntry]) -> bool {
    let Ok(rel) = path.strip_prefix(save_root) else { return false };
    let mut has_normal = false;
    for comp in rel.components() {
        match comp {
            Component::Normal(_) => has_normal = true,
            Component::CurDir => {}
            _ => return false,
        }
    }
    if !has_normal {
        return false;
    }
    let ci = mount_backing_entry(&canonicalize_best_effort(save_root), mounts)
        .is_some_and(|(m, _)| m.maybe_case_insensitive);
    if mounts.iter().any(|m| {
        let Some(sub) = strip_prefix_path(&m.mount_point, save_root, ci) else { return false };
        if sub.as_os_str().is_empty() {
            return false;
        }
        strip_prefix_path(path, &m.mount_point, ci).is_some()
            || strip_prefix_path(&m.mount_point, path, ci).is_some()
    }) {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match fs::symlink_metadata(save_root) {
            Ok(root_m) => {
                if root_m.file_type().is_symlink() || !root_m.is_dir() {
                    return false;
                }
                let root_dev = root_m.dev();
                let mut cur = save_root.to_path_buf();
                for comp in rel.components() {
                    if let Component::Normal(part) = comp {
                        cur.push(part);
                        match fs::symlink_metadata(&cur) {
                            Ok(m) => {
                                if m.file_type().is_symlink() || m.dev() != root_dev {
                                    return false;
                                }
                            }
                            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                            Err(_) => return false,
                        }
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return false,
        }
    }
    true
}

fn own_saves_dir() -> Option<PathBuf> {
    #[cfg(not(target_os = "android"))]
    if let Some(s) = std::env::var_os("POCKET_CORE_SAVE_DIR").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(s));
    }
    None
}

/// Retention and space limits for battery-save history.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Limits {
    pub max_per_game: usize,
    pub global_cap_bytes: u64,
    pub min_free_bytes: u64,
    pub periodic_cooldown_secs: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_per_game: MAX_VERSIONS_PER_GAME,
            global_cap_bytes: GLOBAL_CAP_BYTES,
            min_free_bytes: MIN_FREE_BYTES,
            periodic_cooldown_secs: PERIODIC_COOLDOWN_SECS,
        }
    }
}

/// Why a history entry was captured.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reason {
    /// Pre-session save captured before the first destructive write of a session.
    BeforeOverwrite,
    /// Periodic in-session capture after sustained play with save changes.
    Periodic,
    /// Active save backed up right before restoring an older version.
    BeforeRestore,
}

impl Reason {
    pub fn label(self) -> &'static str {
        match self {
            Reason::BeforeOverwrite | Reason::Periodic => "In-game save",
            Reason::BeforeRestore => "Before restore",
        }
    }
}

/// One saved battery version in a game's history.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    pub id: String,
    /// Unix seconds at capture time (stored explicitly because FAT32 rounds `mtime` to 2 s).
    pub ts: u64,
    pub reason: Reason,
    /// Original file name on disk, e.g. `Pokemon Emerald.srm` or `New Super Mario Bros.sav`.
    pub orig_name: String,
    /// Stored file name inside the game's history folder.
    pub stored: String,
    /// Optional paired cartridge clock file name, e.g. `Pokemon Crystal.rtc`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rtc_name: Option<String>,
    /// Stored RTC file name inside the game's history folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rtc_stored: Option<String>,
    /// Combined byte size of SRAM (+ optional RTC).
    pub bytes: u64,
    /// Hex SHA-256 over SRAM (+ optional RTC).
    pub sha256: String,
}

/// On-disk `index.json` per game history folder.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Manifest {
    pub version: u32,
    pub key: String,
    /// Entries, newest first.
    pub entries: Vec<Entry>,
}

/// Result of attempting a history capture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureOutcome {
    Saved(Entry),
    Duplicate,
    Cooldown,
    Skipped(&'static str),
}

/// Why a restore was refused or failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreError {
    /// An unresolved Syncthing/Pocket-Sync conflict exists beside the save.
    OpenConflict,
    /// Another installed game in the same system shares this file stem (and therefore its auto-state
    /// or central save path), so restoring could overwrite or invalidate the twin game.
    SharedName,
    /// The selected history entry or its files are missing or damaged.
    Damaged(String),
    /// Backing up the current active save (`BeforeRestore`) failed: nothing was changed.
    BackupFailed(String),
    /// Writing or staging before commit failed: nothing was changed.
    Io(String),
    /// Commit or crash recovery did not finish cleanly; the journal remains on disk for retry.
    PartialCommit(String),
}

impl std::fmt::Display for RestoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RestoreError::OpenConflict => f.write_str("There are two synced versions of this save. Choose one in Two versions first."),
            RestoreError::SharedName => f.write_str("Another game has this file name and shares its saves or states. Rename one before restoring."),
            RestoreError::Damaged(why) => write!(f, "This saved version is damaged ({why}). Nothing was changed."),
            RestoreError::BackupFailed(why) => write!(f, "Could not back up your current save first ({why}). Nothing was changed."),
            RestoreError::Io(why) => write!(f, "Could not restore this save ({why})."),
            RestoreError::PartialCommit(why) => write!(f, "Restore did not finish cleanly ({why}). Restart or try again to finish recovery."),
        }
    }
}

/// Outcome of a successful battery-save restore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restored {
    /// ID of the `BeforeRestore` entry created for the previous active save, if one existed.
    pub before_id: Option<String>,
    /// Number of active auto-state resume files parked to `.taken.retry` (never deleted).
    pub parked_auto: usize,
}

/// Compute a combined SHA-256 over SRAM bytes and optional RTC bytes with unambiguous framing.
pub fn combined_sha256(sram: &[u8], rtc: Option<&[u8]>) -> String {
    let mut h = Sha256::new();
    h.update((sram.len() as u64).to_le_bytes());
    h.update(sram);
    if let Some(r) = rtc {
        h.update([1u8]);
        h.update((r.len() as u64).to_le_bytes());
        h.update(r);
    } else {
        h.update([0u8]);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Sanitize a single path segment for FAT32/exFAT/ext4 safety.
fn sanitize_segment(part: &str) -> String {
    let mut s: String = part
        .chars()
        .map(|c| if c.is_control() || "<>:\"|?*\\/".contains(c) { '_' } else { c })
        .collect();
    while s.ends_with(['.', ' ']) {
        s.pop();
    }
    while s.starts_with('.') {
        s.remove(0);
    }
    // Truncate on char boundary to <= 64 bytes so folder paths stay well within FAT32/255-byte limits.
    if s.len() > 64 {
        let mut end = 64;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        while s.ends_with(['.', ' ']) {
            s.pop();
        }
    }
    if s.is_empty() { "_".to_string() } else { s }
}

/// Whether `name` is a single plain filename without directory separators, traversal, or leading dot.
fn is_safe_filename(name: &str) -> bool {
    if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\', '\0']) {
        return false;
    }
    let mut comps = Path::new(name).components();
    matches!(comps.next(), Some(Component::Normal(_))) && comps.next().is_none()
}

/// Canonical save identity key (relative dir + stem, without extension) for a physical save file.
pub fn save_key(save_root: &Path, sram_path: &Path) -> String {
    let rel = sram_path.strip_prefix(save_root).unwrap_or_else(|_| {
        // Outside save_root (tests or custom layout): use <parent>/<file> if available.
        sram_path
            .parent()
            .and_then(|p| p.parent())
            .and_then(|gp| sram_path.strip_prefix(gp).ok())
            .unwrap_or(sram_path)
    });
    let mut parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if let Some(last) = parts.last_mut() {
        if let Some((stem, _)) = last.rsplit_once('.') {
            if !stem.is_empty() {
                *last = stem.to_string();
            }
        }
    }
    if parts.is_empty() {
        "save".to_string()
    } else {
        parts.join("/")
    }
}

fn game_dir_from_key(history_root: &Path, key: &str) -> PathBuf {
    let digest = Sha256::digest(key.as_bytes());
    let mut hash32 = String::with_capacity(32);
    for b in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(&mut hash32, "{b:02x}");
    }
    let parts: Vec<&str> = key.split('/').collect();
    let bucket = if parts.len() > 1 { sanitize_segment(parts[0]) } else { "_".to_string() };
    let stem = sanitize_segment(parts.last().copied().unwrap_or("save"));
    history_root.join("saves").join(bucket).join(format!("{stem}-{hash32}"))
}

/// Folder holding one game's battery-save history, keyed by its physical save identity.
/// Uses a fixed 2-level layout `<history_root>/saves/<bucket>/<stem>-<hash32>` (128-bit exact-case
/// SHA-256 suffix) so distinct saves on ext4 never collide and one game's folder can NEVER be an
/// ancestor of another game's folder.
pub fn game_dir(history_root: &Path, save_root: &Path, sram_path: &Path) -> PathBuf {
    game_dir_from_key(history_root, &save_key(save_root, sram_path))
}

/// Current Unix seconds.
pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Check that writing under `history_root` will not leak into Syncthing from ANY ancestor folder
/// OR configured Syncthing folder (whether `save_root` itself or a higher/custom-`markerName`
/// Syncthing root such as `/storage` or a Brick bind-mount/FAT32 alias). Pocket-ui-managed
/// `.stignore` files in `save_root` are refreshed automatically; any user-authored `.stignore`
/// (or Syncthing root without `.stignore`) is never modified and must already exclude the actual
/// on-disk path of `history_root`. Fails closed if `/proc/self/mountinfo` or Syncthing config
/// cannot be read.
pub fn check_sync_isolation(history_root: &Path, save_root: &Path) -> bool {
    #[cfg(all(target_os = "linux", not(target_os = "emscripten")))]
    let configured = match crate::sync::configured_folder_roots() {
        Ok(roots) => roots,
        Err(_) => return false,
    };
    #[cfg(not(all(target_os = "linux", not(target_os = "emscripten"))))]
    let configured: Vec<PathBuf> = Vec::new();
    check_sync_isolation_with_roots(history_root, save_root, &configured)
}

#[derive(Clone, Debug)]
pub(crate) struct MountEntry {
    dev: Vec<u8>,
    root: PathBuf,
    mount_point: PathBuf,
    /// True whenever lookups may be case-insensitive (`vfat`, `msdos`, `exfat`, `ntfs`, `ntfs3`,
    /// `fuseblk`, `cifs`, `smb3`), used conservatively for overlap detection and ambiguous casing.
    maybe_case_insensitive: bool,
}

/// Unescape octal sequences (`\040`, `\011`, `\012`, `\134`) in raw `/proc/self/mountinfo` bytes
/// without requiring valid UTF-8 so a single non-UTF-8 mount path never discards the mount table.
#[allow(dead_code)]
fn unescape_mountinfo_bytes(bytes: &[u8]) -> PathBuf {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            if let Ok(oct) = std::str::from_utf8(&bytes[i + 1..i + 4]) {
                if let Ok(v) = u8::from_str_radix(oct, 8) {
                    out.push(v);
                    i += 4;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_vec(out))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(&out).into_owned())
    }
}

#[allow(dead_code)]
fn is_maybe_case_insensitive_fstype(fstype: &[u8]) -> bool {
    matches!(
        fstype,
        b"vfat" | b"msdos" | b"exfat" | b"ntfs" | b"ntfs3" | b"fuseblk" | b"cifs" | b"smb3"
    )
}

#[allow(dead_code)]
fn is_ascii_uint(bytes: &[u8]) -> bool {
    !bytes.is_empty() && bytes.iter().all(u8::is_ascii_digit)
}

#[allow(dead_code)]
fn is_valid_mount_dev(dev: &[u8]) -> bool {
    let mut parts = dev.split(|&b| b == b':');
    let (Some(major), Some(minor), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    is_ascii_uint(major) && is_ascii_uint(minor)
}

/// Strictly parse raw `/proc/self/mountinfo` bytes. Fails closed (`Err`) on empty input, missing
/// trailing newline (truncated read), or ANY malformed/truncated line (including truncated `dev`
/// IDs like `8:`) so a partial mount table can never silently drop a bind-mount entry.
#[allow(dead_code)]
pub(crate) fn parse_mountinfo(bytes: &[u8]) -> Result<Vec<MountEntry>, String> {
    let Some(body) = bytes.strip_suffix(b"\n") else {
        return Err("could not parse /proc/self/mountinfo".into());
    };
    if body.is_empty() {
        return Err("could not parse /proc/self/mountinfo".into());
    }
    let mut out = Vec::new();
    for line in body.split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() {
            return Err("could not parse /proc/self/mountinfo".into());
        }
        let mut fields = line.split(|&b| b == b' ');
        let (Some(id), Some(parent), Some(dev), Some(root), Some(mp), Some(mount_opts)) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            return Err("could not parse /proc/self/mountinfo".into());
        };
        if !is_ascii_uint(id)
            || !is_ascii_uint(parent)
            || !is_valid_mount_dev(dev)
            || root.is_empty()
            || !mp.starts_with(b"/")
            || mount_opts.is_empty()
        {
            return Err("could not parse /proc/self/mountinfo".into());
        }
        let mut found_sep = false;
        for f in &mut fields {
            if f == b"-" {
                found_sep = true;
                break;
            }
            if f.is_empty() {
                return Err("could not parse /proc/self/mountinfo".into());
            }
        }
        if !found_sep {
            return Err("could not parse /proc/self/mountinfo".into());
        }
        let (Some(fstype), Some(source), Some(super_opts)) = (fields.next(), fields.next(), fields.next()) else {
            return Err("could not parse /proc/self/mountinfo".into());
        };
        if fstype.is_empty() || source.is_empty() || super_opts.is_empty() {
            return Err("could not parse /proc/self/mountinfo".into());
        }
        out.push(MountEntry {
            dev: dev.to_vec(),
            root: unescape_mountinfo_bytes(root),
            mount_point: unescape_mountinfo_bytes(mp),
            maybe_case_insensitive: is_maybe_case_insensitive_fstype(fstype),
        });
    }
    Ok(out)
}

pub(crate) fn read_mountinfo() -> Result<Vec<MountEntry>, String> {
    #[cfg(target_os = "linux")]
    {
        let bytes = fs::read("/proc/self/mountinfo")
            .map_err(|e| format!("could not read /proc/self/mountinfo: {e}"))?;
        parse_mountinfo(&bytes)
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(Vec::new())
    }
}

fn str_eq_casefold(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_uppercase() == b.to_uppercase() || a.to_lowercase() == b.to_lowercase()
}

fn component_eq(a: Component<'_>, b: Component<'_>, case_insensitive: bool) -> bool {
    if a == b {
        return true;
    }
    if !case_insensitive {
        return false;
    }
    match (a, b) {
        (Component::Normal(oa), Component::Normal(ob)) => match (oa.to_str(), ob.to_str()) {
            (Some(sa), Some(sb)) => str_eq_casefold(sa, sb),
            _ => false,
        },
        _ => false,
    }
}

fn strip_prefix_path(path: &Path, base: &Path, case_insensitive: bool) -> Option<PathBuf> {
    if !case_insensitive {
        return path.strip_prefix(base).ok().map(Path::to_path_buf);
    }
    let mut p_it = path.components();
    for b_comp in base.components() {
        let p_comp = p_it.next()?;
        if !component_eq(p_comp, b_comp, true) {
            return None;
        }
    }
    let mut rem = PathBuf::new();
    for comp in p_it {
        rem.push(comp.as_os_str());
    }
    Some(rem)
}

/// Map `path` to `(mount_entry, path_on_backing_fs)` using parsed `/proc/self/mountinfo` entries so
/// bind-mounts (e.g. Brick's `/storage/roms` → `/mnt/SDCARD/Roms`) resolve to the same backing fs.
fn mount_backing_entry<'a>(path: &Path, mounts: &'a [MountEntry]) -> Option<(&'a MountEntry, PathBuf)> {
    let mut best: Option<(usize, &'a MountEntry, PathBuf)> = None;
    for m in mounts {
        if let Ok(rel) = path.strip_prefix(&m.mount_point) {
            let depth = m.mount_point.components().count();
            if best.as_ref().is_none_or(|b| depth > b.0) {
                let backing = if rel.as_os_str().is_empty() {
                    m.root.clone()
                } else {
                    m.root.join(rel)
                };
                best = Some((depth, m, backing));
            }
        }
    }
    best.map(|(_, m, backing)| (m, backing))
}

/// All visible filesystem paths referring to `path`, including its canonicalized path and any
/// alternative mountpoints of the same backing filesystem in `mounts` (e.g. Brick's
/// `/storage/roms/...` ↔ `/mnt/SDCARD/Roms/...`, matching case-insensitively on FAT32/exFAT/NTFS).
fn mount_aliases_from(path: &Path, mounts: &[MountEntry]) -> Vec<PathBuf> {
    let mut aliases = vec![path.to_path_buf()];
    let canon = canonicalize_best_effort(path);
    if !aliases.contains(&canon) {
        aliases.push(canon.clone());
    }
    if let Some((entry, back_p)) = mount_backing_entry(&canon, mounts) {
        for m in mounts {
            if m.dev != entry.dev {
                continue;
            }
            let ci = entry.maybe_case_insensitive || m.maybe_case_insensitive;
            if let Some(rel) = strip_prefix_path(&back_p, &m.root, ci) {
                let alias = if rel.as_os_str().is_empty() {
                    m.mount_point.clone()
                } else {
                    m.mount_point.join(rel)
                };
                if !aliases.contains(&alias) {
                    aliases.push(alias);
                }
            }
        }
    }
    aliases
}

/// If `child` lies at or beneath `root` (accounting for symlinks, Linux bind-mounts, parent shares
/// above mountpoints, and case-insensitive FAT32/exFAT/NTFS mounts), return the relative path from
/// `root` to `child`.
pub(crate) fn rel_under_on_mounts(child: &Path, root: &Path, mounts: &[MountEntry]) -> Option<PathBuf> {
    let child_aliases = mount_aliases_from(child, mounts);
    let root_aliases = mount_aliases_from(root, mounts);
    for c in &child_aliases {
        for r in &root_aliases {
            if let Ok(rel) = c.strip_prefix(r) {
                return Some(rel.to_path_buf());
            }
            if let (Some((mc, bc)), Some((mr, br))) = (mount_backing_entry(c, mounts), mount_backing_entry(r, mounts)) {
                if mc.dev == mr.dev {
                    if let Some(rel) = strip_prefix_path(&bc, &br, mc.maybe_case_insensitive || mr.maybe_case_insensitive) {
                        return Some(rel);
                    }
                }
            }
            if let Some((mr, _)) = mount_backing_entry(r, mounts) {
                if mr.maybe_case_insensitive {
                    if let (Ok(c_in), Ok(r_in)) = (c.strip_prefix(&mr.mount_point), r.strip_prefix(&mr.mount_point)) {
                        if let Some(rel) = strip_prefix_path(c_in, r_in, true) {
                            return Some(rel);
                        }
                    }
                }
            }
        }
    }
    None
}

fn check_sync_isolation_with_roots(history_root: &Path, save_root: &Path, configured_roots: &[PathBuf]) -> bool {
    let Ok(mounts) = read_mountinfo() else {
        return false;
    };
    check_sync_isolation_with_mounts(history_root, save_root, configured_roots, &mounts)
}

fn canonicalize_best_effort(path: &Path) -> PathBuf {
    let mut cur = path;
    let mut tail = Vec::new();
    loop {
        if let Ok(c) = fs::canonicalize(cur) {
            let mut out = c;
            for part in tail.into_iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (cur.parent(), cur.file_name()) {
            (Some(p), Some(n)) => {
                tail.push(n.to_os_string());
                cur = p;
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// Resolve all possible on-disk directory entry spellings for `rel` beneath `root` so Syncthing's
/// case-sensitive `.stignore` matching is checked against the actual directory names Syncthing will
/// see:
/// - When `cur.join(wanted)` actually resolves on the running kernel (`symlink_metadata` is `Ok`)
///   while `read_dir` only contains case-insensitive sibling(s) (real case-insensitive FAT32,
///   `ntfs3` with `nocase`, or casefolded ext4), returns those actual on-disk sibling names.
/// - Otherwise on any mount whose filesystem may be case-insensitive OR case-sensitive depending
///   on mount options (`vfat` with `check=s` vs default, `ntfs3` with/without `nocase`, `fuseblk`,
///   `cifs`), returns BOTH the requested spelling (`backup`) AND every case-colliding sibling
///   (`Backup`), forcing `.stignore` to exclude both (fail-closed in both directions).
/// - On case-sensitive mounts (`ext4`, `tmpfs`, etc.), returns the requested spelling (`backup`).
fn resolve_disk_case_candidates(root: &Path, rel: &Path, mounts: &[MountEntry]) -> Result<Vec<PathBuf>, ()> {
    let mut states = vec![(root.to_path_buf(), PathBuf::new())];
    for comp in rel.components() {
        let Component::Normal(wanted) = comp else {
            return Err(());
        };
        let wanted_str = wanted.to_str();
        let mut next = Vec::new();
        for (cur, out) in states {
            let maybe_ci = mount_backing_entry(&cur, mounts).is_some_and(|(m, _)| m.maybe_case_insensitive);
            match fs::read_dir(&cur) {
                Ok(rd) => {
                    let mut exact = false;
                    let mut ci_matches: Vec<std::ffi::OsString> = Vec::new();
                    for entry in rd {
                        let entry = entry.map_err(|_| ())?;
                        let name = entry.file_name();
                        if name == wanted {
                            exact = true;
                            break;
                        }
                        if let (Some(ws), Some(ns)) = (wanted_str, name.to_str()) {
                            if str_eq_casefold(ns, ws) {
                                ci_matches.push(name);
                            }
                        }
                    }
                    if exact || ci_matches.is_empty() {
                        next.push((cur.join(wanted), out.join(wanted)));
                    } else if fs::symlink_metadata(cur.join(wanted)).is_ok() {
                        // Kernel confirmed `wanted` resolves to an existing case-insensitive sibling.
                        for actual in ci_matches {
                            next.push((cur.join(&actual), out.join(&actual)));
                        }
                    } else if maybe_ci {
                        // Mount could be case-sensitive (`vfat check=s`, default `ntfs3`) OR
                        // case-insensitive: require `.stignore` to exclude BOTH `wanted` and every sibling!
                        next.push((cur.join(wanted), out.join(wanted)));
                        for actual in ci_matches {
                            next.push((cur.join(&actual), out.join(&actual)));
                        }
                    } else {
                        next.push((cur.join(wanted), out.join(wanted)));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    next.push((cur.join(wanted), out.join(wanted)));
                }
                Err(_) => return Err(()),
            }
            if next.len() > 16 {
                return Err(());
            }
        }
        states = next;
    }
    Ok(states.into_iter().map(|(_, out)| out).collect())
}

fn resolve_anchor_dir(anc: &Path, mounts: &[MountEntry]) -> PathBuf {
    if fs::symlink_metadata(anc).is_ok() {
        return anc.to_path_buf();
    }
    if let Some((m, _)) = mount_backing_entry(anc, mounts) {
        if m.maybe_case_insensitive {
            if let Ok(rel) = anc.strip_prefix(&m.mount_point) {
                if let Ok(candidates) = resolve_disk_case_candidates(&m.mount_point, rel, mounts) {
                    for resolved in candidates {
                        let cand = m.mount_point.join(resolved);
                        if fs::symlink_metadata(&cand).is_ok() {
                            return cand;
                        }
                    }
                }
            }
        }
    }
    anc.to_path_buf()
}

fn has_nested_mount_under_with(root: &Path, mounts: &[MountEntry]) -> bool {
    mounts.iter().any(|m| {
        rel_under_on_mounts(&m.mount_point, root, mounts).is_some_and(|sub| !sub.as_os_str().is_empty())
    })
}

/// Verify `dir` lies strictly under `history_root` with no symlinks AND no nested mountpoints
/// (neither cross-device via `st_dev` nor same-device bind-mounts via `/proc/self/mountinfo`).
fn verify_history_dir_safe_with(history_root: &Path, dir: &Path, mounts: &[MountEntry]) -> io::Result<()> {
    verify_no_symlinks_under(history_root, dir)?;
    if has_nested_mount_under_with(history_root, mounts) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "nested mount inside history root"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(root_dev) = fs::symlink_metadata(history_root).map(|m| m.dev()) {
            let rel = dir.strip_prefix(history_root).unwrap_or(Path::new(""));
            let mut cur = history_root.to_path_buf();
            for comp in rel.components() {
                if let Component::Normal(part) = comp {
                    cur.push(part);
                    if let Ok(m) = fs::symlink_metadata(&cur) {
                        if m.dev() != root_dev {
                            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "nested mount inside history root"));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn verify_history_dir_safe(history_root: &Path, dir: &Path) -> io::Result<()> {
    let mounts = read_mountinfo().map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e))?;
    verify_history_dir_safe_with(history_root, dir, &mounts)
}

fn check_sync_isolation_with_mounts(
    history_root: &Path,
    save_root: &Path,
    configured_roots: &[PathBuf],
    mounts: &[MountEntry],
) -> bool {
    let hist_aliases = mount_aliases_from(history_root, mounts);
    // Reject any nested mountpoint mounted strictly below `history_root` (e.g. a bind-mount of a
    // Syncthing share's subdirectory onto `pocket-ui-history/saves`): history files must never
    // cross onto another mount inside `history_root`.
    if has_nested_mount_under_with(history_root, mounts) {
        return false;
    }
    let verify_root_rel = |anc: &Path, rel: &Path| -> bool {
        if rel.as_os_str().is_empty() {
            return false;
        }
        let real_anc = resolve_anchor_dir(anc, mounts);
        let hist_parent_roms = history_root.parent().and_then(Path::parent);
        let is_save_root =
            rel_under_on_mounts(&real_anc, save_root, mounts).is_some_and(|r| r.as_os_str().is_empty())
                || hist_parent_roms.is_some_and(|pr| {
                    pr == Path::new("/storage/roms")
                        && rel_under_on_mounts(&real_anc, pr, mounts).is_some_and(|r| r.as_os_str().is_empty())
                });
        if is_save_root {
            #[cfg(all(target_os = "linux", not(target_os = "emscripten")))]
            crate::sync::refresh_saves_ignore_in(&real_anc);
        }
        let Ok(text) = fs::read_to_string(real_anc.join(".stignore")) else {
            return false;
        };
        let Ok(candidates) = resolve_disk_case_candidates(&real_anc, rel, mounts) else {
            return false;
        };
        !candidates.is_empty() && candidates.iter().all(|disk_rel| stignore_excludes_rel(&text, disk_rel))
    };

    for h in &hist_aliases {
        let mut cur = h.parent();
        while let Some(anc) = cur {
            let real_anc = resolve_anchor_dir(anc, mounts);
            let has_stignore = fs::symlink_metadata(real_anc.join(".stignore")).is_ok();
            let has_stfolder = fs::symlink_metadata(real_anc.join(".stfolder")).is_ok();
            if has_stignore || has_stfolder {
                let Ok(rel) = h.strip_prefix(anc) else {
                    return false;
                };
                if !verify_root_rel(&real_anc, rel) {
                    return false;
                }
            }
            cur = anc.parent();
        }
    }
    // Also check every configured Syncthing folder root (catches custom `markerName` roots with no
    // `.stfolder`, resolving symlinks, Linux bind-mounts such as Brick's `/storage/roms` ->
    // `/mnt/SDCARD/Roms`, FAT32 case variants like `/mnt/SDCARD/roms`, and parent shares above a
    // mountpoint such as `/mnt`).
    for root in configured_roots {
        if rel_under_on_mounts(root, history_root, mounts).is_some() {
            return false;
        }
        if let Some(rel) = rel_under_on_mounts(history_root, root, mounts) {
            if !verify_root_rel(root, &rel) {
                return false;
            }
        }
    }
    true
}

/// Parse Syncthing `.stignore` lines (first matching rule wins) to verify at least one directory
/// prefix of `rel` (e.g. `backup`, `Backup`, `Roms/backup`, or `Roms/backup/pocket-ui-history`) is
/// completely excluded from sync for ALL file types (`.srm`, `.sav`, `.rtc`, `index.json`).
/// Matches case-sensitively unless `(?i)` is set on the rule (matching Syncthing on Linux), and
/// fails closed on `#include` and on any earlier negation (`!...`).
fn stignore_excludes_rel(text: &str, rel: &Path) -> bool {
    let mut prefixes = Vec::new();
    let mut acc = String::new();
    for comp in rel.components() {
        let Component::Normal(os) = comp else { return false };
        let Some(part) = os.to_str() else { return false };
        if !acc.is_empty() {
            acc.push('/');
        }
        acc.push_str(part);
        prefixes.push(acc.clone());
    }
    if prefixes.is_empty() {
        return false;
    }
    // Pass 1: inspect the ENTIRE `.stignore` for any `#...` directive (`#include`, `#escape=...`,
    // etc.) BEFORE accepting any rule — Syncthing parses the whole file and a later directive can
    // alter parsing or cause `.stignore` loading to fail.
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('#') {
            return false;
        }
    }
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        // Strip Syncthing prefix modifiers (`(?i)`, `(?d)`, `!`) AT MOST ONCE each, in any order,
        // WITHOUT trimming whitespace afterward (matching Syncthing `lib/ignore/ignore.go`: a
        // repeated `(?i)(?i)/backup` leaves the second `(?i)` as part of the pattern, and
        // `(?i) /backup` keeps the space as part of the pattern).
        let mut pat = line;
        let mut negated = false;
        let mut case_insensitive = false;
        let mut deletable = false;
        loop {
            if !case_insensitive {
                if let Some(rest) = pat.strip_prefix("(?i)") {
                    case_insensitive = true;
                    pat = rest;
                    continue;
                }
            }
            if !deletable {
                if let Some(rest) = pat.strip_prefix("(?d)") {
                    deletable = true;
                    pat = rest;
                    continue;
                }
            }
            if !negated {
                if let Some(rest) = pat.strip_prefix('!') {
                    negated = true;
                    pat = rest;
                    continue;
                }
            }
            break;
        }
        if negated || deletable {
            // Any earlier negation (`!`) or deletable (`(?d)`) rule fails closed: `!` can re-include
            // history files, and `(?d)` permits Syncthing to delete ignored history files when a peer
            // deletes a synchronized parent folder (e.g. `(?d)/roms/backup` in `/storage/.stignore`).
            return false;
        }
        // Strip at most ONE leading `/` and ONE trailing `/` (Syncthing keeps repeated slashes
        // like `/roms/backup//` as part of the pattern, so `trim_end_matches('/')` would be too loose).
        let norm = pat.strip_prefix('/').unwrap_or(pat);
        let norm = norm.strip_suffix('/').unwrap_or(norm);
        // Only a whole-folder (or catch-all) ignore rule guarantees `.srm`, `.sav`, `.rtc`, and
        // `index.json` are ALL excluded. Reject prefixes containing glob metacharacters so literal
        // comparison never misinterprets them as globs.
        if pat == "*"
            || pat == "**"
            || prefixes.iter().any(|p| {
                if p.bytes().any(|b| matches!(b, b'\\' | b'[' | b']' | b'{' | b'}' | b'*' | b'?')) {
                    return false;
                }
                if case_insensitive {
                    norm.eq_ignore_ascii_case(p)
                        || norm
                            .get(..p.len())
                            .zip(norm.get(p.len()..))
                            .is_some_and(|(head, rest)| head.eq_ignore_ascii_case(p) && matches!(rest, "/*" | "/**"))
                } else {
                    norm == p || norm.strip_prefix(p.as_str()).is_some_and(|rest| rest == "/*" || rest == "/**")
                }
            })
        {
            return true;
        }
    }
    false
}

/// Strictly read `index.json` inside `dir`:
/// - `Ok(None)` ONLY when `index.json` does not exist yet.
/// - `Err(_)` when `index.json` exists but is unreadable, corrupt, a symlink, an unknown version,
///   or contains any unsafe filename (so callers never drop entries silently or delete payloads
///   via orphan sweep).
fn read_manifest_strict(dir: &Path) -> io::Result<Option<Manifest>> {
    let path = dir.join(MANIFEST);
    let meta = match fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !meta.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "manifest is not a regular file"));
    }
    let bytes = fs::read(&path)?;
    let m: Manifest = serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if m.version != 1 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "unsupported manifest version"));
    }
    let mut seen_ids = std::collections::HashSet::with_capacity(m.entries.len());
    let mut seen_files = std::collections::HashSet::with_capacity(m.entries.len() * 2);
    for e in &m.entries {
        if !is_valid_manifest_entry(e)
            || !seen_ids.insert(e.id.as_str())
            || !seen_files.insert(e.stored.as_str())
            || e.rtc_stored.as_deref().is_some_and(|r| !seen_files.insert(r))
        {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "unsafe manifest entry"));
        }
    }
    Ok(Some(m))
}

fn is_valid_manifest_entry(e: &Entry) -> bool {
    let Some((ts_s, seq_s)) = e.id.split_once('-') else { return false };
    if parse_canonical_u64(ts_s) != Some(e.ts) || parse_canonical_u32(seq_s).is_none_or(|n| n > 10_000) {
        return false;
    }
    if !is_history_payload_filename(&e.stored) {
        return false;
    }
    let Some((s_stem, s_ext)) = e.stored.rsplit_once('.') else { return false };
    if s_stem != e.id || s_ext == "rtc" {
        return false;
    }
    if let Some(rtc) = &e.rtc_stored {
        if rtc != &format!("{}.rtc", e.id) {
            return false;
        }
    }
    true
}

/// Read the `index.json` manifest of one game folder, if present and valid.
fn read_manifest(dir: &Path) -> Option<Manifest> {
    read_manifest_strict(dir).ok().flatten()
}

fn write_manifest(dir: &Path, manifest: &Manifest) -> io::Result<()> {
    let json = serde_json::to_vec(manifest).map_err(io::Error::other)?;
    crate::fsutil::write_atomic(&dir.join(MANIFEST), &json)
}

fn parse_canonical_u64(s: &str) -> Option<u64> {
    if s.is_empty() || (s.len() > 1 && s.starts_with('0')) || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn parse_canonical_u32(s: &str) -> Option<u32> {
    if s.is_empty() || (s.len() > 1 && s.starts_with('0')) || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// Whether `name` has the exact filename shape produced by `capture_locked` (`<ts>-<seq>.<ext>`
/// with canonical decimal integers without leading zeros and a battery-save / RTC extension) so
/// orphan sweeping never deletes foreign files (such as `0001-0.srm` or `important.doc`).
fn is_history_payload_filename(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else { return false };
    if !crate::pocket_sync::SAVE_EXTS.contains(&ext) {
        return false;
    }
    let Some((ts, seq)) = stem.split_once('-') else { return false };
    parse_canonical_u64(ts).is_some() && parse_canonical_u32(seq).is_some_and(|n| n <= 10_000)
}

/// Whether `file_name` has the exact `fsutil::write_atomic*` temp-file shape (`<base>.<pid>-<n>.tmp`)
/// for a file `save_history` itself writes (`index.json` or a history payload) with a positive PID.
fn is_history_temp_filename(file_name: &str) -> bool {
    let Some(rest) = file_name.strip_suffix(".tmp") else { return false };
    let Some((head, n)) = rest.rsplit_once('-') else { return false };
    let Some((base, pid_s)) = head.rsplit_once('.') else { return false };
    if base != MANIFEST && !is_history_payload_filename(base) {
        return false;
    }
    parse_canonical_u32(pid_s).is_some_and(|pid| pid > 0) && parse_canonical_u64(n).is_some()
}

/// Reap stale temp files created by `write_atomic*` for `index.json` or history payloads inside
/// `dir` (caller holds the cross-process history lock, so no live history writer is active here).
/// Never touches foreign `*.tmp` files (e.g. `notes.0-0.tmp` or `notes.tmp`).
fn reap_tmp(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if !fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()) {
            continue;
        }
        if e.file_name().to_str().is_some_and(is_history_temp_filename) {
            let _ = fs::remove_file(&p);
        }
    }
}

/// List all readable history entries for a game's save, newest first.
/// Entries whose stored file disappeared on disk are filtered out.
pub fn list_entries(history_root: &Path, save_root: &Path, sram_path: &Path) -> Vec<Entry> {
    if !is_under_save_root(save_root, sram_path) {
        return Vec::new();
    }
    let Ok(_guard) = lock_history(history_root) else { return Vec::new() };
    let dir = game_dir(history_root, save_root, sram_path);
    if verify_history_dir_safe(history_root, &dir).is_err() {
        return Vec::new();
    }
    let key = save_key(save_root, sram_path);
    list_entries_in(&dir, &key)
}

fn list_entries_in(dir: &Path, expected_key: &str) -> Vec<Entry> {
    let Some(mut m) = read_manifest(dir) else { return Vec::new() };
    if !m.key.is_empty() && m.key != expected_key {
        return Vec::new();
    }
    m.entries.retain(|e| {
        let ok_sram = fs::symlink_metadata(dir.join(&e.stored)).is_ok_and(|md| md.is_file());
        let ok_rtc = e.rtc_stored.as_deref().is_none_or(|r| fs::symlink_metadata(dir.join(r)).is_ok_and(|md| md.is_file()));
        ok_sram && ok_rtc
    });
    m.entries.sort_by(|a, b| b.ts.cmp(&a.ts).then_with(|| b.id.cmp(&a.id)));
    m.entries
}

/// Total bytes occupied under `history_root` (used by Settings → System → Storage).
pub fn total_bytes(history_root: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![(history_root.to_path_buf(), 0u32)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let Ok(m) = fs::symlink_metadata(e.path()) else { continue };
            if m.is_dir() && depth < 12 {
                stack.push((e.path(), depth + 1));
            } else if m.is_file() {
                total = total.saturating_add(m.len());
            }
        }
    }
    total
}

/// Files (and byte sizes) belonging to one game's battery-save history, for `game_files::Plan`.
pub fn game_files_for_delete(history_root: &Path, save_root: &Path, sram_path: &Path) -> Vec<(PathBuf, u64)> {
    if !is_under_save_root(save_root, sram_path) {
        return Vec::new();
    }
    let Ok(_guard) = lock_history(history_root) else { return Vec::new() };
    let dir = game_dir(history_root, save_root, sram_path);
    if verify_history_dir_safe(history_root, &dir).is_err() {
        return Vec::new();
    }
    let key = save_key(save_root, sram_path);
    let Ok(Some(m)) = read_manifest_strict(&dir) else {
        return Vec::new();
    };
    if !m.key.is_empty() && m.key != key {
        return Vec::new();
    }
    let mut names = std::collections::BTreeSet::new();
    names.insert(MANIFEST.to_string());
    for e in &m.entries {
        names.insert(e.stored.clone());
        if let Some(rtc) = &e.rtc_stored {
            names.insert(rtc.clone());
        }
    }
    let mut out = Vec::new();
    for name in names {
        let p = dir.join(name);
        if let Ok(meta) = fs::symlink_metadata(&p) {
            if meta.is_file() {
                out.push((p, meta.len()));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Remove a game's entire battery-save history folder (only called when deleting a game with `with_saves = true`).
/// Serialized under the cross-process history lock so no concurrent background capture recreates deleted files.
pub fn delete_game_history(history_root: &Path, save_root: &Path, sram_path: &Path) -> io::Result<u64> {
    let _guard = lock_history(history_root)?;
    delete_game_history_locked(history_root, save_root, sram_path)
}

fn delete_game_history_locked(history_root: &Path, save_root: &Path, sram_path: &Path) -> io::Result<u64> {
    let mounts = read_mountinfo().map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e))?;
    delete_game_history_with_mounts(history_root, save_root, sram_path, &mounts)
}

fn delete_game_history_with_mounts(
    history_root: &Path,
    save_root: &Path,
    sram_path: &Path,
    mounts: &[MountEntry],
) -> io::Result<u64> {
    if !is_under_save_root(save_root, sram_path) {
        return Ok(0);
    }
    let dir = game_dir(history_root, save_root, sram_path);
    verify_history_dir_safe_with(history_root, &dir, mounts)?;
    if !dir.exists() {
        return Ok(0);
    }
    let key = save_key(save_root, sram_path);
    let Some(m) = read_manifest_strict(&dir)? else {
        // Without a valid `index.json` belonging to this game, never delete unknown files.
        return Ok(0);
    };
    if !m.key.is_empty() && m.key != key {
        return Ok(0);
    }
    let mut bytes = 0u64;
    let mut names = std::collections::BTreeSet::new();
    for e in &m.entries {
        names.insert(e.stored.clone());
        if let Some(rtc) = &e.rtc_stored {
            names.insert(rtc.clone());
        }
    }
    names.insert(MANIFEST.to_string());
    // Remove only manifest-owned regular files (plus our own `index.json`), never foreign files
    // and never recursing into subdirectories, then remove empty directories cleanly.
    for name in names {
        let p = dir.join(name);
        match fs::symlink_metadata(&p) {
            Ok(meta) if meta.is_file() => {
                bytes = bytes.saturating_add(meta.len());
                fs::remove_file(&p)?;
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    let _ = fs::remove_dir(&dir);
    // Clean up empty parent bucket directory up to `<history_root>/saves`.
    let stop = history_root.join("saves");
    if let Some(p) = dir.parent() {
        if p != stop && p.starts_with(&stop) {
            let _ = fs::remove_dir(p);
        }
    }
    Ok(bytes)
}

/// Capture a battery save (+ optional RTC) into history, respecting dedup, cooldown, free-space,
/// sync-isolation, and retention limits.
pub fn capture(
    history_root: &Path,
    save_root: &Path,
    sram_path: &Path,
    sram_bytes: &[u8],
    rtc_path: Option<&Path>,
    rtc_bytes: Option<&[u8]>,
    reason: Reason,
    now: u64,
    limits: Limits,
) -> io::Result<CaptureOutcome> {
    let _guard = lock_history(history_root)?;
    capture_locked(history_root, save_root, sram_path, sram_bytes, rtc_path, rtc_bytes, reason, now, limits)
}

#[allow(clippy::too_many_arguments)]
fn capture_locked(
    history_root: &Path,
    save_root: &Path,
    sram_path: &Path,
    sram_bytes: &[u8],
    rtc_path: Option<&Path>,
    rtc_bytes: Option<&[u8]>,
    reason: Reason,
    now: u64,
    limits: Limits,
) -> io::Result<CaptureOutcome> {
    if !is_under_save_root(save_root, sram_path)
        || (history_root.starts_with(save_root) && !is_under_save_root(save_root, history_root))
    {
        return Ok(CaptureOutcome::Skipped("outside-save-root"));
    }
    let rtc_bytes = rtc_bytes.filter(|b| !b.is_empty());
    if sram_bytes.is_empty() && !(reason == Reason::BeforeRestore && rtc_bytes.is_some()) {
        return Ok(CaptureOutcome::Skipped("empty"));
    }
    let total_save_bytes = sram_bytes.len() as u64 + rtc_bytes.map_or(0, |b| b.len() as u64);
    if sram_bytes.len() as u64 > MAX_SAVE_BYTES || rtc_bytes.is_some_and(|b| b.len() as u64 > MAX_SAVE_BYTES) {
        return Ok(CaptureOutcome::Skipped("too-large"));
    }
    if !check_sync_isolation(history_root, save_root) {
        eprintln!("save_history: skipping capture because {} is not excluded in .stignore", history_root.display());
        return Ok(CaptureOutcome::Skipped("sync-not-isolated"));
    }
    let free_min = if reason == Reason::BeforeRestore {
        total_save_bytes.saturating_add(RESTORE_SPARE_BYTES)
    } else {
        limits.min_free_bytes.saturating_add(total_save_bytes)
    };
    if let Some(anc) = history_root.ancestors().find(|p| p.exists()) {
        if crate::storage_space::free_space(anc).is_some_and(|(free, _)| free < free_min) {
            if reason == Reason::BeforeRestore {
                return Err(io::Error::from_raw_os_error(libc::ENOSPC));
            }
            return Ok(CaptureOutcome::Skipped("low-space"));
        }
    }

    let orig_name = sram_path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| is_safe_filename(n))
        .unwrap_or("save.srm")
        .to_string();
    let ext = Path::new(&orig_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|e| e != "rtc" && crate::pocket_sync::SAVE_EXTS.contains(&e.as_str()))
        .unwrap_or_else(|| "srm".to_string());
    let rtc_name = rtc_bytes.map(|_| {
        rtc_path
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .filter(|n| is_safe_filename(n))
            .map(str::to_string)
            .unwrap_or_else(|| {
                let stem = orig_name.rsplit_once('.').map_or(orig_name.as_str(), |(s, _)| s);
                format!("{stem}.rtc")
            })
    });

    let dir = game_dir(history_root, save_root, sram_path);
    verify_history_dir_safe(history_root, &dir)?;
    fs::create_dir_all(&dir)?;
    verify_history_dir_safe(history_root, &dir)?;
    reap_tmp(&dir);

    let key = save_key(save_root, sram_path);
    // Fail closed if an existing manifest is unreadable/corrupt/unknown version: never overwrite
    // it with an empty manifest and never let orphan sweep delete existing payloads.
    let mut manifest = read_manifest_strict(&dir)?.unwrap_or(Manifest { version: 1, key: key.clone(), entries: Vec::new() });
    if !manifest.key.is_empty() && manifest.key != key {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "history folder belongs to another save"));
    }
    // Keep only entries whose files still exist on disk before dedup/cooldown checks.
    manifest.entries.retain(|e| {
        fs::symlink_metadata(dir.join(&e.stored)).is_ok_and(|m| m.is_file())
            && e.rtc_stored.as_deref().is_none_or(|r| fs::symlink_metadata(dir.join(r)).is_ok_and(|m| m.is_file()))
    });
    manifest.entries.sort_by(|a, b| b.ts.cmp(&a.ts).then_with(|| b.id.cmp(&a.id)));

    let sha256 = combined_sha256(sram_bytes, rtc_bytes);
    if reason != Reason::BeforeRestore {
        // The same capture a second time: a spool job drained from the card and from the tmpfs spool after the card's sync
        // failed (`HistoryWorker::sync_pending_spool`), or kept for retry after its entry was written. Same second, reason,
        // name and bytes is one capture, wherever in the list it is: the newest alone missed the earlier job of a game that
        // had two in the spool, and the player saw it twice.
        if manifest.entries.iter().any(|e| e.ts == now && e.reason == reason && e.sha256 == sha256 && e.orig_name == orig_name) {
            return Ok(CaptureOutcome::Duplicate);
        }
        if let Some(newest) = manifest.entries.first() {
            if newest.sha256 == sha256 && newest.orig_name == orig_name {
                return Ok(CaptureOutcome::Duplicate);
            }
            if reason == Reason::Periodic && now.saturating_sub(newest.ts) < limits.periodic_cooldown_secs {
                return Ok(CaptureOutcome::Cooldown);
            }
        }
    }

    let mut seq = 0u32;
    let (id, stored, rtc_stored) = loop {
        let id = format!("{now}-{seq}");
        let stored = format!("{id}.{ext}");
        let rtc_stored = rtc_bytes.map(|_| format!("{id}.rtc"));
        let taken = manifest.entries.iter().any(|e| e.id == id || e.stored == stored)
            || dir.join(&stored).exists()
            || rtc_stored.as_ref().is_some_and(|r| dir.join(r).exists());
        if !taken {
            break (id, stored, rtc_stored);
        }
        seq = seq.saturating_add(1);
        if seq > 10_000 {
            return Err(io::Error::other("too many history entries in one second"));
        }
    };

    // Write data files atomically (on Brick, write_atomic_bulk applies IdleIo + Pacer).
    let sram_dest = dir.join(&stored);
    if let Err(e) = crate::fsutil::write_atomic_bulk(&sram_dest, sram_bytes) {
        let _ = fs::remove_file(&sram_dest);
        return Err(e);
    }
    if let (Some(r_bytes), Some(r_stored)) = (rtc_bytes, &rtc_stored) {
        let rtc_dest = dir.join(r_stored);
        if let Err(e) = crate::fsutil::write_atomic_bulk(&rtc_dest, r_bytes) {
            let _ = fs::remove_file(&sram_dest);
            let _ = fs::remove_file(&rtc_dest);
            return Err(e);
        }
    }

    let entry = Entry {
        id: id.clone(),
        ts: now,
        reason,
        orig_name,
        stored,
        rtc_name,
        rtc_stored,
        bytes: total_save_bytes,
        sha256,
    };
    manifest.key = key;
    manifest.entries.insert(0, entry.clone());
    if let Err(e) = write_manifest(&dir, &manifest) {
        let _ = fs::remove_file(&sram_dest);
        if let Some(r_stored) = &entry.rtc_stored {
            let _ = fs::remove_file(dir.join(r_stored));
        }
        return Err(e);
    }
    // BeforeRestore must be durably on disk across the ENTIRE newly-created directory chain
    // (`<game>`, `<system>`, `saves`, `pocket-ui-history`, `backup`) before the caller replaces
    // the active save. If fsync fails, roll back the just-added entry so retries don't accumulate.
    if reason == Reason::BeforeRestore {
        if let Err(e) = sync_dir_chain(&dir, history_root) {
            rollback_before_restore(&dir, &entry.id);
            return Err(e);
        }
    }

    sweep_orphans_in(&dir, &manifest);
    // Defer retention pruning for `BeforeRestore` until `restore_battery` commits: if a restore
    // aborts before committing (e.g. symlinked auto-state or staging error), pruning here could
    // evict the oldest entry the player had just selected to restore.
    if reason != Reason::BeforeRestore {
        enforce_limits_locked(history_root, &dir, &entry.id, limits);
    }
    Ok(CaptureOutcome::Saved(entry))
}

/// Remove unreferenced history payload files (`<ts>-<seq>.<ext>`) inside `dir` left behind by a
/// power cut between payload write and manifest commit. Never removes foreign files.
fn sweep_orphans_in(dir: &Path, manifest: &Manifest) -> u64 {
    let mut freed = 0u64;
    let Ok(rd) = fs::read_dir(dir) else { return 0 };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(m) = fs::symlink_metadata(&p) else { continue };
        if !m.is_file() {
            continue;
        }
        let Some(name) = e.file_name().to_str().map(str::to_string) else { continue };
        if !is_history_payload_filename(&name) {
            continue;
        }
        let referenced = manifest.entries.iter().any(|entry| entry.stored == name || entry.rtc_stored.as_deref() == Some(name.as_str()));
        if !referenced && fs::remove_file(&p).is_ok() {
            freed = freed.saturating_add(m.len());
        }
    }
    freed
}

/// Remove files of `entry` inside `dir` (only validated history payload filenames, never `index.json`).
fn remove_entry_files(dir: &Path, entry: &Entry) {
    if is_history_payload_filename(&entry.stored) {
        let p = dir.join(&entry.stored);
        if fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()) {
            let _ = fs::remove_file(p);
        }
    }
    if let Some(rtc) = &entry.rtc_stored {
        if is_history_payload_filename(rtc) {
            let p = dir.join(rtc);
            if fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()) {
                let _ = fs::remove_file(p);
            }
        }
    }
}

/// True if `a` and `b` denote the exact same directory on disk (equal path, or on Unix the
/// same `(dev, ino)` via `symlink_metadata`, matching FAT32/exFAT case variants such as
/// `saves/GBA/...` ↔ `saves/gba/...` while rejecting distinct copies like `saves/gba/manual-copy`
/// and refusing symlinks).
pub fn same_dir_identity(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(ma), Ok(mb)) = (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
            return ma.is_dir() && mb.is_dir() && ma.dev() == mb.dev() && ma.ino() == mb.ino();
        }
    }
    false
}

/// True if `a` and `b` resolve to the same physical directory on disk, **following symlinks**
/// (`fs::metadata`). Used when checking whether two scanned ROMs (e.g. `A/Game.gba` and
/// `Alias/Game.zip` where `Alias -> A`, since `library::scan` follows folder symlinks) share
/// a beside-ROM battery save file.
pub fn same_dir_following_links(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(ma), Ok(mb)) = (fs::metadata(a), fs::metadata(b)) {
            return ma.is_dir() && mb.is_dir() && ma.dev() == mb.dev() && ma.ino() == mb.ino();
        }
    }
    false
}

fn entry_disk_bytes(dir: &Path, entry: &Entry) -> u64 {
    let mut n = 0u64;
    if is_safe_filename(&entry.stored) {
        if let Ok(md) = fs::symlink_metadata(dir.join(&entry.stored)) {
            if md.is_file() {
                n = n.saturating_add(md.len());
            }
        }
    }
    if let Some(rtc) = &entry.rtc_stored {
        if is_safe_filename(rtc) {
            if let Ok(md) = fs::symlink_metadata(dir.join(rtc)) {
                if md.is_file() {
                    n = n.saturating_add(md.len());
                }
            }
        }
    }
    n
}

/// Enforce per-game and global limits under `history_root/saves`, oldest entries first, never
/// removing `keep_id` in `keep_dir`. Always commits updated `index.json` BEFORE deleting payload
/// files so a crash never leaves manifest entries pointing at deleted files.
fn enforce_limits_locked(history_root: &Path, keep_dir: &Path, keep_id: &str, limits: Limits) {
    // 1. Per-game cap on keep_dir (commit manifest before removing evicted payloads).
    if verify_history_dir_safe(history_root, keep_dir).is_ok() {
        if let Some(mut m) = read_manifest(keep_dir) {
            m.entries.sort_by(|a, b| b.ts.cmp(&a.ts).then_with(|| b.id.cmp(&a.id)));
            let mut evicted = Vec::new();
            while m.entries.len() > limits.max_per_game {
                let Some(pos) = m.entries.iter().rposition(|e| e.id != keep_id) else { break };
                evicted.push(m.entries.remove(pos));
            }
            if !evicted.is_empty() && write_manifest(keep_dir, &m).is_ok() {
                for dropped in &evicted {
                    remove_entry_files(keep_dir, dropped);
                }
            }
        }
    }

    // 2. Global cap across canonical 2-level game dirs (`<history_root>/saves/<bucket>/<game>`).
    let saves_root = history_root.join("saves");
    if verify_history_dir_safe(history_root, &saves_root).is_err() {
        return;
    }
    let mut dirs = Vec::new();
    if let Ok(buckets) = fs::read_dir(&saves_root) {
        for b in buckets.flatten() {
            let bp = b.path();
            if !fs::symlink_metadata(&bp).is_ok_and(|md| md.is_dir()) {
                continue;
            }
            let Ok(games) = fs::read_dir(&bp) else { continue };
            for g in games.flatten() {
                let gp = g.path();
                if fs::symlink_metadata(&gp).is_ok_and(|md| md.is_dir())
                    && fs::symlink_metadata(gp.join(MANIFEST)).is_ok_and(|md| md.is_file())
                {
                    dirs.push(gp);
                }
            }
        }
    }

    let mut manifests: HashMap<PathBuf, (Manifest, u64)> = HashMap::new();
    let mut total = 0u64;
    for d in dirs {
        let Ok(Some(mut m)) = read_manifest_strict(&d) else { continue };
        // Only act on directories whose on-disk identity matches the canonical history path of
        // `m.key`: handles FAT32/exFAT bucket casing (`saves/GBA/...` == `saves/gba/...` via
        // `(dev, ino)`) while never sweeping, counting, or evicting distinct copies under `saves/`.
        if m.key.is_empty() || !same_dir_identity(&d, &game_dir_from_key(history_root, &m.key)) {
            continue;
        }
        let mlen = fs::symlink_metadata(d.join(MANIFEST))
            .ok()
            .filter(|md| md.is_file())
            .map_or(0, |md| md.len());
        total = total.saturating_add(mlen);
        for e in &m.entries {
            total = total.saturating_add(entry_disk_bytes(&d, e));
        }
        m.entries.sort_by(|a, b| b.ts.cmp(&a.ts).then_with(|| b.id.cmp(&a.id)));
        manifests.insert(d, (m, mlen));
    }
    if total <= limits.global_cap_bytes {
        return;
    }
    // Over cap: first sweep genuine orphan payloads in verified canonical game dirs.
    for (d, (m, _)) in &manifests {
        let _ = sweep_orphans_in(d, m);
    }

    let mut evicted_by_dir: HashMap<PathBuf, Vec<Entry>> = HashMap::new();
    // Pass A: evict oldest entries from games that still have > 1 entry.
    // Pass B: if still over cap, evict oldest remaining entries (never keep_dir/keep_id).
    for keep_at_least_one in [true, false] {
        loop {
            if total <= limits.global_cap_bytes {
                break;
            }
            let mut oldest: Option<(u64, PathBuf, usize)> = None;
            for (d, (m, _)) in &manifests {
                if keep_at_least_one && m.entries.len() <= 1 {
                    continue;
                }
                for (idx, e) in m.entries.iter().enumerate() {
                    if same_dir_identity(d, keep_dir) && e.id == keep_id {
                        continue;
                    }
                    if oldest.as_ref().is_none_or(|(ts, _, _)| e.ts < *ts) {
                        oldest = Some((e.ts, d.clone(), idx));
                    }
                }
            }
            let Some((_, d, idx)) = oldest else { break };
            let (m, mlen) = manifests.get_mut(&d).unwrap();
            let dropped = m.entries.remove(idx);
            let payload_bytes = entry_disk_bytes(&d, &dropped);
            let new_mlen = serde_json::to_vec(&*m).map_or(*mlen, |v| v.len() as u64);
            let delta_m = mlen.saturating_sub(new_mlen);
            *mlen = new_mlen;
            total = total.saturating_sub(payload_bytes).saturating_sub(delta_m);
            evicted_by_dir.entry(d).or_default().push(dropped);
        }
    }
    // Commit each updated manifest FIRST, then remove evicted files only for committed manifests.
    for (d, evicted) in evicted_by_dir {
        if let Some((m, _)) = manifests.get(&d) {
            if write_manifest(&d, m).is_ok() {
                for dropped in &evicted {
                    remove_entry_files(&d, dropped);
                }
            }
        }
    }
}

// --- Open Sync-conflict check --------------------------------------------------------------------

/// Whether an unresolved Syncthing / Pocket Sync conflict file sits beside `sram_path`
/// (case-folded on FAT32/exFAT so `GAME.sync-conflict-….SRM` blocks restoring `Game.srm`).
pub fn has_open_conflict(sram_path: &Path) -> bool {
    let (Some(dir), Some(name)) = (sram_path.parent(), sram_path.file_name().and_then(|n| n.to_str())) else {
        return false;
    };
    has_open_conflict_with_case(dir, name, path_may_be_case_insensitive(dir))
}

fn has_open_conflict_with_case(dir: &Path, name: &str, case_insensitive: bool) -> bool {
    let (stem, ext) = name.rsplit_once('.').map_or((name, ""), |(s, e)| (s, e));
    const MARKER: &str = ".sync-conflict-";
    let eq = |a: &str, b: &str| if case_insensitive { str_eq_casefold(a, b) } else { a == b };
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            e.file_name().to_str().is_some_and(|n| {
                let at = if case_insensitive {
                    n.to_ascii_lowercase().find(MARKER)
                } else {
                    n.find(MARKER)
                };
                let Some(at) = at else { return false };
                let cand_stem = &n[..at];
                let rest = &n[at + MARKER.len()..];
                if !eq(cand_stem, stem) {
                    return false;
                }
                let ext_ok = if ext.is_empty() {
                    true
                } else {
                    rest.rsplit_once('.').is_some_and(|(_, cand_ext)| eq(cand_ext, ext))
                };
                ext_ok && e.file_type().is_ok_and(|t| t.is_file())
            })
        })
}

// --- Crash-safe 4-phase Restore Transaction ------------------------------------------------------

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct FileMove {
    from: PathBuf,
    to: PathBuf,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct RestoreTx {
    version: u32,
    now: u64,
    /// Staged SRAM temp file -> destination SRAM path.
    sram: FileMove,
    /// Expected SHA-256 of destination SRAM (verified on crash recovery if staging file was already moved).
    sram_sha256: String,
    /// Optional staged RTC temp file -> destination RTC path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rtc: Option<FileMove>,
    /// Expected SHA-256 of destination RTC (verified on crash recovery if staging file was already moved).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rtc_sha256: Option<String>,
    /// Stale active RTC file to remove when restoring an older entry that had no RTC
    /// (already safely backed up in `BeforeRestore` before the journal is written).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rtc_remove: Option<PathBuf>,
    /// Active auto-state files (+ paired previews/markers) parked to unique `.parked-<ts>-<n>` names
    /// in the same directory so neither `slots::auto_written()` nor coexisting `.auto`/`.taken` files
    /// ever overwrite or delete them.
    park_auto: Vec<FileMove>,
    /// The starts of the game's state names, whose lock a replay needs too. Empty in a journal of an older version: then the
    /// save's own place says it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    bases: Vec<PathBuf>,
}

/// Choose a unique, non-colliding parked path in the same directory as `src` that is ignored by
/// `slots::resume()`, `slots::auto_written()`, `frozen::scan_timed()`, and Storage's old-state cleanup.
/// Always keeps the resulting filename within the 255-byte filesystem limit (`NAME_MAX` / FAT32 LFN).
fn unique_parked_path(src: &Path, now: u64, reserved: &[PathBuf]) -> Option<PathBuf> {
    let base_name = src.file_name()?.to_str()?;
    for idx in 0u32..10_000 {
        let suffix = format!(".parked-{now}-{idx}");
        let name = if base_name.len() + suffix.len() <= 255 {
            format!("{base_name}{suffix}")
        } else {
            let hash = sha256_bytes(base_name.as_bytes());
            let tag = &hash[..8];
            let max_prefix = 255usize.saturating_sub(1 + tag.len() + suffix.len());
            let mut cut = max_prefix.min(base_name.len());
            while cut > 0 && !base_name.is_char_boundary(cut) {
                cut -= 1;
            }
            let prefix = base_name[..cut].trim_end_matches(['.', ' ']);
            format!("{prefix}-{tag}{suffix}")
        };
        let candidate = src.with_file_name(name);
        if !candidate.exists() && fs::symlink_metadata(&candidate).is_err() && !reserved.contains(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// Whether `path` sits on a mount that may perform case-insensitive lookups (e.g. FAT32/exFAT
/// on TrimUI Brick, or fail-closed if `/proc/self/mountinfo` cannot be read on Linux).
pub fn path_may_be_case_insensitive(path: &Path) -> bool {
    let Ok(mounts) = read_mountinfo() else {
        return true;
    };
    let canon = canonicalize_best_effort(path);
    mount_backing_entry(&canon, &mounts).is_some_and(|(m, _)| m.maybe_case_insensitive)
}

/// Whether another installed game in the same system shares `rom_path`'s file stem (case-folded on
/// FAT32/exFAT, including exFAT upcase collisions such as `σ` vs `ς` → `Σ`). When true, restoring
/// a battery save is refused with [`RestoreError::SharedName`] so neither a twin's shared
/// auto-state nor a twin's shared central battery save (dArkOS/Brick) can be clobbered.
pub fn has_shared_stem_twin<'a>(
    rom_path: &Path,
    shown: impl Iterator<Item = &'a Path>,
    hidden: impl Iterator<Item = &'a Path>,
    in_system: impl Fn(&Path) -> bool,
    case_insensitive: bool,
) -> bool {
    !crate::frozen::twins_matching(rom_path, shown, hidden, in_system, case_insensitive).is_empty()
}

/// Active auto-state resume files (and their paired `.png` previews and `.battery-unsaved` markers)
/// to park when restoring a battery save, covering both NDS cores (`melondsds` and `dsperate`) and
/// both compressed (`.pstate.auto.z`) and legacy (`.pstate.auto`) + `.taken` files.
/// Fails closed if any existing candidate is a symlink or non-regular file, or cannot be inspected.
/// Every place a game's Continue state can be (both NDS cores, armGBA's own): what a restore parks.
fn auto_bases(states_dir: &Path, system: &str, rom_stem: &str) -> Vec<PathBuf> {
    let base = states_dir.join(system).join(rom_stem);
    let mut bases = vec![base.clone()];
    if system == "nds" {
        let dsperate = crate::ds::state_base(&base, "dsperate");
        if dsperate != base {
            bases.push(dsperate);
        }
    }
    if system == "psx" {
        bases.push(crate::frozen_phone::swanstation_state_base(&base, crate::frozen_phone::SWANSTATION_CORE));
    }
    // armGBA's and GBA DS's moments are apart from the other Game Boy cores' (`armgba::bases`): a restored save parks them too.
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    if crate::armgba::is_system(system) {
        bases.extend(crate::armgba::bases(system, &base).into_iter().skip(1));
    }
    bases
}

/// When the newest of the game's Continue states was written (every one a battery restore would park, `.taken` ones
/// too); None when it has none.
pub fn auto_state_time(states_dir: &Path, system: &str, rom_stem: &str) -> Option<u64> {
    auto_bases(states_dir, system, rom_stem)
        .iter()
        .flat_map(|b| crate::slots::auto_candidates(&crate::slots::auto_path(b), false))
        .filter_map(|p| fs::symlink_metadata(p).ok().filter(|m| m.is_file()))
        .filter_map(|m| m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs()))
        .max()
}

fn auto_park_moves(states_dir: &Path, system: &str, rom_stem: &str, now: u64) -> io::Result<Vec<FileMove>> {
    let bases = auto_bases(states_dir, system, rom_stem);
    let mut moves = Vec::new();
    let mut reserved = Vec::new();
    let mut seen_from = Vec::new();
    for b in bases {
        let auto = crate::slots::auto_path(&b);
        // `include_retry = false`: every `.pstate.auto.z`, `.pstate.auto.z.taken`, and legacy `.pstate.auto` / `.taken`.
        let candidates = crate::slots::auto_candidates(&auto, false);
        for p in candidates {
            // Park the state file itself AND its paired preview `.png` and `.battery-unsaved` marker if present.
            let mut preview = p.as_os_str().to_os_string();
            preview.push(".png");
            let mut unsaved = p.as_os_str().to_os_string();
            unsaved.push(".battery-unsaved");
            for src in [p, PathBuf::from(preview), PathBuf::from(unsaved)] {
                if seen_from.contains(&src) {
                    continue;
                }
                match fs::symlink_metadata(&src) {
                    Err(e)
                        if e.kind() == io::ErrorKind::NotFound
                            || e.raw_os_error() == Some(libc::ENAMETOOLONG) =>
                    {
                        continue
                    }
                    Err(e) => return Err(e),
                    Ok(m) if m.file_type().is_symlink() => {
                        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "auto-state candidate is a symlink"));
                    }
                    Ok(m) if !m.is_file() => {
                        return Err(io::Error::new(io::ErrorKind::InvalidInput, "auto-state candidate is not a regular file"));
                    }
                    Ok(_) => {
                        let to = unique_parked_path(&src, now, &reserved)
                            .ok_or_else(|| io::Error::new(io::ErrorKind::AlreadyExists, "could not allocate parked auto-state path"))?;
                        seen_from.push(src.clone());
                        reserved.push(to.clone());
                        moves.push(FileMove { from: src, to });
                    }
                }
            }
        }
    }
    Ok(moves)
}

fn stage_temp_file(dest: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let pid = std::process::id();
    for n in 0u32..64 {
        // Short fixed-length hidden staging name in the destination directory: never exceeds the
        // 255-byte filename limit even when `dest` itself has a maximum-length ROM stem.
        let tmp = dest.with_file_name(format!(".pui-restore-{pid}-{n}.tmp"));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&tmp)
        {
            Ok(mut f) => {
                if let Err(e) = f.write_all(bytes).and_then(|()| f.sync_all()) {
                    drop(f);
                    let _ = fs::remove_file(&tmp);
                    return Err(e);
                }
                drop(f);
                // Make the staging directory entry durable BEFORE the restore journal is written.
                if let Err(e) = sync_parent(&tmp) {
                    let _ = fs::remove_file(&tmp);
                    return Err(e);
                }
                return Ok(tmp);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "could not create restore staging file"))
}

#[cfg(test)]
std::thread_local! {
    static FAIL_NEXT_SYNC_DIR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn unsynced_journal_removals() -> &'static Mutex<HashSet<PathBuf>> {
    static SET: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    SET.get_or_init(|| Mutex::new(HashSet::new()))
}

fn startup_synced_roots() -> &'static Mutex<HashSet<PathBuf>> {
    static SET: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    SET.get_or_init(|| Mutex::new(HashSet::new()))
}

fn normalize_root_key(root: &Path) -> PathBuf {
    root.components().collect()
}

fn mark_unsynced_removal(history_root: &Path) {
    let key = normalize_root_key(history_root);
    unsynced_journal_removals().lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone());
    startup_synced_roots().lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
}

fn clear_unsynced_removal(history_root: &Path) {
    let key = normalize_root_key(history_root);
    unsynced_journal_removals().lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
}

fn has_unsynced_removal(history_root: &Path) -> bool {
    let key = normalize_root_key(history_root);
    unsynced_journal_removals().lock().unwrap_or_else(|e| e.into_inner()).contains(&key)
}

fn mark_startup_synced(history_root: &Path) {
    let key = normalize_root_key(history_root);
    startup_synced_roots().lock().unwrap_or_else(|e| e.into_inner()).insert(key);
}

fn is_startup_synced(history_root: &Path) -> bool {
    let key = normalize_root_key(history_root);
    startup_synced_roots().lock().unwrap_or_else(|e| e.into_inner()).contains(&key)
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(test)]
    if FAIL_NEXT_SYNC_DIR.with(|f| f.replace(false)) {
        return Err(io::Error::other("injected sync_dir failure"));
    }
    let d = fs::File::open(dir)?;
    d.sync_all()
}

fn sync_parent(path: &Path) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        sync_dir(dir)?;
    }
    Ok(())
}

/// Ensure `history_root` has been durably `sync_all()`-ed at least once in this process if it
/// exists on disk, so an unsynced journal unlink from a prior process lifetime cannot resurrect
/// `.restore-tx.json` after gameplay or external save writes proceed.
fn ensure_root_synced_if_exists(history_root: &Path) -> Result<(), String> {
    if is_startup_synced(history_root) {
        return Ok(());
    }
    match fs::symlink_metadata(history_root) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("could not inspect save history folder: {e}")),
        Ok(_) => {}
    }
    sync_dir(history_root).map_err(|e| format!("could not sync save history folder: {e}"))?;
    mark_startup_synced(history_root);
    Ok(())
}

/// Unlink `.restore-tx.json` and durably sync its parent directory. Marks `history_root` as having
/// an unsynced removal BEFORE calling `remove_file` so neither a concurrent unlocked `stat` nor a
/// subsequent launch/external write can treat `NotFound` as finalized until `sync_parent` succeeds.
fn finalize_tx_journal(history_root: &Path, tx_path: &Path) -> io::Result<()> {
    mark_unsynced_removal(history_root);
    match fs::remove_file(tx_path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    sync_parent(tx_path)?;
    clear_unsynced_removal(history_root);
    mark_startup_synced(history_root);
    Ok(())
}

/// Fsync `leaf_dir` and every ancestor directory up to and including `stop_at`'s parent.
fn sync_dir_chain(leaf_dir: &Path, stop_at: &Path) -> io::Result<()> {
    let stop_parent = stop_at.parent();
    let mut cur = Some(leaf_dir);
    while let Some(d) = cur {
        fs::File::open(d)?.sync_all()?;
        if Some(d) == stop_parent || (stop_parent.is_none() && d == stop_at) {
            break;
        }
        cur = d.parent();
    }
    Ok(())
}

fn set_mtime_secs(path: &Path, secs: u64) {
    if let Ok(f) = fs::File::options().write(true).open(path) {
        let _ = f.set_modified(UNIX_EPOCH + Duration::from_secs(secs));
        let _ = f.sync_all();
    }
}

/// Validate that a `FileMove` stays strictly inside `root` (no symlinks, same parent directory).
fn validate_move_under(root: &Path, mv: &FileMove) -> io::Result<()> {
    verify_no_symlinks_under(root, &mv.from)?;
    verify_no_symlinks_under(root, &mv.to)?;
    if mv.from.parent() != mv.to.parent() || mv.from == mv.to {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "cross-directory restore move"));
    }
    Ok(())
}

/// Validate every path in `tx` against root boundaries, mount boundaries, and symlink freedom
/// (called both BEFORE persisting the journal and again on replay in `execute_tx`).
fn validate_tx(tx: &RestoreTx, save_root: &Path, states_dir: &Path) -> io::Result<()> {
    validate_move_under(save_root, &tx.sram)?;
    if !is_under_save_root(save_root, &tx.sram.to) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "path outside root"));
    }
    if let Some(rtc) = &tx.rtc {
        validate_move_under(save_root, rtc)?;
        if !is_under_save_root(save_root, &rtc.to) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "path outside root"));
        }
    }
    if let Some(rm) = &tx.rtc_remove {
        verify_no_symlinks_under(save_root, rm)?;
        if !is_under_save_root(save_root, rm) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "path outside root"));
        }
    }
    for mv in &tx.park_auto {
        validate_move_under(states_dir, mv)?;
    }
    Ok(())
}

/// The locks of the games whose Continue `bases` name: no game of them runs, and none starts, while the save and the moments
/// of its other states change places.
fn lock_moments(bases: &[PathBuf]) -> io::Result<Vec<crate::save_copy::GameLock>> {
    let bases: Vec<&Path> = bases.iter().map(PathBuf::as_path).collect();
    outside::lock_all_soon(&outside::data_dir(), &bases)?.ok_or_else(|| io::Error::new(io::ErrorKind::WouldBlock, crate::save_copy::SAVES_IN_USE))
}

/// Execute a persisted restore transaction idempotently (safe to replay after a power cut).
/// Verifies path boundaries, symlink freedom, destination SHA-256 on replay, and directory fsync.
fn execute_tx(tx: &RestoreTx, save_root: &Path, states_dir: &Path, locks: &[crate::save_copy::GameLock]) -> io::Result<()> {
    // 1. Validate every path in the journal before touching anything on disk.
    validate_tx(tx, save_root, states_dir)?;
    let exclusion = |base: &Path| locks.iter().map(Exclusion::of).find(|x| x.covers(base)).ok_or_else(|| io::Error::other("no lock for the auto-state"));

    // 2. Commit SRAM (always verify staging SHA-256 before rename, or destination SHA-256 on replay).
    // Always fsync the parent directory even on replay so a rename whose prior fsync failed is durable
    // before the journal is removed.
    if fs::symlink_metadata(&tx.sram.from).is_ok_and(|m| m.is_file()) {
        if sha256_file(&tx.sram.from).ok().as_deref() != Some(tx.sram_sha256.as_str()) {
            return Err(io::Error::other("sram staging file checksum mismatch"));
        }
        fs::rename(&tx.sram.from, &tx.sram.to)?;
        set_mtime_secs(&tx.sram.to, tx.now);
    } else if sha256_file(&tx.sram.to).ok().as_deref() != Some(tx.sram_sha256.as_str()) {
        return Err(io::Error::other("sram staging file missing and destination checksum does not match"));
    }
    sync_parent(&tx.sram.to)?;
    if tx.sram.from.parent() != tx.sram.to.parent() {
        sync_parent(&tx.sram.from)?;
    }

    // 3. Commit RTC (always verify staging SHA-256 before rename, or destination SHA-256 on replay).
    // Stale active RTC when restoring a no-RTC save is staged as a 0-byte file so Pocket Sync pushes
    // the cleared clock forward rather than pulling a peer's stale RTC back.
    if let Some(rtc) = &tx.rtc {
        let want_sha = tx.rtc_sha256.as_deref().ok_or_else(|| io::Error::other("missing rtc checksum in journal"))?;
        if fs::symlink_metadata(&rtc.from).is_ok_and(|m| m.is_file()) {
            if sha256_file(&rtc.from).ok().as_deref() != Some(want_sha) {
                return Err(io::Error::other("rtc staging file checksum mismatch"));
            }
            fs::rename(&rtc.from, &rtc.to)?;
            set_mtime_secs(&rtc.to, tx.now);
        } else if sha256_file(&rtc.to).ok().as_deref() != Some(want_sha) {
            return Err(io::Error::other("rtc staging file missing and destination checksum does not match"));
        }
        sync_parent(&rtc.to)?;
        if rtc.from.parent() != rtc.to.parent() {
            sync_parent(&rtc.from)?;
        }
    } else if let Some(rm) = &tx.rtc_remove {
        // Legacy v2 journal: write a 0-byte cleared `.rtc` (matching current restores) so
        // `libretro::read_rtc` ignores it and Pocket Sync advances its version vector rather than
        // silently pulling a peer's stale `.rtc` back on the next sync.
        if sha256_file(rm).ok().as_deref() != Some(sha256_bytes(b"").as_str()) {
            crate::fsutil::write_atomic(rm, b"")?;
            set_mtime_secs(rm, tx.now);
        }
        sync_parent(rm)?;
    }

    // 4. Park active auto-states non-destructively (`rename_no_replace_fallback`, propagating errors).
    for mv in &tx.park_auto {
        if fs::symlink_metadata(&mv.from).is_ok_and(|m| m.is_file()) {
            match outside::base_of(&mv.from) {
                Some(base) => outside::park_at(&base, &mv.from, &mv.to, &exclusion(&base)?).map_err(|b| io::Error::other(b.to_string()))?,
                None => crate::exfat_rename::rename_no_replace_fallback(&mv.from, &mv.to)?,
            }
        } else if !fs::symlink_metadata(&mv.to).is_ok_and(|m| m.is_file()) {
            return Err(io::Error::other("auto-state park move neither at source nor destination"));
        }
        sync_parent(&mv.to)?;
        if mv.from.parent() != mv.to.parent() {
            sync_parent(&mv.from)?;
        }
    }
    Ok(())
}

/// Proof that the caller currently holds `save_history`'s cross-process lock and has verified no
/// restore journal is pending on disk.
pub struct ExternalWriteGuard<'a> {
    history_root: &'a Path,
    _guard: HistoryGuard,
}

impl<'a> ExternalWriteGuard<'a> {
    /// Remove a game's history folder while already holding the save-history lock (avoids
    /// re-locking the non-reentrant mutex).
    pub fn delete_game_history(&self, save_root: &Path, sram_path: &Path) -> io::Result<u64> {
        delete_game_history_locked(self.history_root, save_root, sram_path)
    }
}

/// Hold the save-history lock while an external writer (such as the Web Companion or game-with-saves
/// delete) modifies active saves, refusing if an unresolved restore journal is pending on disk so
/// recovery checksums cannot be broken. Never creates `history_root`.
pub fn guard_external_save_write<T, E>(
    history_root: &Path,
    busy: impl Fn(String) -> E,
    write: impl FnOnce(&ExternalWriteGuard<'_>) -> Result<T, E>,
) -> Result<T, E> {
    let guard = lock_history(history_root).map_err(|e| busy(format!("could not lock save history: {e}")))?;
    let tx_path = history_root.join(RESTORE_TX);
    match fs::symlink_metadata(&tx_path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if has_unsynced_removal(history_root) {
                sync_parent(&tx_path).map_err(|e| busy(format!("could not sync finalized restore journal: {e}")))?;
                clear_unsynced_removal(history_root);
                mark_startup_synced(history_root);
            } else {
                ensure_root_synced_if_exists(history_root).map_err(&busy)?;
            }
            let ext = ExternalWriteGuard { history_root, _guard: guard };
            write(&ext)
        }
        Ok(_) => Err(busy("An older save restore is waiting to finish. Finish it on the device first.".into())),
        Err(e) => Err(busy(format!("could not inspect restore journal: {e}"))),
    }
}

/// Inspect whether a pending restore journal exists and return its target save/RTC paths so callers
/// (UI restore and pre-launch recovery) can serialize recovery under Pocket Sync's `Store` lock and
/// include those paths in conflict checks and version-vector bookkeeping.
///
/// Fast-paths with a single `stat` returning `Ok(None)` ONLY when the journal is `NotFound` and
/// `history_root` has no unsynced journal removal; any other filesystem or parse error fails
/// closed (`Err`).
pub fn pending_restore_paths(history_root: &Path) -> Result<Option<Vec<PathBuf>>, String> {
    let tx_path = history_root.join(RESTORE_TX);
    match fs::symlink_metadata(&tx_path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if !has_unsynced_removal(history_root) {
                ensure_root_synced_if_exists(history_root)?;
                return Ok(None);
            }
        }
        Err(e) => return Err(format!("could not inspect restore journal: {e}")),
        Ok(_) => {}
    }
    let _guard = lock_history(history_root).map_err(|e| format!("could not lock save history: {e}"))?;
    match fs::symlink_metadata(&tx_path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if has_unsynced_removal(history_root) {
                return Ok(Some(Vec::new()));
            }
            ensure_root_synced_if_exists(history_root)?;
            return Ok(None);
        }
        Err(e) => return Err(format!("could not inspect restore journal: {e}")),
        Ok(_) => {}
    }
    verify_no_symlinks_under(history_root, &tx_path).map_err(|e| format!("unsafe restore journal path: {e}"))?;
    let bytes = fs::read(&tx_path).map_err(|e| format!("could not read restore journal: {e}"))?;
    let tx: RestoreTx = serde_json::from_slice(&bytes).map_err(|e| format!("corrupt restore journal: {e}"))?;
    if tx.version != 2 {
        return Err(format!("unsupported restore journal version {}", tx.version));
    }
    let mut paths = vec![tx.sram.to];
    if let Some(rtc) = tx.rtc {
        paths.push(rtc.to);
    }
    if let Some(rm) = tx.rtc_remove {
        paths.push(rm);
    }
    Ok(Some(paths))
}

/// Recover any interrupted restore transaction under `history_root` (call at app startup and before
/// launching any game). Fast-paths with a single `stat` returning `Ok(false)` ONLY when the journal
/// is `NotFound` and no journal removal awaits a directory fsync; any other error fails closed
/// (`Err`) without deleting the journal.
pub fn recover_pending_restore(history_root: &Path, save_root: &Path, states_dir: &Path) -> Result<bool, String> {
    recover_pending_restore_with_hook(history_root, save_root, states_dir, || Ok(()))
}

/// Like [`recover_pending_restore`], running `before_finalize` (e.g. durably saving Pocket Sync's
/// bumped `versions.json`) AFTER files are committed on disk and STRICTLY BEFORE removing
/// `.restore-tx.json`, so a power cut before `before_finalize` completes leaves the journal on disk.
pub fn recover_pending_restore_with_hook(
    history_root: &Path,
    save_root: &Path,
    states_dir: &Path,
    before_finalize: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    let tx_path = history_root.join(RESTORE_TX);
    match fs::symlink_metadata(&tx_path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if !has_unsynced_removal(history_root) {
                ensure_root_synced_if_exists(history_root)?;
                return Ok(false);
            }
        }
        Err(e) => return Err(format!("could not inspect restore journal: {e}")),
        Ok(_) => {}
    }
    let _guard = lock_history(history_root).map_err(|e| format!("could not lock save history: {e}"))?;
    recover_pending_restore_locked(history_root, save_root, states_dir, before_finalize)
}

fn recover_pending_restore_locked(
    history_root: &Path,
    save_root: &Path,
    states_dir: &Path,
    before_finalize: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    let tx_path = history_root.join(RESTORE_TX);
    if let Err(e) = fs::symlink_metadata(&tx_path) {
        if e.kind() == io::ErrorKind::NotFound {
            if has_unsynced_removal(history_root) {
                sync_parent(&tx_path).map_err(|e| format!("could not sync finalized restore journal: {e}"))?;
                clear_unsynced_removal(history_root);
                mark_startup_synced(history_root);
                return Ok(true);
            }
            ensure_root_synced_if_exists(history_root)?;
            return Ok(false);
        }
        return Err(format!("could not inspect restore journal: {e}"));
    }
    verify_no_symlinks_under(history_root, &tx_path).map_err(|e| format!("unsafe restore journal path: {e}"))?;
    let bytes = fs::read(&tx_path).map_err(|e| format!("could not read restore journal: {e}"))?;
    let tx: RestoreTx = serde_json::from_slice(&bytes).map_err(|e| format!("corrupt restore journal: {e}"))?;
    if tx.version != 2 {
        return Err(format!("unsupported restore journal version {}", tx.version));
    }
    // The game's own lock, also when it had no Continue to park: its battery save is what is replaced.
    let mut bases: Vec<PathBuf> = tx.park_auto.iter().filter_map(|mv| outside::base_of(&mv.from)).collect();
    bases.extend(tx.bases.iter().filter(|b| b.starts_with(states_dir)).cloned());
    bases.push(outside::base_of_save(states_dir, save_root, &tx.sram.to).unwrap_or_else(|| tx.sram.to.with_extension("")));
    let locks = lock_moments(&bases).map_err(|e| format!("restore replay failed: {e}"))?;
    execute_tx(&tx, save_root, states_dir, &locks).map_err(|e| format!("restore replay failed: {e}"))?;
    before_finalize()?;
    finalize_tx_journal(history_root, &tx_path).map_err(|e| format!("could not finalize restore journal: {e}"))?;
    Ok(true)
}

/// Roll back a `BeforeRestore` entry when a restore aborts cleanly before persisting its journal,
/// so repeated failed attempts never accumulate duplicate entries or displace older saves.
fn rollback_before_restore(dir: &Path, entry_id: &str) {
    let Ok(Some(mut manifest)) = read_manifest_strict(dir) else { return };
    let Some(pos) = manifest.entries.iter().position(|e| e.id == entry_id) else { return };
    let removed = manifest.entries.remove(pos);
    if write_manifest(dir, &manifest).is_ok() {
        let _ = fs::remove_file(dir.join(&removed.stored));
        if let Some(rtc) = &removed.rtc_stored {
            let _ = fs::remove_file(dir.join(rtc));
        }
        let _ = sync_parent(&dir.join(MANIFEST));
    }
}

/// Restore a historical battery-save version with a crash-safe 4-phase transaction:
/// 1. Refuse if an unresolved prior journal exists, if target paths are symlinks / outside `save_root`,
///    if an open Sync conflict sits beside SRAM or RTC, or if the history entry's SHA-256 fails.
/// 2. Back up the current active SRAM (+ RTC, even if only RTC exists) as `Reason::BeforeRestore` first;
///    any failure aborts with zero changes to active files.
/// 3. Stage restored files + persist `.restore-tx.json` (v2, with expected SHA-256 + optional stale-RTC
///    removal + unique non-destructive `.parked-*` auto-state moves across both NDS cores) + commit.
/// 4. Remove journal and fsync.
#[allow(clippy::too_many_arguments)]
pub fn restore_battery(
    history_root: &Path,
    save_root: &Path,
    states_dir: &Path,
    system: &str,
    rom_stem: &str,
    sram_path: &Path,
    rtc_path: Option<&Path>,
    entry_id: &str,
    now: u64,
    limits: Limits,
) -> Result<Restored, RestoreError> {
    restore_battery_inner(
        history_root,
        save_root,
        states_dir,
        system,
        rom_stem,
        sram_path,
        rtc_path,
        entry_id,
        now,
        limits,
        true,
        || Ok(()),
        || Ok(()),
    )
}

/// Like [`restore_battery`], running `before_finalize` (e.g. durably saving Pocket Sync's bumped
/// `versions.json`) AFTER files are committed on disk and STRICTLY BEFORE removing
/// `.restore-tx.json`, so a power cut before `before_finalize` completes leaves the journal on disk.
/// Refuses to silently auto-recover an unrelated prior journal (callers recover that first in its
/// own transaction).
#[allow(clippy::too_many_arguments)]
pub fn restore_battery_with_hook(
    history_root: &Path,
    save_root: &Path,
    states_dir: &Path,
    system: &str,
    rom_stem: &str,
    sram_path: &Path,
    rtc_path: Option<&Path>,
    entry_id: &str,
    now: u64,
    limits: Limits,
    before_finalize: impl FnOnce() -> Result<(), String>,
) -> Result<Restored, RestoreError> {
    restore_battery_inner(
        history_root,
        save_root,
        states_dir,
        system,
        rom_stem,
        sram_path,
        rtc_path,
        entry_id,
        now,
        limits,
        false,
        before_finalize,
        || Ok(()),
    )
}

/// Like [`restore_battery`], with `precheck` asked under the history's lock before anything is touched: Err from it
/// refuses the restore (`RestoreError::Io`) with nothing changed. A sync that decided on the save before the lock uses
/// it to see the save is still the same (`romm_saves`).
#[allow(clippy::too_many_arguments)]
pub fn restore_battery_checked(
    history_root: &Path,
    save_root: &Path,
    states_dir: &Path,
    system: &str,
    rom_stem: &str,
    sram_path: &Path,
    rtc_path: Option<&Path>,
    entry_id: &str,
    now: u64,
    limits: Limits,
    precheck: impl FnOnce() -> Result<(), String>,
) -> Result<Restored, RestoreError> {
    restore_battery_inner(history_root, save_root, states_dir, system, rom_stem, sram_path, rtc_path, entry_id, now, limits, true, || Ok(()), precheck)
}

#[allow(clippy::too_many_arguments)]
fn restore_battery_inner(
    history_root: &Path,
    save_root: &Path,
    states_dir: &Path,
    system: &str,
    rom_stem: &str,
    sram_path: &Path,
    rtc_path: Option<&Path>,
    entry_id: &str,
    now: u64,
    limits: Limits,
    auto_recover_prior: bool,
    before_finalize: impl FnOnce() -> Result<(), String>,
    precheck: impl FnOnce() -> Result<(), String>,
) -> Result<Restored, RestoreError> {
    let _guard = lock_history(history_root).map_err(|e| RestoreError::Io(e.to_string()))?;
    if auto_recover_prior {
        if let Err(e) = recover_pending_restore_locked(history_root, save_root, states_dir, || Ok(())) {
            return Err(RestoreError::PartialCommit(e));
        }
    } else {
        match fs::symlink_metadata(history_root.join(RESTORE_TX)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if has_unsynced_removal(history_root) {
                    return Err(RestoreError::PartialCommit("An older save restore is waiting to finish. Finish it on the device first.".into()));
                }
                ensure_root_synced_if_exists(history_root).map_err(RestoreError::PartialCommit)?;
            }
            Ok(_) => return Err(RestoreError::PartialCommit("An older save restore is waiting to finish. Finish it on the device first.".into())),
            Err(e) => return Err(RestoreError::PartialCommit(e.to_string())),
        }
    }

    // Held to the end: the moments that make way are looked at, noted in the journal and moved under one and the same lock.
    let mut bases = auto_bases(states_dir, system, rom_stem);
    bases.extend(outside::base_of_save(states_dir, save_root, sram_path));
    let locks = lock_moments(&bases).map_err(|e| RestoreError::Io(e.to_string()))?;
    // The caller's last word under the history's lock (a RomM save sync: the save is still the one it decided on, no
    // restore from Older saves came in between).
    precheck().map_err(RestoreError::Io)?;
    // 1. Validate boundaries, mount containment, refuse symlinks, and check open Sync conflicts on SRAM and RTC.
    verify_no_symlinks_under(save_root, sram_path).map_err(|e| RestoreError::Io(e.to_string()))?;
    if !is_under_save_root(save_root, sram_path)
        || (history_root.starts_with(save_root) && !is_under_save_root(save_root, history_root))
    {
        return Err(RestoreError::Io("path outside root".into()));
    }
    if let Some(rp) = rtc_path {
        verify_no_symlinks_under(save_root, rp).map_err(|e| RestoreError::Io(e.to_string()))?;
        if !is_under_save_root(save_root, rp) {
            return Err(RestoreError::Io("path outside root".into()));
        }
    }
    if has_open_conflict(sram_path) || rtc_path.is_some_and(has_open_conflict) {
        return Err(RestoreError::OpenConflict);
    }

    let dir = game_dir(history_root, save_root, sram_path);
    verify_no_symlinks_under(history_root, &dir).map_err(|e| RestoreError::Damaged(e.to_string()))?;
    let key = save_key(save_root, sram_path);
    let manifest = read_manifest(&dir).ok_or_else(|| RestoreError::Damaged("missing index".into()))?;
    if !manifest.key.is_empty() && manifest.key != key {
        return Err(RestoreError::Damaged("history folder belongs to another save".into()));
    }
    let entry = manifest
        .entries
        .iter()
        .find(|e| e.id == entry_id)
        .cloned()
        .ok_or_else(|| RestoreError::Damaged("entry not found".into()))?;

    if !is_safe_filename(&entry.stored) || entry.rtc_stored.as_deref().is_some_and(|r| !is_safe_filename(r)) {
        return Err(RestoreError::Damaged("unsafe filename".into()));
    }
    let stored_sram = dir.join(&entry.stored);
    if !fs::symlink_metadata(&stored_sram).is_ok_and(|m| m.is_file()) {
        return Err(RestoreError::Damaged("file missing".into()));
    }
    let target_sram = fs::read(&stored_sram).map_err(|e| RestoreError::Damaged(e.to_string()))?;
    let target_rtc = match &entry.rtc_stored {
        Some(r) => {
            let p = dir.join(r);
            if !fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()) {
                return Err(RestoreError::Damaged("clock file missing".into()));
            }
            Some(fs::read(&p).map_err(|e| RestoreError::Damaged(e.to_string()))?)
        }
        None => None,
    };
    let actual_sha = combined_sha256(&target_sram, target_rtc.as_deref());
    if actual_sha != entry.sha256 {
        return Err(RestoreError::Damaged("checksum mismatch".into()));
    }

    // 2. Always back up the current active SRAM and/or RTC first as `BeforeRestore`.
    // Reject symlinks on active files; back up even when only RTC exists or SRAM is empty.
    let active_sram_meta = match fs::symlink_metadata(sram_path) {
        Ok(m) if m.file_type().is_symlink() => return Err(RestoreError::BackupFailed("active save is a symlink".into())),
        Ok(m) if m.is_file() => Some(m),
        Ok(_) => return Err(RestoreError::BackupFailed("active save is not a regular file".into())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(RestoreError::BackupFailed(e.to_string())),
    };
    let active_rtc_meta = match rtc_path {
        Some(rp) => match fs::symlink_metadata(rp) {
            Ok(m) if m.file_type().is_symlink() => return Err(RestoreError::BackupFailed("active clock is a symlink".into())),
            Ok(m) if m.is_file() => Some(m),
            Ok(_) => return Err(RestoreError::BackupFailed("active clock is not a regular file".into())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(RestoreError::BackupFailed(e.to_string())),
        },
        None => None,
    };
    let cur_sram = if active_sram_meta.is_some() {
        fs::read(sram_path).map_err(|e| RestoreError::BackupFailed(e.to_string()))?
    } else {
        Vec::new()
    };
    let cur_rtc = if active_rtc_meta.is_some() {
        Some(fs::read(rtc_path.unwrap()).map_err(|e| RestoreError::BackupFailed(e.to_string()))?)
    } else {
        None
    };
    let has_active_data = !cur_sram.is_empty() || cur_rtc.as_deref().is_some_and(|b| !b.is_empty());

    // 2. Prepare and validate the full transaction (staging files, auto-state park moves, path/symlink
    //    checks, and serialized journal) BEFORE creating `BeforeRestore`, so any pre-commit failure
    //    (e.g. symlinked auto-state or full disk) never leaves duplicate `BeforeRestore` entries behind.
    let staged_sram = stage_temp_file(sram_path, &target_sram).map_err(|e| RestoreError::Io(e.to_string()))?;
    let (staged_rtc, rtc_sha256, rtc_remove) = match (rtc_path, target_rtc.as_deref()) {
        (Some(rp), Some(rb)) => match stage_temp_file(rp, rb) {
            Ok(tmp) => (Some(FileMove { from: tmp, to: rp.to_path_buf() }), Some(sha256_bytes(rb)), None),
            Err(e) => {
                let _ = fs::remove_file(&staged_sram);
                return Err(RestoreError::Io(e.to_string()));
            }
        },
        // When restoring a no-RTC entry with an RTC target path, always stage an empty 0-byte
        // `.rtc` (even if no local `.rtc` exists right now): `libretro::read_rtc` ignores 0-byte
        // files, and Pocket Sync records + advances the version vector so a peer still holding an
        // older `.rtc` cannot silently pull it back onto this device.
        (Some(rp), None) => match stage_temp_file(rp, b"") {
            Ok(tmp) => (Some(FileMove { from: tmp, to: rp.to_path_buf() }), Some(sha256_bytes(b"")), None),
            Err(e) => {
                let _ = fs::remove_file(&staged_sram);
                return Err(RestoreError::Io(e.to_string()));
            }
        },
        _ => (None, None, None),
    };
    let cleanup_staged = |sram_tmp: &Path, rtc_mv: &Option<FileMove>| {
        let _ = fs::remove_file(sram_tmp);
        if let Some(r) = rtc_mv {
            let _ = fs::remove_file(&r.from);
        }
    };
    let park_auto_moves = match auto_park_moves(states_dir, system, rom_stem, now) {
        Ok(moves) => moves,
        Err(e) => {
            cleanup_staged(&staged_sram, &staged_rtc);
            return Err(RestoreError::Io(e.to_string()));
        }
    };
    let parked_count = park_auto_moves.len();

    let tx = RestoreTx {
        version: 2,
        now,
        sram: FileMove { from: staged_sram.clone(), to: sram_path.to_path_buf() },
        sram_sha256: sha256_bytes(&target_sram),
        rtc: staged_rtc.clone(),
        rtc_sha256,
        rtc_remove,
        park_auto: park_auto_moves,
        bases,
    };
    let tx_path = history_root.join(RESTORE_TX);
    if let Err(e) = verify_no_symlinks_under(history_root, &tx_path).and_then(|()| validate_tx(&tx, save_root, states_dir)) {
        cleanup_staged(&staged_sram, &staged_rtc);
        return Err(RestoreError::Io(e.to_string()));
    }
    let tx_json = match serde_json::to_vec(&tx) {
        Ok(b) => b,
        Err(e) => {
            cleanup_staged(&staged_sram, &staged_rtc);
            return Err(RestoreError::Io(e.to_string()));
        }
    };

    // 3. Back up the current active SRAM and/or RTC durably as `BeforeRestore` before persisting the journal.
    let before_id = if has_active_data {
        match capture_locked(
            history_root,
            save_root,
            sram_path,
            &cur_sram,
            rtc_path,
            cur_rtc.as_deref(),
            Reason::BeforeRestore,
            now,
            limits,
        ) {
            Ok(CaptureOutcome::Saved(b)) => Some(b.id),
            Ok(CaptureOutcome::Skipped(why)) => {
                cleanup_staged(&staged_sram, &staged_rtc);
                return Err(RestoreError::BackupFailed(why.into()));
            }
            Ok(CaptureOutcome::Duplicate | CaptureOutcome::Cooldown) => None,
            Err(e) => {
                cleanup_staged(&staged_sram, &staged_rtc);
                return Err(RestoreError::BackupFailed(e.to_string()));
            }
        }
    } else {
        None
    };

    // 4. Persist journal, execute atomic renames, remove journal, then enforce retention limits.
    if let Err(e) = crate::fsutil::write_atomic(&tx_path, &tx_json).and_then(|()| sync_parent(&tx_path)) {
        // Only clean up staging files (and the just-created BeforeRestore backup) after the journal
        // is durably absent (unlinked + parent directory fsynced); otherwise a power cut could
        // resurrect the journal pointing at deleted staging files.
        mark_unsynced_removal(history_root);
        let journal_gone = match fs::remove_file(&tx_path) {
            Ok(()) => sync_parent(&tx_path).is_ok(),
            Err(rm_err) if rm_err.kind() == io::ErrorKind::NotFound => sync_parent(&tx_path).is_ok(),
            Err(_) => false,
        };
        if journal_gone {
            clear_unsynced_removal(history_root);
            mark_startup_synced(history_root);
            cleanup_staged(&staged_sram, &staged_rtc);
            if let Some(ref bid) = before_id {
                rollback_before_restore(&dir, bid);
            }
            return Err(RestoreError::Io(e.to_string()));
        }
        return Err(RestoreError::PartialCommit(e.to_string()));
    }

    // Past the journal commit point: any error leaves the journal on disk and reports `PartialCommit`.
    if let Err(e) = execute_tx(&tx, save_root, states_dir, &locks) {
        return Err(RestoreError::PartialCommit(e.to_string()));
    }
    if let Err(e) = before_finalize() {
        return Err(RestoreError::PartialCommit(e));
    }
    if let Err(e) = finalize_tx_journal(history_root, &tx_path) {
        return Err(RestoreError::PartialCommit(e.to_string()));
    }
    if let Some(ref bid) = before_id {
        enforce_limits_locked(history_root, &dir, bid, limits);
    }

    Ok(Restored { before_id, parked_auto: parked_count })
}

// --- Non-coalescing background capture worker + exit spool on the card ----------------------------

/// The spool of versions before 0.8.3: tmpfs / `TMPDIR`. A power cut before `pocket-ui`'s drain lost what was in it, so
/// `pocket-core` now spools to [`spool_dir`] on the card; this one is still drained, so nothing an older one left is lost.
pub fn default_spool_dir() -> PathBuf {
    std::env::temp_dir().join("pocket-ui-save-history-spool")
}

/// Where `pocket-core` hands off pending captures to `pocket-ui` on exit: a hidden folder in the history root, on the
/// same card, written with `fsutil::write_atomic` (synced, renamed, folder synced), so a power cut or an empty battery
/// before the drain keeps them (the spool was in /tmp, unsynced). Costs one small synced write per pending
/// capture at exit, only when a capture was still pending.
pub fn spool_dir(history_root: &Path) -> PathBuf {
    history_root.join(".spool")
}

/// Every spool `pocket-ui` drains: the one on the card of [`default_root`], and the older /tmp one.
pub fn spool_dirs() -> Vec<PathBuf> {
    vec![spool_dir(&default_root()), default_spool_dir()]
}

/// Drains every spool of [`spool_dirs`]; the number of jobs processed.
pub fn drain_spools() -> usize {
    spool_dirs().iter().map(|d| drain_spool(d)).sum()
}

#[derive(Clone, Debug)]
pub struct CaptureJob {
    pub history_root: PathBuf,
    pub save_root: PathBuf,
    pub sram_path: PathBuf,
    pub sram_bytes: Vec<u8>,
    pub rtc_path: Option<PathBuf>,
    pub rtc_bytes: Option<Vec<u8>>,
    pub reason: Reason,
    pub now: u64,
    pub limits: Limits,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SpoolMeta {
    history_root: PathBuf,
    save_root: PathBuf,
    sram_path: PathBuf,
    rtc_path: Option<PathBuf>,
    reason: Reason,
    now: u64,
    limits: Limits,
    has_rtc: bool,
}

fn encode_spool_job(job: &CaptureJob) -> io::Result<Vec<u8>> {
    let meta = SpoolMeta {
        history_root: job.history_root.clone(),
        save_root: job.save_root.clone(),
        sram_path: job.sram_path.clone(),
        rtc_path: job.rtc_path.clone(),
        reason: job.reason,
        now: job.now,
        limits: job.limits,
        has_rtc: job.rtc_bytes.is_some(),
    };
    let meta_bytes = serde_json::to_vec(&meta).map_err(io::Error::other)?;
    let rtc = job.rtc_bytes.as_deref().unwrap_or(&[]);
    let mut out = Vec::with_capacity(12 + meta_bytes.len() + job.sram_bytes.len() + rtc.len());
    out.extend_from_slice(&(meta_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&meta_bytes);
    out.extend_from_slice(&(job.sram_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&job.sram_bytes);
    out.extend_from_slice(&(rtc.len() as u32).to_le_bytes());
    out.extend_from_slice(rtc);
    Ok(out)
}

fn decode_spool_job(bytes: &[u8]) -> Option<CaptureJob> {
    let take_slice = |off: &mut usize| -> Option<&[u8]> {
        let len_bytes: [u8; 4] = bytes.get(*off..*off + 4)?.try_into().ok()?;
        *off += 4;
        let len = u32::from_le_bytes(len_bytes) as usize;
        let slice = bytes.get(*off..*off + len)?;
        *off += len;
        Some(slice)
    };
    let mut off = 0;
    let meta: SpoolMeta = serde_json::from_slice(take_slice(&mut off)?).ok()?;
    let sram_bytes = take_slice(&mut off)?.to_vec();
    let rtc_raw = take_slice(&mut off)?;
    let rtc_bytes = if meta.has_rtc { Some(rtc_raw.to_vec()) } else { None };
    Some(CaptureJob {
        history_root: meta.history_root,
        save_root: meta.save_root,
        sram_path: meta.sram_path,
        sram_bytes,
        rtc_path: meta.rtc_path,
        rtc_bytes,
        reason: meta.reason,
        now: meta.now,
        limits: meta.limits,
    })
}

/// Tests: one spool job, written and synced on its own.
#[cfg(test)]
fn write_spool_job(spool_dir: &Path, seq: usize, job: &CaptureJob) -> io::Result<()> {
    write_spool_job_unsynced(spool_dir, seq, job)?;
    sync_spool(spool_dir)
}

/// One spool job, whole or absent (temporary file and rename, `fsutil::replace_file`), not yet synced: the exit writes all
/// of its jobs first and syncs once after (`sync_spool`), so Quit doesn't wait for the card once per job.
fn write_spool_job_unsynced(spool_dir: &Path, seq: usize, job: &CaptureJob) -> io::Result<()> {
    let payload = encode_spool_job(job)?;
    let pid = std::process::id();
    let name = format!("{:016}-{pid}-{seq}.spool", job.now);
    crate::fsutil::replace_file(&spool_dir.join(&name), &payload)
}

/// Everything written to the spool's file system is on the card: one `syncfs` for all the jobs of an exit.
fn sync_spool(spool_dir: &Path) -> io::Result<()> {
    #[cfg(test)]
    SPOOL_SYNCS.with(|n| n.set(n.get() + 1));
    #[cfg(test)]
    if SPOOL_SYNC_FAILS.get() {
        return Err(io::Error::from_raw_os_error(libc::EIO));
    }
    let f = fs::File::open(spool_dir)?;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        // SAFETY: the descriptor is open for the length of the call.
        if unsafe { libc::syncfs(std::os::fd::AsRawFd::as_raw_fd(&f)) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    f.sync_all()?;
    Ok(())
}

#[cfg(test)]
thread_local! {
    /// Tests: how many times this thread synced a spool.
    static SPOOL_SYNCS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: a spool sync on this thread fails (EIO).
    static SPOOL_SYNC_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Names the spool jobs of this process apart (an exit can spool twice: before Fast Switch's hand-over and in `Drop`).
static SPOOL_SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Drain any jobs handed off to `spool_dir` by an exiting `pocket-core` process.
/// Returns the number of spooled jobs processed.
pub fn drain_spool(spool_dir: &Path) -> usize {
    let Ok(rd) = fs::read_dir(spool_dir) else { return 0 };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = e.file_name();
            let s = name.to_str()?;
            if e.file_type().is_ok_and(|t| t.is_file()) && s.ends_with(".spool") && !s.starts_with('.') {
                Some(p)
            } else {
                // A spool write a power cut stopped (`write_atomic`'s temporary file): gone after a day.
                if s.ends_with(".tmp") && e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| SystemTime::now().duration_since(t).ok()).is_some_and(|age| age > Duration::from_secs(24 * 3600)) {
                    let _ = fs::remove_file(&p);
                }
                None
            }
        })
        .collect();
    files.sort();
    let mut processed = 0;
    for path in files {
        let raw = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => {
                // Keep on transient read error so a spooled capture is not lost; reap only if > 24 h old.
                eprintln!("save_history: spool read {} failed (kept for retry): {e}", path.display());
                let stale = fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| SystemTime::now().duration_since(t).ok())
                    .is_some_and(|age| age > Duration::from_secs(24 * 3600));
                if stale {
                    let _ = fs::remove_file(&path);
                }
                continue;
            }
        };
        if let Some(job) = decode_spool_job(&raw) {
            match capture(
                &job.history_root,
                &job.save_root,
                &job.sram_path,
                &job.sram_bytes,
                job.rtc_path.as_deref(),
                job.rtc_bytes.as_deref(),
                job.reason,
                job.now,
                job.limits,
            ) {
                Ok(_) => {
                    let _ = fs::remove_file(&path);
                    processed += 1;
                }
                Err(e) => {
                    // Keep the spooled job for retry on transient I/O errors unless stale (> 24 h).
                    eprintln!("save_history: spool capture of {} failed (kept for retry): {e}", job.sram_path.display());
                    let stale = fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| SystemTime::now().duration_since(t).ok())
                        .is_some_and(|age| age > Duration::from_secs(24 * 3600));
                    if stale {
                        let _ = fs::remove_file(&path);
                    }
                }
            }
        } else {
            let _ = fs::remove_file(&path);
        }
    }
    processed
}

/// Drain [`spool_dirs`] on a detached background thread so `pocket-ui` startup and the
/// post-game shelf return never wait on SD-card I/O.
pub fn drain_spool_in_background() -> Option<std::thread::JoinHandle<()>> {
    let dirs: Vec<PathBuf> = spool_dirs().into_iter().filter(|d| d.exists()).collect();
    if dirs.is_empty() {
        return None;
    }
    std::thread::Builder::new().name("save-history-drain".into()).spawn(move || {
        for dir in dirs {
            let _ = drain_spool(&dir);
        }
    }).ok()
}

#[derive(Default)]
struct WorkerState {
    jobs: VecDeque<CaptureJob>,
    in_flight: Option<CaptureJob>,
    quit: bool,
}

struct WorkerShared {
    state: Mutex<WorkerState>,
    changed: Condvar,
}

impl WorkerShared {
    fn lock(&self) -> MutexGuard<'_, WorkerState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Dedicated background worker for battery-save history captures. Unlike `SaveWriter`, jobs are
/// **never coalesced** (so a pre-session `BeforeOverwrite` snapshot is never overwritten by a
/// later periodic snapshot) and history failures never block or fail active SRAM writes.
///
/// When configured with a `spool_dir` (in production `pocket-core`, [`spool_dir`] on the card), `Drop`
/// never waits for a capture itself: any pending or in-flight jobs are written to the spool (a small
/// file each, one sync for all, only when one is pending) and drained asynchronously by `pocket-ui`
/// after `pocket-core` exits.
pub struct HistoryWorker {
    shared: Arc<WorkerShared>,
    thread: Option<JoinHandle<()>>,
    spool_dir: Option<PathBuf>,
    /// Where a job goes when the spool on the card refuses it (full, read-only): the older tmpfs spool, still drained.
    fallback_spool: PathBuf,
    /// Jobs written to `spool_dir` and not synced yet, with their numbers (`sync_pending_spool`).
    spool_unsynced: Vec<(usize, CaptureJob)>,
}

impl HistoryWorker {
    pub fn start() -> Self {
        Self::start_with_spool(None)
    }

    pub fn start_with_spool(spool_dir: Option<PathBuf>) -> Self {
        let shared = Arc::new(WorkerShared { state: Mutex::new(WorkerState::default()), changed: Condvar::new() });
        let s = shared.clone();
        let thread = std::thread::Builder::new()
            .name("save-history".into())
            .spawn(move || history_worker_loop(&s))
            .ok();
        HistoryWorker { shared, thread, spool_dir, fallback_spool: default_spool_dir(), spool_unsynced: Vec::new() }
    }

    /// Enqueue a capture job; returns immediately without waiting for disk I/O.
    pub fn submit(&self, job: CaptureJob) {
        if self.thread.is_none() {
            // Could not spawn thread: best-effort skip rather than stalling the game thread.
            eprintln!("save_history: worker thread unavailable, capture skipped");
            return;
        }
        let mut st = self.shared.lock();
        // Bound queue length so repeated periodic triggers on a stalled card never grow RAM unboundedly,
        // while always preserving any queued `BeforeOverwrite` snapshot.
        if st.jobs.len() >= 8 {
            if let Some(pos) = st.jobs.iter().position(|j| j.reason == Reason::Periodic) {
                st.jobs.remove(pos);
            } else {
                return;
            }
        }
        st.jobs.push_back(job);
        drop(st);
        self.shared.changed.notify_all();
    }

    /// Wait until all submitted jobs have finished (used by tests).
    pub fn wait(&self) {
        let mut st = self.shared.lock();
        while self.thread.is_some() && (!st.jobs.is_empty() || st.in_flight.is_some()) {
            st = self.shared.changed.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Hand off any queued or in-flight jobs to the configured spool (`spool_dir`) right away without
    /// waiting for SD-card I/O (called before Fast Switch announces handoff and on `Drop`).
    ///
    /// The jobs are written whole but not synced here: the one sync of the exit comes in `Drop` (`sync_pending_spool`). A
    /// job the card refuses goes to the tmpfs spool instead. pocket-core calls this after Fast Switch's announcement (the
    /// Brick's card is mounted `sync`: even these writes wait for it); a job the next game's drain misses waits for the
    /// following drain.
    pub fn flush_to_spool(&mut self) {
        let Some(spool) = self.spool_dir.clone() else { return };
        let pending = {
            let mut st = self.shared.lock();
            let mut jobs: Vec<CaptureJob> = Vec::new();
            if let Some(cur) = st.in_flight.clone() {
                jobs.push(cur);
            }
            jobs.extend(st.jobs.drain(..));
            jobs
        };
        for job in &pending {
            let seq = SPOOL_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            match write_spool_job_unsynced(&spool, seq, job) {
                Ok(()) => self.spool_unsynced.push((seq, job.clone())),
                Err(e) => {
                    eprintln!("save_history: spool on the card refused a job ({e}); into {} instead", self.fallback_spool.display());
                    if let Err(e) = write_spool_job_unsynced(&self.fallback_spool, seq, job) {
                        eprintln!("save_history: spool handoff failed: {e}");
                    }
                }
            }
        }
    }

    /// The one sync of the jobs `flush_to_spool` wrote to the card, if any. When the card answers it with an error, the
    /// same jobs go to the tmpfs spool too, under the same names: a job drained from both is captured once (`capture`
    /// keeps one version per content).
    fn sync_pending_spool(&mut self) {
        let Some(spool) = self.spool_dir.clone() else { return };
        let jobs = std::mem::take(&mut self.spool_unsynced);
        if jobs.is_empty() {
            return;
        }
        if let Err(e) = sync_spool(&spool) {
            eprintln!("save_history: spool sync failed ({e}); the jobs into {} too", self.fallback_spool.display());
            for (seq, job) in &jobs {
                if let Err(e) = write_spool_job_unsynced(&self.fallback_spool, *seq, job) {
                    eprintln!("save_history: spool handoff failed: {e}");
                }
            }
        }
    }
}

impl Drop for HistoryWorker {
    fn drop(&mut self) {
        if self.spool_dir.is_some() {
            {
                let mut st = self.shared.lock();
                st.quit = true;
            }
            self.flush_to_spool();
            self.sync_pending_spool();
            self.shared.changed.notify_all();
            // Detach without joining if anything is still busy (the exiting process terminates it;
            // atomic writes in history never touch active saves).
            drop(self.thread.take());
            return;
        }
        {
            let mut st = self.shared.lock();
            st.quit = true;
        }
        self.shared.changed.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn history_worker_loop(shared: &WorkerShared) {
    let mut st = shared.lock();
    loop {
        if let Some(job) = st.jobs.pop_front() {
            st.in_flight = Some(job.clone());
            drop(st);
            if let Err(e) = capture(
                &job.history_root,
                &job.save_root,
                &job.sram_path,
                &job.sram_bytes,
                job.rtc_path.as_deref(),
                job.rtc_bytes.as_deref(),
                job.reason,
                job.now,
                job.limits,
            ) {
                eprintln!("save_history: capture of {} failed: {e}", job.sram_path.display());
            }
            st = shared.lock();
            st.in_flight = None;
            shared.changed.notify_all();
        } else if st.quit {
            return;
        } else {
            st = shared.changed.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn test_limits() -> Limits {
        Limits {
            max_per_game: 10,
            global_cap_bytes: 64_000_000,
            min_free_bytes: 0,
            periodic_cooldown_secs: PERIODIC_COOLDOWN_SECS,
        }
    }

    /// Another process gets a history's lock as soon as this one's work is done.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_historys_lock_ends_with_the_work() {
        let d = TestDir::new("hist-lock");
        let held = lock_history(&d).unwrap();
        let inherited = held._flock.try_clone().unwrap();
        assert!(!crate::testutil::lock_is_free(&history_lock_path(&d)));
        drop(held);
        assert!(crate::testutil::lock_is_free(&history_lock_path(&d)));
        drop(inherited);
        let _ = fs::remove_file(history_lock_path(&d));
    }

    #[test]
    fn capture_deduplicates_enforces_cooldown_and_always_keeps_before_restore() {
        let d = TestDir::new("hist-dedup");
        let (hist, roms) = (d.join("roms/backup/pocket-ui-history"), d.join("roms"));
        let sram = roms.join("gba/Pokemon.srm");
        let rtc = roms.join("gba/Pokemon.rtc");
        let lim = test_limits();

        let r1 = capture(&hist, &roms, &sram, b"SAVE-V1", Some(&rtc), Some(b"RTC-1"), Reason::BeforeOverwrite, 1000, lim).unwrap();
        assert!(matches!(r1, CaptureOutcome::Saved(_)));

        // Identical bytes -> duplicate, no extra version.
        let dup = capture(&hist, &roms, &sram, b"SAVE-V1", Some(&rtc), Some(b"RTC-1"), Reason::BeforeOverwrite, 1100, lim).unwrap();
        assert_eq!(dup, CaptureOutcome::Duplicate);

        // RTC changed even though SRAM stayed identical -> captured!
        let rtc_changed = capture(&hist, &roms, &sram, b"SAVE-V1", Some(&rtc), Some(b"RTC-2"), Reason::BeforeOverwrite, 1200, lim).unwrap();
        assert!(matches!(rtc_changed, CaptureOutcome::Saved(_)));

        // Periodic within 15 min cooldown -> skipped.
        let cool = capture(&hist, &roms, &sram, b"SAVE-V2", Some(&rtc), Some(b"RTC-2"), Reason::Periodic, 1200 + 60, lim).unwrap();
        assert_eq!(cool, CaptureOutcome::Cooldown);

        // Periodic after 15 min -> saved.
        let per = capture(&hist, &roms, &sram, b"SAVE-V2", Some(&rtc), Some(b"RTC-2"), Reason::Periodic, 1200 + PERIODIC_COOLDOWN_SECS, lim).unwrap();
        assert!(matches!(per, CaptureOutcome::Saved(_)));

        // BeforeRestore bypasses both dedup and cooldown.
        let br = capture(&hist, &roms, &sram, b"SAVE-V2", Some(&rtc), Some(b"RTC-2"), Reason::BeforeRestore, 1200 + PERIODIC_COOLDOWN_SECS + 5, lim).unwrap();
        assert!(matches!(br, CaptureOutcome::Saved(ref e) if e.reason == Reason::BeforeRestore));

        let entries = list_entries(&hist, &roms, &sram);
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].reason, Reason::BeforeRestore);
    }

    #[test]
    fn per_game_and_global_caps_evict_oldest_first_preserving_newest_and_one_per_game() {
        let d = TestDir::new("hist-prune");
        let (hist, roms) = (d.join("roms/backup/pocket-ui-history"), d.join("roms"));
        let g1 = roms.join("gba/Game1.srm");
        let g2 = roms.join("gba/Game2.srm");
        let mut lim = test_limits();
        lim.max_per_game = 3;

        for i in 0..5u64 {
            let data = vec![i as u8 + 1; 1000];
            capture(&hist, &roms, &g1, &data, None, None, Reason::BeforeOverwrite, 1000 + i * 10, lim).unwrap();
        }
        let e1 = list_entries(&hist, &roms, &g1);
        assert_eq!(e1.len(), 3, "capped at max_per_game");
        assert_eq!(e1.iter().map(|e| e.ts).collect::<Vec<_>>(), [1040, 1030, 1020], "oldest evicted first");

        // Now enforce a tight global cap: g1 has 3 entries (3000 B + manifest), g2 adds 1 entry (1000 B).
        // Pass A trims g1's oldest entries while preserving g2's single entry and keeping g1's newest.
        lim.global_cap_bytes = 2500;
        let data2 = vec![99u8; 1000];
        capture(&hist, &roms, &g2, &data2, None, None, Reason::BeforeOverwrite, 2000, lim).unwrap();
        let e1_after = list_entries(&hist, &roms, &g1);
        let e2_after = list_entries(&hist, &roms, &g2);
        assert_eq!(e2_after.len(), 1, "new entry stays");
        assert!(e1_after.len() <= 1, "older game trimmed to fit global cap, got {}", e1_after.len());
    }

    #[test]
    fn fat32_unsafe_names_and_subfolders_stay_safe_and_distinct() {
        let d = TestDir::new("hist-fat32");
        let (hist, roms) = (d.join("roms/backup/pocket-ui-history"), d.join("roms"));
        let a = roms.join("gba/Sub A/Game:1?.srm");
        let b = roms.join("gba/Sub B/Game:1?.srm");
        let dir_a = game_dir(&hist, &roms, &a);
        let dir_b = game_dir(&hist, &roms, &b);
        assert_ne!(dir_a, dir_b, "two subfolders with the same filename get distinct history dirs");
        for comp in dir_a.strip_prefix(&hist).unwrap().components() {
            let s = comp.as_os_str().to_str().unwrap();
            assert!(!s.chars().any(|c| "<>:\"|?*".contains(c)), "FAT32 unsafe char in {s}");
        }
        // Two long saves differing only in case past the 64-byte truncation point (including a
        // 32-bit SHA-256 prefix collision pair) stay distinct with the 128-bit folder hash.
        let prefix = "X".repeat(64);
        let c1 = roms.join(format!("gba/{prefix}AaAaaAaAAaaaaAaaaa.srm"));
        let c2 = roms.join(format!("gba/{prefix}aaaAaAaAaAAaAAaaaa.srm"));
        assert_ne!(game_dir(&hist, &roms, &c1), game_dir(&hist, &roms, &c2));

        // A nested ROM inside a folder named like another game's history dir must NEVER become a
        // subdirectory of that game's history dir, so deleting one never deletes the other.
        let hero = roms.join("gba/Hero.srm");
        let hero_dir = game_dir(&hist, &roms, &hero);
        let hero_leaf = hero_dir.file_name().unwrap().to_string_lossy().into_owned();
        let nested = roms.join(format!("gba/{hero_leaf}/Other.srm"));
        let nested_dir = game_dir(&hist, &roms, &nested);
        assert!(!nested_dir.starts_with(&hero_dir), "nested ROM history must not sit inside another game's dir");
        capture(&hist, &roms, &hero, b"HERO", None, None, Reason::BeforeOverwrite, 1000, test_limits()).unwrap();
        capture(&hist, &roms, &nested, b"OTHER", None, None, Reason::BeforeOverwrite, 1000, test_limits()).unwrap();
        delete_game_history(&hist, &roms, &hero).unwrap();
        assert!(list_entries(&hist, &roms, &hero).is_empty());
        assert_eq!(list_entries(&hist, &roms, &nested).len(), 1, "deleting Hero must keep Other's history");
    }

    #[test]
    fn sync_isolation_refuses_custom_stignore_that_would_sync_backup() {
        let d = TestDir::new("hist-stignore");
        let roms = d.join("roms");
        let hist = roms.join("backup/pocket-ui-history");
        fs::create_dir_all(&roms).unwrap();

        // User-authored .stignore that does NOT exclude /backup!
        fs::write(roms.join(".stignore"), "!**/*.srm\n*\n").unwrap();
        assert!(!check_sync_isolation(&hist, &roms));
        let r = capture(&hist, &roms, &roms.join("gba/Game.srm"), b"DATA", None, None, Reason::BeforeOverwrite, 1000, test_limits()).unwrap();
        assert_eq!(r, CaptureOutcome::Skipped("sync-not-isolated"));

        // User-authored .stignore that only excludes an unrelated subpath of /backup -> refused!
        fs::write(roms.join(".stignore"), "/backup/unrelated\n!**/*.srm\n*\n").unwrap();
        assert!(!check_sync_isolation(&hist, &roms));

        // Missing .stignore in an active Syncthing root (.stfolder present) -> refused if still missing!
        fs::remove_file(roms.join(".stignore")).unwrap();
        fs::create_dir_all(roms.join(".stfolder")).unwrap();
        // On Linux refresh_saves_ignore_in only updates existing managed files; a missing file fails closed.
        assert!(!check_sync_isolation(&hist, &roms));
        fs::remove_dir_all(roms.join(".stfolder")).unwrap();

        // User-authored .stignore that only ignores `**/*.srm` (leaves `.sav` and `.rtc` exposed) -> refused!
        fs::write(roms.join(".stignore"), "**/*.srm\n").unwrap();
        assert!(!check_sync_isolation(&hist, &roms));

        // User-authored .stignore with `(?i)!/backup` before `/backup` -> refused!
        fs::write(roms.join(".stignore"), "(?i)!/backup\n/backup\n").unwrap();
        assert!(!check_sync_isolation(&hist, &roms));

        // User-authored .stignore with whitespace after modifier (`(?i) /backup`) -> Syncthing
        // keeps the space as part of the pattern, so it does NOT exclude `/backup` -> refused!
        fs::write(roms.join(".stignore"), "(?i) /backup\n").unwrap();
        assert!(!check_sync_isolation(&hist, &roms));
        fs::write(roms.join(".stignore"), "(?d) /backup\n").unwrap();
        assert!(!check_sync_isolation(&hist, &roms));
        // Syncthing directives (`#include`, `#escape=-`, etc.) fail closed even when placed AFTER `/backup`.
        fs::write(roms.join(".stignore"), "#escape=-\n/backup/pocket-ui-history\n").unwrap();
        assert!(!check_sync_isolation(&hist, &roms));
        fs::write(roms.join(".stignore"), "#include extra\n/backup\n").unwrap();
        assert!(!check_sync_isolation(&hist, &roms));
        fs::write(roms.join(".stignore"), "/backup\n#include extra\n").unwrap();
        assert!(!check_sync_isolation(&hist, &roms));
        fs::write(roms.join(".stignore"), "/backup\n#escape=-\n").unwrap();
        assert!(!check_sync_isolation(&hist, &roms));
        // Duplicate prefix modifiers (`(?i)(?i)/backup`) and deletable (`(?d)`) rules are refused:
        // `(?d)` lets Syncthing delete ignored history files if a peer deletes a parent folder.
        fs::write(roms.join(".stignore"), "(?i)(?i)/backup\n").unwrap();
        assert!(!check_sync_isolation(&hist, &roms));
        fs::write(roms.join(".stignore"), "(?d)(?d)/backup\n").unwrap();
        assert!(!check_sync_isolation(&hist, &roms));
        fs::write(roms.join(".stignore"), "(?d)/backup\n").unwrap();
        assert!(!check_sync_isolation(&hist, &roms));
        fs::write(roms.join(".stignore"), "(?i)(?d)/backup\n").unwrap();
        assert!(!check_sync_isolation(&hist, &roms));
        fs::write(roms.join(".stignore"), "(?i)/backup\n").unwrap();
        assert!(check_sync_isolation(&hist, &roms));

        // User-authored .stignore that excludes /backup -> allowed.
        fs::write(roms.join(".stignore"), "/backup\n!**/*.srm\n*\n").unwrap();
        assert!(check_sync_isolation(&hist, &roms));
        let r = capture(&hist, &roms, &roms.join("gba/Game.srm"), b"DATA", None, None, Reason::BeforeOverwrite, 1000, test_limits()).unwrap();
        assert!(matches!(r, CaptureOutcome::Saved(_)));

        // Ancestor Syncthing root above save_root (e.g. `/storage/.stfolder`) without an exclusion
        // in `/storage/.stignore` -> refused!
        let parent_root = roms.parent().unwrap();
        fs::create_dir_all(parent_root.join(".stfolder")).unwrap();
        assert!(!check_sync_isolation(&hist, &roms));
        // Double trailing slash `/roms/backup//` does NOT exclude `roms/backup` in Syncthing -> refused!
        fs::write(parent_root.join(".stignore"), "/roms/backup//\n").unwrap();
        assert!(!check_sync_isolation(&hist, &roms));
        // Deletable `(?d)/roms/backup` permits Syncthing to delete history when a peer deletes `roms` -> refused!
        fs::write(parent_root.join(".stignore"), "(?d)/roms/backup\n").unwrap();
        assert!(!check_sync_isolation(&hist, &roms));
        // Once the ancestor `.stignore` excludes `/roms/backup` -> allowed!
        fs::write(parent_root.join(".stignore"), "/roms/backup\n").unwrap();
        assert!(check_sync_isolation(&hist, &roms));

        // Configured Syncthing folder with custom `markerName` (no `.stfolder` and no `.stignore`) -> refused!
        fs::remove_dir_all(parent_root.join(".stfolder")).unwrap();
        fs::remove_file(parent_root.join(".stignore")).unwrap();
        assert!(!check_sync_isolation_with_roots(&hist, &roms, &[parent_root.to_path_buf()]));
        fs::write(parent_root.join(".stignore"), "/roms/backup\n").unwrap();
        assert!(check_sync_isolation_with_roots(&hist, &roms, &[parent_root.to_path_buf()]));

        // Brick-style bind-mount on FAT32: `/storage/roms` is bind-mounted from `/mnt/SDCARD/Roms`,
        // while a Syncthing share is configured on `/mnt/SDCARD`, `/mnt`, or the FAT32 case variant
        // `/mnt/SDCARD/roms` — even when an unrelated mount line contains invalid UTF-8 bytes.
        let bd = TestDir::new("hist-stignore-bind");
        let sdcard = bd.join("mnt/SDCARD");
        let sdcard_roms = sdcard.join("Roms");
        fs::create_dir_all(&sdcard_roms).unwrap();
        let bind_roms = bd.join("storage/roms");
        fs::create_dir_all(&bind_roms).unwrap();
        let bind_hist = bind_roms.join("backup/pocket-ui-history");
        let mut fake_mountinfo_bytes = Vec::new();
        fake_mountinfo_bytes.extend_from_slice(b"20 1 8:1 / /mnt/bad\xffmount rw - ext4 /dev/sda1 rw\n");
        fake_mountinfo_bytes.extend_from_slice(
            format!(
                "21 1 179:1 / {} rw,sync - vfat /dev/mmcblk1p1 rw\n22 1 179:1 /Roms {} rw,sync - vfat /dev/mmcblk1p1 rw\n",
                sdcard.display(),
                bind_roms.display(),
            )
            .as_bytes(),
        );
        let fake_mounts = parse_mountinfo(&fake_mountinfo_bytes).unwrap();
        assert!(!check_sync_isolation_with_mounts(&bind_hist, &bind_roms, &[sdcard.clone()], &fake_mounts));
        fs::write(sdcard.join(".stignore"), "/Roms/backup\n").unwrap();
        assert!(check_sync_isolation_with_mounts(&bind_hist, &bind_roms, &[sdcard.clone()], &fake_mounts));

        // FAT32 case variant share `/mnt/SDCARD/roms` (lowercase) with custom markerName (no `.stfolder`):
        // must still be detected as overlapping `/storage/roms/backup/pocket-ui-history`!
        let lower_roms = sdcard.join("roms");
        assert!(!check_sync_isolation_with_mounts(&bind_hist, &bind_roms, &[lower_roms.clone()], &fake_mounts));
        fs::write(sdcard_roms.join(".stignore"), "/backup\n").unwrap();
        assert!(check_sync_isolation_with_mounts(&bind_hist, &bind_roms, &[lower_roms.clone()], &fake_mounts));

        // Existing `Backup` directory on FAT32: Syncthing matches `.stignore` case-sensitively on
        // Linux, so a user-authored `/backup` does NOT exclude `Backup` and must be refused, while
        // `(?i)/backup` (including pocket-ui's auto-refreshed `.stignore`) IS accepted!
        fs::create_dir_all(sdcard_roms.join("Backup")).unwrap();
        assert!(!check_sync_isolation_with_mounts(&bind_hist, &bind_roms, &[lower_roms.clone()], &fake_mounts));
        assert!(!check_sync_isolation_with_mounts(&bind_hist, &bind_roms, &[sdcard.clone()], &fake_mounts));
        fs::write(sdcard.join(".stignore"), "(?i)/roms/backup\n").unwrap();
        // Still refused while `sdcard_roms/.stignore` only has case-sensitive `/backup`!
        assert!(!check_sync_isolation_with_mounts(&bind_hist, &bind_roms, &[lower_roms.clone()], &fake_mounts));
        // Old pocket-ui-managed `.stignore` (with `/backup`) auto-refreshes to `(?i)/backup` -> allowed!
        fs::write(sdcard_roms.join(".stignore"), "// Written by pocket-ui\n/backup\n!**/*.srm\n*\n").unwrap();
        assert!(check_sync_isolation_with_mounts(&bind_hist, &bind_roms, &[lower_roms.clone()], &fake_mounts));
        assert!(fs::read_to_string(sdcard_roms.join(".stignore")).unwrap().contains("(?i)/backup"));
        // User-authored `(?i)/backup` -> allowed!
        fs::write(sdcard_roms.join(".stignore"), "(?i)/backup\n").unwrap();
        assert!(check_sync_isolation_with_mounts(&bind_hist, &bind_roms, &[lower_roms], &fake_mounts));
        assert!(check_sync_isolation_with_mounts(&bind_hist, &bind_roms, &[sdcard.clone()], &fake_mounts));

        // Even with empty configured_roots, a `.stfolder` on `/mnt/SDCARD` without `.stignore` is caught via mountinfo.
        fs::remove_file(sdcard.join(".stignore")).unwrap();
        fs::create_dir_all(sdcard.join(".stfolder")).unwrap();
        assert!(!check_sync_isolation_with_mounts(&bind_hist, &bind_roms, &[], &fake_mounts));
        fs::write(sdcard.join(".stignore"), "(?i)/Roms/backup\n").unwrap();
        assert!(check_sync_isolation_with_mounts(&bind_hist, &bind_roms, &[], &fake_mounts));
        // Even a Syncthing share on `/mnt` (parent above the `/mnt/SDCARD` mountpoint) is caught!
        let mnt_parent = bd.join("mnt");
        assert!(!check_sync_isolation_with_mounts(&bind_hist, &bind_roms, &[mnt_parent.clone()], &fake_mounts));
        // With `Backup` present on a `vfat` mount (which may use `check=s` case-sensitive mode),
        // `/SDCARD/Roms/Backup` alone is refused unless `backup` is also excluded (`(?i)...`)!
        fs::write(mnt_parent.join(".stignore"), "/SDCARD/Roms/Backup\n").unwrap();
        assert!(!check_sync_isolation_with_mounts(&bind_hist, &bind_roms, &[mnt_parent.clone()], &fake_mounts));
        fs::write(mnt_parent.join(".stignore"), "(?i)/SDCARD/Roms/backup\n").unwrap();
        assert!(check_sync_isolation_with_mounts(&bind_hist, &bind_roms, &[mnt_parent], &fake_mounts));

        // Nested bind-mount BELOW `history_root` (e.g. a Syncthing share's `/shared/inbox`
        // bind-mounted onto `pocket-ui-history/saves`) must fail closed even when `history_root`
        // itself is excluded!
        let nested_mi = format!(
            "21 1 179:1 / {} rw,sync - vfat /dev/mmcblk1p1 rw\n22 1 179:1 /Roms {} rw,sync - vfat /dev/mmcblk1p1 rw\n23 1 8:3 /inbox {} rw - ext4 /dev/sdc1 rw\n",
            sdcard.display(),
            bind_roms.display(),
            bind_hist.join("saves").display(),
        );
        let nested_mounts = parse_mountinfo(nested_mi.as_bytes()).unwrap();
        assert!(!check_sync_isolation_with_mounts(&bind_hist, &bind_roms, &[], &nested_mounts));

        // Case-sensitive `ntfs3` (default without `nocase`) and `vfat` with `check=s`: when `Backup`
        // exists on disk, `/Backup` alone fails because capture could create a separate `backup`
        // directory that Syncthing would not ignore; `(?i)/backup` covers both -> accepted.
        let nd = TestDir::new("hist-stignore-ntfs3");
        let ntfs_roms = nd.join("roms");
        fs::create_dir_all(ntfs_roms.join("Backup")).unwrap();
        let ntfs_hist = ntfs_roms.join("backup/pocket-ui-history");
        fs::write(ntfs_roms.join(".stignore"), "/Backup\n!**/*.srm\n*\n").unwrap();
        let ntfs_default_mi = format!("30 1 8:2 / {} rw - ntfs3 /dev/sdb1 rw,relatime\n", nd.display());
        let ntfs_default_mounts = parse_mountinfo(ntfs_default_mi.as_bytes()).unwrap();
        assert!(!check_sync_isolation_with_mounts(&ntfs_hist, &ntfs_roms, &[], &ntfs_default_mounts));
        let vfat_strict_mi = format!("31 1 8:2 / {} rw - vfat /dev/sdb1 rw,check=s\n", nd.display());
        let vfat_strict_mounts = parse_mountinfo(vfat_strict_mi.as_bytes()).unwrap();
        assert!(!check_sync_isolation_with_mounts(&ntfs_hist, &ntfs_roms, &[], &vfat_strict_mounts));
        fs::write(ntfs_roms.join(".stignore"), "(?i)/backup\n!**/*.srm\n*\n").unwrap();
        assert!(check_sync_isolation_with_mounts(&ntfs_hist, &ntfs_roms, &[], &ntfs_default_mounts));
        assert!(check_sync_isolation_with_mounts(&ntfs_hist, &ntfs_roms, &[], &vfat_strict_mounts));

        // Truncated or malformed `/proc/self/mountinfo` (including truncated `dev` like `8:`,
        // truncated lines, or missing trailing newline) must fail closed.
        let truncated_line = b"21 1 179:1 / /mnt/SDCARD rw,sync - vfat /dev/mmcblk1p1 rw\n22 1 179:1 /Roms\n";
        assert!(parse_mountinfo(truncated_line).is_err());
        let bad_dev = b"21 1 8: / /mnt/SDCARD rw,sync - vfat /dev/mmcblk1p1 rw\n";
        assert!(parse_mountinfo(bad_dev).is_err());
        let bad_dev2 = b"21 1 :1 / /mnt/SDCARD rw,sync - vfat /dev/mmcblk1p1 rw\n";
        assert!(parse_mountinfo(bad_dev2).is_err());
        let missing_newline = b"21 1 179:1 / /mnt/SDCARD rw,sync - vfat /dev/mmcblk1p1 rw";
        assert!(parse_mountinfo(missing_newline).is_err());
        assert!(parse_mountinfo(b"").is_err());

        // Real Linux hosts (Docker/systemd namespaces) include `nsfs` entries whose `root` field is
        // `net:[inode]` rather than a `/`-rooted path; `parse_mountinfo` must accept them cleanly.
        let nsfs_mi = b"21 1 179:1 / /mnt/SDCARD rw,sync - vfat /dev/mmcblk1p1 rw\n\
                        442 28 0:4 net:[4026532526] /run/docker/netns/7c36ed6a9a80 rw shared:377 - nsfs nsfs rw\n";
        let nsfs_mounts = parse_mountinfo(nsfs_mi).unwrap();
        assert_eq!(nsfs_mounts.len(), 2);
        assert_eq!(nsfs_mounts[1].mount_point, PathBuf::from("/run/docker/netns/7c36ed6a9a80"));
    }

    #[test]
    fn restore_backs_up_current_first_parks_both_nds_cores_and_never_deletes_states() {
        let d = TestDir::new("hist-restore-nds");
        let (hist, roms, states) = (d.join("roms/backup/pocket-ui-history"), d.join("roms"), d.join("roms/savestates"));
        let sram = roms.join("nds/Mario.sav");
        fs::create_dir_all(sram.parent().unwrap()).unwrap();
        fs::write(&sram, b"CURRENT-SAVE").unwrap();

        // Active auto-states in BOTH NDS core namespaces (melonDS + DSperate), including coexisting .auto and .taken!
        let melon_base = states.join("nds/Mario");
        let dsperate_base = crate::ds::state_base(&melon_base, "dsperate");
        fs::create_dir_all(melon_base.parent().unwrap()).unwrap();
        fs::create_dir_all(dsperate_base.parent().unwrap()).unwrap();
        let melon_auto = crate::slots::auto_path(&melon_base);
        let melon_taken = crate::slots::taken_auto_path(&melon_auto);
        let dsperate_auto = crate::slots::auto_path(&dsperate_base);
        fs::write(&melon_auto, b"MELON-AUTO").unwrap();
        fs::write(&melon_taken, b"MELON-TAKEN").unwrap();
        fs::write(&dsperate_auto, b"DSPERATE-AUTO").unwrap();

        let lim = test_limits();
        let CaptureOutcome::Saved(old) = capture(&hist, &roms, &sram, b"OLD-GOOD-SAVE", None, None, Reason::BeforeOverwrite, 1000, lim).unwrap() else {
            panic!("expected saved");
        };

        let res = restore_battery(&hist, &roms, &states, "nds", "Mario", &sram, None, &old.id, 2000, lim).unwrap();
        assert!(res.before_id.is_some(), "current save was backed up as BeforeRestore");
        assert_eq!(res.parked_auto, 3, "both melonDS (.auto + .taken) and DSperate auto-states parked uniquely");
        assert_eq!(fs::read(&sram).unwrap(), b"OLD-GOOD-SAVE");

        // Neither auto-state was deleted; all three were parked to unique `.parked-*` files that survive `slots::auto_written`.
        assert!(!melon_auto.exists());
        assert!(!melon_taken.exists());
        assert!(!dsperate_auto.exists());
        crate::slots::auto_written(&melon_auto);
        crate::slots::auto_written(&dsperate_auto);
        let melon_parked: Vec<Vec<u8>> = fs::read_dir(melon_base.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".parked-"))
            .map(|e| fs::read(e.path()).unwrap())
            .collect();
        assert!(melon_parked.contains(&b"MELON-AUTO".to_vec()));
        assert!(melon_parked.contains(&b"MELON-TAKEN".to_vec()));
        let dsperate_parked: Vec<Vec<u8>> = fs::read_dir(dsperate_base.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".parked-"))
            .map(|e| fs::read(e.path()).unwrap())
            .collect();
        assert!(dsperate_parked.contains(&b"DSPERATE-AUTO".to_vec()));
        assert!(!hist.join(RESTORE_TX).exists(), "journal cleaned up");

        // BeforeRestore entry holds CURRENT-SAVE and can be restored right back (undo!).
        let entries = list_entries(&hist, &roms, &sram);
        let before = entries.iter().find(|e| e.id == *res.before_id.as_ref().unwrap()).unwrap();
        assert_eq!(before.reason, Reason::BeforeRestore);
        let undo = restore_battery(&hist, &roms, &states, "nds", "Mario", &sram, None, &before.id, 3000, lim).unwrap();
        assert!(undo.before_id.is_some());
        assert_eq!(fs::read(&sram).unwrap(), b"CURRENT-SAVE");

        // Long ROM stem (230 ASCII bytes -> `.pstate.auto.z.png` is 248 bytes, where naive
        // `.parked-<ts>-0` would exceed the 255-byte NAME_MAX limit): staging and parking must both
        // stay within 255 bytes and complete without leaving a stuck journal.
        let long_stem = "L".repeat(230);
        let long_sram = roms.join(format!("gba/{long_stem}.srm"));
        fs::create_dir_all(long_sram.parent().unwrap()).unwrap();
        fs::create_dir_all(states.join("gba")).unwrap();
        fs::write(&long_sram, b"LONG-OLD").unwrap();
        let CaptureOutcome::Saved(e_long) =
            capture(&hist, &roms, &long_sram, b"LONG-OLD", None, None, Reason::BeforeOverwrite, 4000, lim).unwrap()
        else {
            panic!();
        };
        fs::write(&long_sram, b"LONG-NEW").unwrap();
        let long_auto = crate::slots::auto_path(&states.join(format!("gba/{long_stem}")));
        let long_png = PathBuf::from(format!("{}.png", long_auto.display()));
        fs::write(&long_auto, b"LONG-AUTO").unwrap();
        fs::write(&long_png, b"LONG-PNG").unwrap();
        let long_res = restore_battery(&hist, &roms, &states, "gba", &long_stem, &long_sram, None, &e_long.id, 4010, lim).unwrap();
        assert_eq!(long_res.parked_auto, 2);
        assert_eq!(fs::read(&long_sram).unwrap(), b"LONG-OLD");
        assert!(!long_auto.exists() && !long_png.exists());
        assert!(!hist.join(RESTORE_TX).exists());

        // Symlinked savestate directory must be rejected BEFORE writing a restore journal so it
        // can never leave a stuck journal blocking future launches.
        #[cfg(unix)]
        {
            let real_dir = d.join("real-states-snes");
            fs::create_dir_all(&real_dir).unwrap();
            let linked_snes = states.join("snes");
            std::os::unix::fs::symlink(&real_dir, &linked_snes).unwrap();
            let snes_sram = roms.join("snes/Chrono.srm");
            fs::create_dir_all(snes_sram.parent().unwrap()).unwrap();
            fs::write(&snes_sram, b"SNES-OLD").unwrap();
            let CaptureOutcome::Saved(e_snes) =
                capture(&hist, &roms, &snes_sram, b"SNES-OLD", None, None, Reason::BeforeOverwrite, 5000, lim).unwrap()
            else {
                panic!();
            };
            fs::write(&snes_sram, b"SNES-NEW").unwrap();
            let snes_auto = crate::slots::auto_path(&linked_snes.join("Chrono"));
            fs::write(&snes_auto, b"SNES-AUTO").unwrap();
            let err = restore_battery(&hist, &roms, &states, "snes", "Chrono", &snes_sram, None, &e_snes.id, 5010, lim);
            assert!(matches!(err, Err(RestoreError::Io(_))));
            assert!(!hist.join(RESTORE_TX).exists(), "symlinked state dir must fail before writing journal");
            assert_eq!(fs::read(&snes_sram).unwrap(), b"SNES-NEW");

            // Symlinked auto-state file itself must ALSO be rejected before writing a journal
            // (never skipped so an old auto-state cannot stay active after restore).
            let gb_sram = roms.join("gb/Tetris.srm");
            fs::create_dir_all(gb_sram.parent().unwrap()).unwrap();
            fs::create_dir_all(states.join("gb")).unwrap();
            fs::write(&gb_sram, b"GB-OLD").unwrap();
            let CaptureOutcome::Saved(e_gb) =
                capture(&hist, &roms, &gb_sram, b"GB-OLD", None, None, Reason::BeforeOverwrite, 5100, lim).unwrap()
            else {
                panic!();
            };
            fs::write(&gb_sram, b"GB-NEW").unwrap();
            let real_state = d.join("real-gb-auto");
            fs::write(&real_state, b"GB-AUTO").unwrap();
            let linked_auto = crate::slots::auto_path(&states.join("gb/Tetris"));
            std::os::unix::fs::symlink(&real_state, &linked_auto).unwrap();
            let err = restore_battery(&hist, &roms, &states, "gb", "Tetris", &gb_sram, None, &e_gb.id, 5110, lim);
            assert!(matches!(err, Err(RestoreError::Io(_))));
            assert!(!hist.join(RESTORE_TX).exists(), "symlinked auto-state must fail before writing journal");
            assert_eq!(fs::read(&gb_sram).unwrap(), b"GB-NEW");

            // At max_per_game cap, selecting the oldest entry and aborting before commit must NOT
            // evict that oldest entry during the BeforeRestore backup step.
            let tight = Limits { max_per_game: 2, min_free_bytes: 0, ..Default::default() };
            let cap_sram = roms.join("gb/Cap.srm");
            fs::write(&cap_sram, b"CAP-V1").unwrap();
            let CaptureOutcome::Saved(oldest) =
                capture(&hist, &roms, &cap_sram, b"CAP-V1", None, None, Reason::BeforeOverwrite, 5200, tight).unwrap()
            else {
                panic!();
            };
            let _ = capture(&hist, &roms, &cap_sram, b"CAP-V2", None, None, Reason::BeforeOverwrite, 5210, tight).unwrap();
            fs::write(&cap_sram, b"CAP-CUR").unwrap();
            let cap_auto = crate::slots::auto_path(&states.join("gb/Cap"));
            std::os::unix::fs::symlink(&real_state, &cap_auto).unwrap();
            let err = restore_battery(&hist, &roms, &states, "gb", "Cap", &cap_sram, None, &oldest.id, 5220, tight);
            assert!(matches!(err, Err(RestoreError::Io(_))));
            let err2 = restore_battery(&hist, &roms, &states, "gb", "Cap", &cap_sram, None, &oldest.id, 5225, tight);
            assert!(matches!(err2, Err(RestoreError::Io(_))));
            let remaining = list_entries(&hist, &roms, &cap_sram);
            assert_eq!(remaining.len(), 2, "aborted restores must not accumulate BeforeRestore copies");
            assert!(
                remaining.iter().any(|e| e.id == oldest.id),
                "aborted restore must not evict the selected oldest entry"
            );
        }
    }

    #[test]
    fn restore_cleans_stale_active_rtc_after_backing_it_up_and_blocks_rtc_conflicts() {
        let d = TestDir::new("hist-rtc-consistency");
        let (hist, roms, states) = (d.join("roms/backup/pocket-ui-history"), d.join("roms"), d.join("roms/savestates"));
        let sram = roms.join("gba/Emerald.srm");
        let rtc = roms.join("gba/Emerald.rtc");
        fs::create_dir_all(sram.parent().unwrap()).unwrap();
        fs::write(&sram, b"NEW-SRAM").unwrap();
        fs::write(&rtc, b"NEW-RTC").unwrap();
        let lim = test_limits();

        // Historical entry WITHOUT RTC.
        let CaptureOutcome::Saved(old_no_rtc) = capture(&hist, &roms, &sram, b"OLD-NO-RTC", None, None, Reason::BeforeOverwrite, 1000, lim).unwrap() else {
            panic!();
        };

        // Open conflict on RTC blocks restore.
        let rtc_conflict = roms.join("gba/Emerald.sync-conflict-20261129-120000-ABCDEF1.rtc");
        fs::write(&rtc_conflict, b"PEER-RTC").unwrap();
        assert_eq!(
            restore_battery(&hist, &roms, &states, "gba", "Emerald", &sram, Some(&rtc), &old_no_rtc.id, 2000, lim),
            Err(RestoreError::OpenConflict)
        );
        fs::remove_file(&rtc_conflict).unwrap();

        // Restore clears stale active RTC to 0 bytes (ignored by libretro, pushed forward by Pocket Sync)
        // AFTER backing up the real RTC in BeforeRestore.
        let res = restore_battery(&hist, &roms, &states, "gba", "Emerald", &sram, Some(&rtc), &old_no_rtc.id, 2000, lim).unwrap();
        assert_eq!(fs::read(&sram).unwrap(), b"OLD-NO-RTC");
        assert_eq!(fs::read(&rtc).unwrap(), b"", "stale newer RTC cleared to 0 bytes so SRAM/RTC match and Pocket Sync pushes forward");

        // Undo via BeforeRestore restores BOTH NEW-SRAM and NEW-RTC!
        let before_id = res.before_id.unwrap();
        restore_battery(&hist, &roms, &states, "gba", "Emerald", &sram, Some(&rtc), &before_id, 3000, lim).unwrap();
        assert_eq!(fs::read(&sram).unwrap(), b"NEW-SRAM");
        assert_eq!(fs::read(&rtc).unwrap(), b"NEW-RTC");

        // Even when NO local `.rtc` exists right now, restoring a no-RTC entry still writes a
        // 0-byte `.rtc` so Pocket Sync books a version vector instead of pulling a peer's old RTC.
        fs::remove_file(&rtc).unwrap();
        restore_battery(&hist, &roms, &states, "gba", "Emerald", &sram, Some(&rtc), &old_no_rtc.id, 3100, lim).unwrap();
        assert_eq!(fs::read(&sram).unwrap(), b"OLD-NO-RTC");
        assert_eq!(fs::read(&rtc).unwrap(), b"", "0-byte .rtc written even when absent locally");

        // Twin games sharing a file stem (and therefore auto-states on ROCKNIX or central battery
        // saves on dArkOS/Brick): `has_shared_stem_twin` detects exact twins, FAT32 case twins
        // (`Emerald`/`emerald`), and exFAT Unicode upcase collisions (`σ`/`ς` → `Σ`) so restore
        // refuses cleanly with `RestoreError::SharedName` without touching either game's files.
        let rom_a = roms.join("gba/A/Emerald.gba");
        let rom_b = roms.join("gba/B/emerald.gba");
        let rom_other = roms.join("gba/B/Sapphire.gba");
        assert!(has_shared_stem_twin(&rom_a, [rom_a.as_path(), rom_b.as_path()].into_iter(), std::iter::empty(), |_| true, true));
        assert!(!has_shared_stem_twin(&rom_a, [rom_a.as_path(), rom_b.as_path()].into_iter(), std::iter::empty(), |_| true, false));
        assert!(!has_shared_stem_twin(&rom_a, [rom_a.as_path(), rom_other.as_path()].into_iter(), std::iter::empty(), |_| true, true));

        let sigma_a = roms.join("gba/A/σ.gba");
        let sigma_b = roms.join("gba/B/ς.gba");
        assert!(has_shared_stem_twin(&sigma_a, [sigma_a.as_path(), sigma_b.as_path()].into_iter(), std::iter::empty(), |_| true, true));
        assert!(!has_shared_stem_twin(&sigma_a, [sigma_a.as_path(), sigma_b.as_path()].into_iter(), std::iter::empty(), |_| true, false));

        let nds_a = roms.join("nds/A/Mario.nds");
        let nds_b = roms.join("nds/B/Mario.nds");
        assert!(has_shared_stem_twin(&nds_a, [nds_a.as_path(), nds_b.as_path()].into_iter(), std::iter::empty(), |_| true, false));

        // Hidden twin inside an alternative ROM source folder for the same system (e.g. `Game Boy Advance (GBA)`).
        let alt_gba_dir = roms.join("Game Boy Advance (GBA)");
        fs::create_dir_all(&alt_gba_dir).unwrap();
        let hidden_alt = alt_gba_dir.join("Emerald.gba");
        fs::write(&hidden_alt, b"ROM").unwrap();
        let gba_sources = [roms.join("gba"), alt_gba_dir];
        assert!(has_shared_stem_twin(
            &roms.join("gba/Emerald.gba"),
            std::iter::empty(),
            [hidden_alt.as_path()].into_iter(),
            |p| gba_sources.iter().any(|dir| p.starts_with(dir)),
            false,
        ));

        // Paths outside `save_root` (such as a removable ArkOS card at `/storage/games-external`
        // or `/storage/games-internal/roms` when `/storage/roms` is a TF2 card) must NEVER collide
        // with primary history, capture into it, list it, or delete it.
        let arkos_sram = d.join("games-external/gba/Pokemon Emerald.srm");
        assert!(!is_under_save_root(&roms, &arkos_sram));
        assert!(!is_under_save_root(&roms, &roms.join("../games-external/gba/Pokemon Emerald.srm")));
        assert!(is_under_save_root(&roms, &sram));
        assert_eq!(
            capture(&hist, &roms, &arkos_sram, b"ARKOS-CARD", None, None, Reason::BeforeOverwrite, 3200, lim).unwrap(),
            CaptureOutcome::Skipped("outside-save-root")
        );
        assert!(list_entries(&hist, &roms, &arkos_sram).is_empty());
        assert!(game_files_for_delete(&hist, &roms, &arkos_sram).is_empty());
        assert_eq!(delete_game_history(&hist, &roms, &arkos_sram).unwrap(), 0);
        assert!(!list_entries(&hist, &roms, &sram).is_empty(), "primary history stays untouched");

        // A nested mount strictly below `save_root` (e.g. a second card mounted at `/storage/roms/gba`
        // or FAT32 case variant `/storage/roms/GBA`) crosses the volume boundary and is rejected.
        let sub_mounts = vec![
            MountEntry { dev: b"8:1".to_vec(), root: PathBuf::from("/"), mount_point: roms.clone(), maybe_case_insensitive: true },
            MountEntry { dev: b"8:2".to_vec(), root: PathBuf::from("/"), mount_point: roms.join("GBA"), maybe_case_insensitive: true },
        ];
        assert!(!is_under_save_root_with_mounts(&roms, &roms.join("gba/Emerald.srm"), &sub_mounts));
        assert!(is_under_save_root_with_mounts(&roms, &roms.join("snes/Chrono.srm"), &sub_mounts));

        // Symlinked ROM folders (`Alias -> A`): `same_dir_following_links` detects shared saves,
        // while `same_dir_identity` (used for history dir validation) keeps rejecting symlinks.
        #[cfg(unix)]
        {
            let real_dir = roms.join("gba/RealA");
            let alias_dir = roms.join("gba/AliasA");
            fs::create_dir_all(&real_dir).unwrap();
            std::os::unix::fs::symlink(&real_dir, &alias_dir).unwrap();
            assert!(same_dir_following_links(&real_dir, &alias_dir));
            assert!(!same_dir_identity(&real_dir, &alias_dir));
            assert!(!is_under_save_root(&roms, &alias_dir.join("Game.srm")));
        }

        let gdir = game_dir(&hist, &roms, &sram);
        // Tampered manifest that points `stored` at `index.json` (or mismatches `id`) must fail
        // closed in `read_manifest_strict` so retention/deletion can NEVER delete `index.json`!
        let mut tampered = read_manifest_strict(&gdir).unwrap().unwrap();
        tampered.entries[0].stored = MANIFEST.to_string();
        fs::write(gdir.join(MANIFEST), serde_json::to_vec(&tampered).unwrap()).unwrap();
        assert!(read_manifest_strict(&gdir).is_err());
        assert!(capture(&hist, &roms, &sram, b"ANOTHER-2", None, None, Reason::BeforeOverwrite, 3500, lim).is_err());
        assert!(gdir.join(MANIFEST).is_file(), "index.json must never be deleted via tampered stored field");

        // Corrupt index.json fails closed on capture and NEVER wipes existing payload files!
        let payload_count_before = fs::read_dir(&gdir).unwrap().flatten().count();
        fs::write(gdir.join(MANIFEST), b"{corrupt").unwrap();
        assert!(capture(&hist, &roms, &sram, b"ANOTHER", None, None, Reason::BeforeOverwrite, 4000, lim).is_err());
        assert_eq!(
            fs::read_dir(&gdir).unwrap().flatten().count(),
            payload_count_before,
            "corrupt index.json must never trigger orphan-sweep deletion of existing payloads"
        );
    }

    #[test]
    fn restore_refuses_open_conflict_and_damaged_entry_without_changing_active_save() {
        let d = TestDir::new("hist-restore-guards");
        let (hist, roms, states) = (d.join("roms/backup/pocket-ui-history"), d.join("roms"), d.join("roms/savestates"));
        let sram = roms.join("gba/Zelda.srm");
        fs::create_dir_all(sram.parent().unwrap()).unwrap();
        fs::write(&sram, b"ACTIVE").unwrap();
        let lim = test_limits();

        let CaptureOutcome::Saved(old) = capture(&hist, &roms, &sram, b"OLDER", None, None, Reason::BeforeOverwrite, 1000, lim).unwrap() else {
            panic!();
        };

        // Open sync conflict blocks restore (including case-variant copies on FAT32/exFAT).
        let conflict = roms.join("gba/Zelda.sync-conflict-20261129-120000-ABCDEF1.srm");
        fs::write(&conflict, b"PEER").unwrap();
        assert_eq!(restore_battery(&hist, &roms, &states, "gba", "Zelda", &sram, None, &old.id, 2000, lim), Err(RestoreError::OpenConflict));
        assert_eq!(fs::read(&sram).unwrap(), b"ACTIVE");
        fs::remove_file(&conflict).unwrap();

        let ci_conflict = roms.join("gba/ZELDA.SYNC-CONFLICT-20261129-120000-ABCDEF1.SRM");
        fs::write(&ci_conflict, b"PEER-CI").unwrap();
        assert!(has_open_conflict_with_case(sram.parent().unwrap(), "Zelda.srm", true));
        assert!(!has_open_conflict_with_case(sram.parent().unwrap(), "Zelda.srm", false));
        fs::remove_file(&ci_conflict).unwrap();

        // Tampered history file is rejected via checksum before touching active save.
        let stored = game_dir(&hist, &roms, &sram).join(&old.stored);
        fs::write(&stored, b"CORRUPT").unwrap();
        assert!(matches!(
            restore_battery(&hist, &roms, &states, "gba", "Zelda", &sram, None, &old.id, 2000, lim),
            Err(RestoreError::Damaged(_))
        ));
        assert_eq!(fs::read(&sram).unwrap(), b"ACTIVE");
    }

    #[test]
    fn interrupted_restore_journal_recovers_idempotently() {
        let d = TestDir::new("hist-tx-recover");
        let (hist, roms, states) = (d.join("roms/backup/pocket-ui-history"), d.join("roms"), d.join("roms/savestates"));
        fs::create_dir_all(&hist).unwrap();
        fs::create_dir_all(roms.join("gba")).unwrap();
        fs::create_dir_all(states.join("gba")).unwrap();

        let dest = roms.join("gba/Game.srm");
        fs::write(&dest, b"OLD-ACTIVE").unwrap();
        let staged = stage_temp_file(&dest, b"RESTORED-BYTES").unwrap();
        let auto = crate::slots::auto_path(&states.join("gba/Game"));
        fs::write(&auto, b"AUTO").unwrap();
        let parked = unique_parked_path(&auto, 5000, &[]).unwrap();

        let tx = RestoreTx {
            version: 2,
            now: 5000,
            sram: FileMove { from: staged.clone(), to: dest.clone() },
            sram_sha256: sha256_bytes(b"RESTORED-BYTES"),
            rtc: None,
            rtc_sha256: None,
            rtc_remove: None,
            park_auto: vec![FileMove { from: auto.clone(), to: parked.clone() }],
            bases: Vec::new(),
        };
        crate::fsutil::write_atomic(&hist.join(RESTORE_TX), &serde_json::to_vec(&tx).unwrap()).unwrap();

        // External writers (such as the Web Companion) must be refused while a journal is pending.
        assert!(guard_external_save_write(&hist, |e| e, |_| Ok::<(), String>(())).is_err());

        // Simulate startup recovery where `before_finalize` (saving Pocket Sync's versions.json)
        // fails: the journal MUST stay on disk so the next boot replays and runs `before_finalize`.
        assert!(recover_pending_restore_with_hook(&hist, &roms, &states, || Err("disk busy".into())).is_err());
        assert!(hist.join(RESTORE_TX).is_file(), "journal must stay on disk if before_finalize fails");
        assert_eq!(fs::read(&dest).unwrap(), b"RESTORED-BYTES");

        // Second recovery replays idempotently, invokes `before_finalize`, and then removes the journal.
        let mut finalized = false;
        assert_eq!(
            recover_pending_restore_with_hook(&hist, &roms, &states, || {
                assert!(hist.join(RESTORE_TX).is_file(), "journal must still exist during before_finalize");
                finalized = true;
                Ok(())
            }),
            Ok(true)
        );
        assert!(finalized);
        assert!(!hist.join(RESTORE_TX).exists());
        assert!(!staged.exists());
        assert_eq!(fs::read(&dest).unwrap(), b"RESTORED-BYTES");
        assert!(!auto.exists());
        assert_eq!(fs::read(&parked).unwrap(), b"AUTO");
        // External writers are allowed once the journal is cleared (and missing roots stay absent).
        assert_eq!(guard_external_save_write(&hist, |e| e, |_| Ok::<(), String>(())), Ok(()));
        let absent = d.join("roms/backup/never-created");
        assert_eq!(guard_external_save_write(&absent, |e| e, |_| Ok::<(), String>(())), Ok(()));
        assert!(!absent.exists());
        // Second call is a no-op.
        assert_eq!(recover_pending_restore(&hist, &roms, &states), Ok(false));

        // Corrupt journal fails closed and is NOT deleted.
        fs::write(hist.join(RESTORE_TX), b"{not-json").unwrap();
        assert!(recover_pending_restore(&hist, &roms, &states).is_err());
        assert!(hist.join(RESTORE_TX).exists(), "corrupt journal must stay on disk");

        // Out-of-root journal path is rejected and leaves target untouched.
        let outside = d.join("outside.txt");
        let outside_tmp = d.join("outside.tmp");
        fs::write(&outside, b"UNTOUCHED").unwrap();
        fs::write(&outside_tmp, b"EVIL").unwrap();
        let bad_tx = RestoreTx {
            version: 2,
            now: 6000,
            sram: FileMove { from: outside_tmp, to: outside.clone() },
            sram_sha256: sha256_bytes(b"EVIL"),
            rtc: None,
            rtc_sha256: None,
            rtc_remove: None,
            park_auto: Vec::new(),
            bases: Vec::new(),
        };
        crate::fsutil::write_atomic(&hist.join(RESTORE_TX), &serde_json::to_vec(&bad_tx).unwrap()).unwrap();
        assert!(recover_pending_restore(&hist, &roms, &states).is_err());
        assert_eq!(fs::read(&outside).unwrap(), b"UNTOUCHED");
    }

    #[test]
    fn failed_journal_dir_sync_blocks_launch_and_external_writes_until_synced() {
        let d = TestDir::new("hist-unsynced-rm");
        let (hist, roms, states) = (d.join("roms/backup/pocket-ui-history"), d.join("roms"), d.join("roms/savestates"));
        let sram = roms.join("gba/Game.srm");
        fs::create_dir_all(sram.parent().unwrap()).unwrap();
        fs::write(&sram, b"CURRENT").unwrap();
        let lim = test_limits();

        let CaptureOutcome::Saved(old) = capture(&hist, &roms, &sram, b"OLDER", None, None, Reason::BeforeOverwrite, 1000, lim).unwrap() else {
            panic!();
        };

        // Fail `sync_parent(&tx_path)` right after `remove_file(&tx_path)` succeeds in VFS.
        let err = restore_battery_with_hook(&hist, &roms, &states, "gba", "Game", &sram, None, &old.id, 2000, lim, || {
            FAIL_NEXT_SYNC_DIR.with(|f| f.set(true));
            Ok(())
        })
        .unwrap_err();
        assert!(matches!(err, RestoreError::PartialCommit(_)), "{err:?}");
        assert!(!hist.join(RESTORE_TX).exists(), "journal was unlinked in VFS before dir sync failed");

        // Until `history_root` is durably synced, pending check, pre-launch recovery, external
        // writes, and new restores must NOT treat the transaction as finalized.
        assert!(matches!(pending_restore_paths(&hist), Ok(Some(_))));

        FAIL_NEXT_SYNC_DIR.with(|f| f.set(true));
        assert!(recover_pending_restore(&hist, &roms, &states).is_err(), "launch gate must stay blocked while dir sync fails");

        FAIL_NEXT_SYNC_DIR.with(|f| f.set(true));
        assert!(guard_external_save_write(&hist, |e| e, |_| Ok::<(), String>(())).is_err(), "external writes must stay blocked");

        let err2 = restore_battery_with_hook(&hist, &roms, &states, "gba", "Game", &sram, None, &old.id, 3000, lim, || Ok(())).unwrap_err();
        assert!(matches!(err2, RestoreError::PartialCommit(_)), "new restore must wait for prior journal sync: {err2:?}");

        // Once the directory fsync succeeds, recovery finalizes cleanly and unblocks launches.
        assert_eq!(recover_pending_restore(&hist, &roms, &states), Ok(true));
        assert_eq!(pending_restore_paths(&hist), Ok(None));
        assert_eq!(guard_external_save_write(&hist, |e| e, |_| Ok::<(), String>(())), Ok(()));

        // Simulate a fresh process restart: the first check must fsync `history_root` once before
        // returning `Ok(None)`, failing closed if that fsync fails.
        startup_synced_roots().lock().unwrap().remove(&normalize_root_key(&hist));
        FAIL_NEXT_SYNC_DIR.with(|f| f.set(true));
        assert!(pending_restore_paths(&hist).is_err(), "startup dir sync failure must fail closed");
        FAIL_NEXT_SYNC_DIR.with(|f| f.set(true));
        assert!(recover_pending_restore(&hist, &roms, &states).is_err(), "startup recovery dir sync failure must fail closed");
        assert_eq!(pending_restore_paths(&hist), Ok(None));
        assert_eq!(recover_pending_restore(&hist, &roms, &states), Ok(false));
    }

    #[test]
    fn failed_before_restore_backup_aborts_without_modifying_active_save() {
        let d = TestDir::new("hist-fail-br");
        let (hist, roms, states) = (d.join("roms/backup/pocket-ui-history"), d.join("roms"), d.join("roms/savestates"));
        let sram = roms.join("gba/Game.srm");
        fs::create_dir_all(sram.parent().unwrap()).unwrap();
        fs::write(&sram, b"CURRENT").unwrap();
        let lim = test_limits();

        let CaptureOutcome::Saved(old) = capture(&hist, &roms, &sram, b"OLDER", None, None, Reason::BeforeOverwrite, 1000, lim).unwrap() else {
            panic!();
        };
        // Inject failure on the next atomic write (BeforeRestore).
        crate::fsutil::fail_next_write();
        let err = restore_battery(&hist, &roms, &states, "gba", "Game", &sram, None, &old.id, 2000, lim).unwrap_err();
        assert!(matches!(err, RestoreError::BackupFailed(_)), "{err:?}");
        assert_eq!(fs::read(&sram).unwrap(), b"CURRENT", "active save untouched when BeforeRestore fails");
    }

    #[test]
    fn history_worker_never_coalesces_pre_session_snapshot() {
        let d = TestDir::new("hist-worker");
        let (hist, roms) = (d.join("roms/backup/pocket-ui-history"), d.join("roms"));
        let sram = roms.join("gba/RPG.srm");
        let w = HistoryWorker::start();
        w.submit(CaptureJob {
            history_root: hist.clone(),
            save_root: roms.clone(),
            sram_path: sram.clone(),
            sram_bytes: b"PRE-SESSION".to_vec(),
            rtc_path: None,
            rtc_bytes: None,
            reason: Reason::BeforeOverwrite,
            now: 1000,
            limits: test_limits(),
        });
        w.submit(CaptureJob {
            history_root: hist.clone(),
            save_root: roms.clone(),
            sram_path: sram.clone(),
            sram_bytes: b"LATER-PERIODIC".to_vec(),
            rtc_path: None,
            rtc_bytes: None,
            reason: Reason::Periodic,
            now: 1000 + PERIODIC_COOLDOWN_SECS + 10,
            limits: test_limits(),
        });
        w.wait();
        let entries = list_entries(&hist, &roms, &sram);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].reason, Reason::BeforeOverwrite);
        assert_eq!(entries[0].reason, Reason::Periodic);
    }

    #[test]
    fn delete_game_history_removes_only_that_games_folder() {
        let d = TestDir::new("hist-delete");
        let (hist, roms) = (d.join("roms/backup/pocket-ui-history"), d.join("roms"));
        let g1 = roms.join("gba/One.srm");
        let g2 = roms.join("gba/Two.srm");
        let lim = test_limits();
        capture(&hist, &roms, &g1, b"ONE", None, None, Reason::BeforeOverwrite, 1000, lim).unwrap();
        capture(&hist, &roms, &g2, b"TWO", None, None, Reason::BeforeOverwrite, 1000, lim).unwrap();
        assert!(!game_files_for_delete(&hist, &roms, &g1).is_empty());
        let freed = delete_game_history(&hist, &roms, &g1).unwrap();
        assert!(freed > 0);
        assert!(list_entries(&hist, &roms, &g1).is_empty());
        assert_eq!(list_entries(&hist, &roms, &g2).len(), 1, "other game's history stays");

        // Foreign files in a directory with NO `index.json`, OR on a nested bind-mount under
        // `history_root`, must NEVER be deleted by `delete_game_history`!
        let g3 = roms.join("gba/Mounted.srm");
        let g3_dir = game_dir(&hist, &roms, &g3);
        fs::create_dir_all(&g3_dir).unwrap();
        let foreign = g3_dir.join("important.doc");
        fs::write(&foreign, b"KEEP-ME").unwrap();
        assert_eq!(delete_game_history(&hist, &roms, &g3).unwrap(), 0);
        assert!(foreign.exists(), "foreign file without index.json must stay untouched");

        let mounted_mi = format!(
            "21 1 8:1 / {} rw - ext4 /dev/sda1 rw\n22 1 8:2 /foreign {} rw - ext4 /dev/sdb1 rw\n",
            d.display(),
            g3_dir.display(),
        );
        let mounted_entries = parse_mountinfo(mounted_mi.as_bytes()).unwrap();
        assert!(delete_game_history_with_mounts(&hist, &roms, &g3, &mounted_entries).is_err());
        assert!(foreign.exists(), "foreign file on nested bind-mount must stay untouched");

        // Subsequent capture + orphan sweep + global cap eviction must ALSO leave foreign files
        // (`important.doc`, `notes.tmp`, `notes.0-0.tmp`, `0001-0.srm`) untouched AND never let a
        // huge foreign file evict real history entries, while sweeping genuine orphan payloads
        // (`999-0.srm`) and stale history temp files (`index.json.1234-0.tmp`).
        let foreign_tmp = g3_dir.join("notes.tmp");
        let foreign_pid_tmp = g3_dir.join("notes.0-0.tmp");
        let foreign_leading_zero = g3_dir.join("0001-0.srm");
        let big_foreign = g3_dir.join("big-foreign.bin");
        let orphan_payload = g3_dir.join("999-0.srm");
        let stale_hist_tmp = g3_dir.join("index.json.1234-0.tmp");
        fs::write(&foreign_tmp, b"FOREIGN-TMP").unwrap();
        fs::write(&foreign_pid_tmp, b"FOREIGN-PID-TMP").unwrap();
        fs::write(&foreign_leading_zero, b"FOREIGN-LEADING-ZERO").unwrap();
        fs::write(&big_foreign, vec![0xAB; 64 * 1024]).unwrap();
        fs::write(&orphan_payload, b"ORPHAN-PAYLOAD").unwrap();
        fs::write(&stale_hist_tmp, b"STALE-HIST-TMP").unwrap();
        // Global cap is 16 KB (far smaller than the 64 KB foreign file, but larger than the real history):
        // g2's existing history entry must NOT be evicted because foreign bytes are excluded from the cap!
        let cap_under_foreign = Limits { global_cap_bytes: 16 * 1024, ..lim };
        capture(&hist, &roms, &g3, b"MOUNTED-SAVE", None, None, Reason::BeforeOverwrite, 2000, cap_under_foreign).unwrap();
        assert!(foreign.exists(), "foreign file must survive capture and global cap sweep");
        assert!(foreign_tmp.exists(), "foreign .tmp file must survive reap_tmp");
        assert!(foreign_pid_tmp.exists(), "foreign <name>.0-0.tmp file must survive reap_tmp");
        assert!(foreign_leading_zero.exists(), "foreign 0001-0.srm with leading zero must survive orphan sweep");
        assert!(big_foreign.exists(), "big foreign file must stay untouched");
        assert!(!orphan_payload.exists(), "genuine orphan history payload is swept");
        assert!(!stale_hist_tmp.exists(), "stale history temp file is reaped");
        assert_eq!(list_entries(&hist, &roms, &g2).len(), 1, "big foreign file must NOT evict g2's history");

        // Manual copy of a game folder under `saves/` (distinct directory identity from its
        // manifest key) must NEVER have unreferenced `1000-0.srm` files swept even when the global
        // cap IS exceeded and triggers global sweep + eviction!
        let manual_copy = hist.join("saves/gba/manual-copy");
        fs::create_dir_all(&manual_copy).unwrap();
        let g2_dir = game_dir(&hist, &roms, &g2);
        assert!(same_dir_identity(&g2_dir, &g2_dir));
        assert!(!same_dir_identity(&manual_copy, &g2_dir));
        fs::copy(g2_dir.join(MANIFEST), manual_copy.join(MANIFEST)).unwrap();
        let manual_save = manual_copy.join("1000-0.srm");
        fs::write(&manual_save, b"MANUAL-COPY-SAVE").unwrap();
        let over_cap = Limits { global_cap_bytes: 16, ..lim };
        capture(&hist, &roms, &g3, b"MOUNTED-SAVE-2", None, None, Reason::BeforeOverwrite, 3000, over_cap).unwrap();
        assert!(manual_save.exists(), "manual copy subfolder under saves/ must never be swept even over global cap");
        assert!(list_entries(&hist, &roms, &g2).is_empty(), "global cap eviction did run on real history");
        assert_eq!(list_entries(&hist, &roms, &g3).len(), 1, "newest captured entry kept despite over-cap");

        // Eviction accounts for manifest JSON shrinkage: when freeing one 100-byte entry + its
        // ~200-byte JSON entry already brings total under `global_cap_bytes`, a second older entry
        // must NOT be evicted unnecessarily!
        let ed = TestDir::new("hist-evict-json");
        let (ehist, eroms) = (ed.join("roms/backup/pocket-ui-history"), ed.join("roms"));
        let eg = eroms.join("gba/Shrink.srm");
        let ebig = Limits { global_cap_bytes: 1024 * 1024, ..lim };
        capture(&ehist, &eroms, &eg, &[1u8; 100], None, None, Reason::BeforeOverwrite, 1000, ebig).unwrap();
        capture(&ehist, &eroms, &eg, &[2u8; 100], None, None, Reason::BeforeOverwrite, 2000, ebig).unwrap();
        let size_with_two = total_bytes(&ehist.join("saves"));
        // Set cap so adding a 3rd 100-byte entry exceeds cap by ~150 bytes (more than 100-byte
        // payload alone, but less than 100-byte payload + JSON entry): exactly 1 entry is evicted,
        // leaving 2 entries (not 1!).
        let exact_cap = Limits { global_cap_bytes: size_with_two + 150, ..lim };
        capture(&ehist, &eroms, &eg, &[3u8; 100], None, None, Reason::BeforeOverwrite, 3000, exact_cap).unwrap();
        assert_eq!(list_entries(&ehist, &eroms, &eg).len(), 2, "manifest shrinkage must stop eviction after 1 entry");
    }

    #[test]
    fn worker_with_spool_hands_off_without_blocking_and_drain_deduplicates() {
        let d = TestDir::new("hist-spool");
        let (hist, roms, spool) = (d.join("roms/backup/pocket-ui-history"), d.join("roms"), d.join("spool"));
        // Both lock files and the default spool directory must honor `std::env::temp_dir()`
        // (`TMPDIR`, required on Android where `/tmp` is not writable).
        assert_eq!(history_lock_path(&hist).parent(), Some(std::env::temp_dir().as_path()));
        assert_eq!(default_spool_dir().parent(), Some(std::env::temp_dir().as_path()));
        let sram = roms.join("gba/Metroid.srm");
        let rtc = roms.join("gba/Metroid.rtc");
        let job = CaptureJob {
            history_root: hist.clone(),
            save_root: roms.clone(),
            sram_path: sram.clone(),
            sram_bytes: b"METROID-V1".to_vec(),
            rtc_path: Some(rtc.clone()),
            rtc_bytes: Some(b"RTC-V1".to_vec()),
            reason: Reason::BeforeOverwrite,
            now: 1234,
            limits: test_limits(),
        };
        // Simulate a direct spool handoff (as happens on fast exit) and drain twice:
        // first drain captures SRAM+RTC, second identical spool deduplicates cleanly.
        write_spool_job(&spool, 0, &job).unwrap();
        assert_eq!(drain_spool(&spool), 1);
        assert_eq!(list_entries(&hist, &roms, &sram).len(), 1);
        assert!(list_entries(&hist, &roms, &sram)[0].rtc_stored.is_some());

        write_spool_job(&spool, 1, &job).unwrap();
        assert_eq!(drain_spool(&spool), 1);
        assert_eq!(list_entries(&hist, &roms, &sram).len(), 1, "duplicate spooled capture is deduped");

        // HistoryWorker with spool drops cleanly without blocking and leaves valid state after drain.
        let job2 = CaptureJob { sram_bytes: b"METROID-V2".to_vec(), now: 2000, ..job };
        let w = HistoryWorker::start_with_spool(Some(spool.clone()));
        w.submit(job2);
        drop(w);
        let _ = drain_spool(&spool);
        // Either the background worker finished before exit or drain_spool completed it.
        // Wait briefly in case the detached worker thread is still finishing in this test process.
        for _ in 0..20 {
            if list_entries(&hist, &roms, &sram).len() == 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
            let _ = drain_spool(&spool);
        }
        assert_eq!(list_entries(&hist, &roms, &sram).len(), 2);
    }

    /// pocket-core's exit hands a pending capture (the save from before the session) to a spool on the card, beside the
    /// older saves, written whole; pocket-ui's drain finds it there, and still finds one an older version left in /tmp.
    /// Before, the spool was in /tmp (RAM) and unsynced, so a power cut before the drain lost it; the
    /// spool test passed its own folder and never asked where pocket-core puts it.
    #[test]
    fn the_exit_spool_is_on_the_card_beside_the_history_and_drained_from_there() {
        let d = TestDir::new("hist-spool-card");
        let (hist, roms) = (d.join("roms/backup/pocket-ui-history"), d.join("roms"));
        let spool = spool_dir(&hist);
        assert!(spool.starts_with(&hist), "{spool:?}");
        let sram = roms.join("gba/Zelda.srm");
        let job = CaptureJob {
            history_root: hist.clone(),
            save_root: roms.clone(),
            sram_path: sram.clone(),
            sram_bytes: b"ZELDA-V1".to_vec(),
            rtc_path: None,
            rtc_bytes: None,
            reason: Reason::BeforeOverwrite,
            now: 1234,
            limits: test_limits(),
        };
        // A worker whose thread hasn't got to the job: it is still queued, as at a quick exit while the card is slow.
        let shared = Arc::new(WorkerShared { state: Mutex::new(WorkerState::default()), changed: Condvar::new() });
        shared.lock().jobs.push_back(job);
        let mut w = HistoryWorker { shared, thread: None, spool_dir: Some(spool.clone()), fallback_spool: d.join("tmpfs"), spool_unsynced: Vec::new() };
        w.flush_to_spool();
        let names: Vec<String> = fs::read_dir(&spool).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
        assert_eq!(names.len(), 1, "{names:?}");
        assert!(names[0].ends_with(".spool") && !names[0].starts_with('.'), "whole, under its own name: {names:?}");
        drop(w);
        assert_eq!(drain_spool(&spool), 1);
        assert_eq!(list_entries(&hist, &roms, &sram).len(), 1);
        assert_eq!(fs::read_dir(&spool).unwrap().count(), 0, "drained");
        // The history's own listings don't see the spool folder.
        assert_eq!(list_entries(&hist, &roms, &sram).len(), 1);
        assert!(spool_dirs().contains(&default_spool_dir()), "the older /tmp spool is still drained");
        assert!(spool_dirs().contains(&spool_dir(&default_root())));
    }

    /// Quit stays quick: every pending job of an exit is written first and the card is synced once, in `Drop` (after Fast
    /// Switch's hand-over), not once per job before it. A spool on the card that refuses a job (full, read-only) sends it to
    /// the tmpfs spool instead of dropping it (review on the first fix: the job was lost).
    #[test]
    fn the_exit_spools_every_job_with_one_sync_and_falls_back_to_tmpfs() {
        let d = TestDir::new("hist-spool-once");
        let (hist, roms) = (d.join("roms/backup/pocket-ui-history"), d.join("roms"));
        let job = |name: &str, now: u64| CaptureJob {
            history_root: hist.clone(),
            save_root: roms.clone(),
            sram_path: roms.join(format!("gba/{name}.srm")),
            sram_bytes: name.as_bytes().to_vec(),
            rtc_path: None,
            rtc_bytes: None,
            reason: Reason::BeforeOverwrite,
            now,
            limits: test_limits(),
        };
        let worker = |spool: &Path, jobs: Vec<CaptureJob>| {
            let shared = Arc::new(WorkerShared { state: Mutex::new(WorkerState::default()), changed: Condvar::new() });
            shared.lock().jobs.extend(jobs);
            HistoryWorker { shared, thread: None, spool_dir: Some(spool.to_path_buf()), fallback_spool: d.join("tmpfs"), spool_unsynced: Vec::new() }
        };
        let count = |dir: &Path| fs::read_dir(dir).map_or(0, |r| r.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".spool")).count());

        let spool = spool_dir(&hist);
        SPOOL_SYNCS.set(0);
        let mut w = worker(&spool, vec![job("A", 1000), job("B", 1000), job("C", 1000)]);
        w.flush_to_spool();
        assert_eq!(SPOOL_SYNCS.get(), 0, "nothing synced before the hand-over");
        assert_eq!(count(&spool), 3, "three jobs of the same second, three files");
        drop(w);
        assert_eq!(SPOOL_SYNCS.get(), 1, "one sync for the exit");

        let full = d.join("full-card/.spool");
        crate::fsutil::card_refuses(&full, libc::ENOSPC);
        let mut w = worker(&full, vec![job("D", 2000), job("E", 2000)]);
        w.flush_to_spool();
        drop(w);
        crate::fsutil::card_works_again(&full);
        assert_eq!(count(&full), 0);
        assert_eq!(count(&d.join("tmpfs")), 2, "both jobs kept in the tmpfs spool");
        assert_eq!(drain_spool(&d.join("tmpfs")), 2);

        // The card took the jobs but its sync failed (EIO): they go to the tmpfs spool too, and draining both spools
        // captures each job once.
        let shaky = spool_dir(&d.join("shaky"));
        let tmpfs = d.join("tmpfs");
        let mut w = worker(&shaky, vec![job("F", 3000), job("G", 3000)]);
        w.flush_to_spool();
        SPOOL_SYNC_FAILS.set(true);
        drop(w);
        SPOOL_SYNC_FAILS.set(false);
        assert_eq!((count(&shaky), count(&tmpfs)), (2, 2), "in both spools");
        assert_eq!(drain_spool(&shaky) + drain_spool(&tmpfs), 4);
        for name in ["F", "G"] {
            assert_eq!(list_entries(&hist, &roms, &roms.join(format!("gba/{name}.srm"))).len(), 1, "{name} captured once");
        }
    }

    /// One game with two jobs at the exit (the save from before the session and a later one) and a failed sync of the card's
    /// spool: both spools hold both jobs, and draining them leaves two versions, not three. Before, `capture` only compared
    /// with the newest version, so the second drain added the earlier job again (save safety 0.9, small items); the test
    /// above had one job per game.
    #[test]
    fn a_game_with_two_spooled_jobs_and_a_failed_sync_is_captured_once_each() {
        let d = TestDir::new("hist-spool-twice");
        let (hist, roms) = (d.join("roms/backup/pocket-ui-history"), d.join("roms"));
        let sram = roms.join("gba/Zelda.srm");
        let job = |bytes: &[u8], reason: Reason, now: u64| CaptureJob {
            history_root: hist.clone(),
            save_root: roms.clone(),
            sram_path: sram.clone(),
            sram_bytes: bytes.to_vec(),
            rtc_path: None,
            rtc_bytes: None,
            reason,
            now,
            limits: test_limits(),
        };
        let (spool, tmpfs) = (spool_dir(&hist), d.join("tmpfs"));
        let shared = Arc::new(WorkerShared { state: Mutex::new(WorkerState::default()), changed: Condvar::new() });
        shared.lock().jobs.extend([job(b"BEFORE", Reason::BeforeOverwrite, 3000), job(b"PLAYED", Reason::Periodic, 3000 + PERIODIC_COOLDOWN_SECS)]);
        let mut w = HistoryWorker { shared, thread: None, spool_dir: Some(spool.clone()), fallback_spool: tmpfs.clone(), spool_unsynced: Vec::new() };
        w.flush_to_spool();
        SPOOL_SYNC_FAILS.set(true);
        drop(w);
        SPOOL_SYNC_FAILS.set(false);
        assert_eq!(drain_spool(&spool) + drain_spool(&tmpfs), 4);
        let got: Vec<u64> = list_entries(&hist, &roms, &sram).iter().map(|e| e.ts).collect();
        assert_eq!(got, [3000 + PERIODIC_COOLDOWN_SECS, 3000], "each job once");
        // A job kept for retry after its entry was written (its file couldn't be removed) is not added again either.
        write_spool_job(&spool, 99, &job(b"BEFORE", Reason::BeforeOverwrite, 3000)).unwrap();
        assert_eq!(drain_spool(&spool), 1);
        assert_eq!(list_entries(&hist, &roms, &sram).len(), 2);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn history_folder_is_never_scanned_by_library_storage_pocket_sync_or_web() {
        let d = TestDir::new("hist-isolation-all");
        let storage: &Path = &d;
        let roms = storage.join("roms");
        let saves = storage.join("saves");
        let hist_roms = roms.join("backup/pocket-ui-history");
        let hist_saves = saves.join("backup/pocket-ui-history");
        fs::create_dir_all(roms.join("gba")).unwrap();
        fs::create_dir_all(saves.join("gba")).unwrap();

        let rom = roms.join("gba/Zelda.gba");
        let active_sram_roms = roms.join("gba/Zelda.srm");
        let active_sram_saves = saves.join("gba/Zelda.srm");
        fs::write(&rom, b"GBA-ROM").unwrap();
        fs::write(&active_sram_roms, b"ACTIVE-ROMS-SAVE").unwrap();
        fs::write(&active_sram_saves, b"ACTIVE-SAVES-SAVE").unwrap();

        // Write 10 history versions under BOTH layouts (ROCKNIX roms/backup and dArkOS/Brick saves/backup).
        let lim = test_limits();
        for i in 0..10u64 {
            let payload = vec![i as u8 + 10; 256];
            capture(&hist_roms, &roms, &active_sram_roms, &payload, None, None, Reason::BeforeOverwrite, 1000 + i * 60, lim).unwrap();
            capture(&hist_saves, &saves, &active_sram_saves, &payload, None, None, Reason::BeforeOverwrite, 1000 + i * 60, lim).unwrap();
        }
        // Compact index.json stays small (< 3 KB for 10 versions).
        let idx_size = fs::metadata(game_dir(&hist_roms, &roms, &active_sram_roms).join(MANIFEST)).unwrap().len();
        assert!(idx_size < 3072, "index.json should stay compact, got {idx_size} bytes");

        // 1. Library scan: `backup` is never reported as a stray folder or system.
        let catalog = vec![crate::library::SysInfo {
            id: "gba".into(),
            name: "Game Boy Advance".into(),
            folder: "roms/gba".into(),
            path: roms.join("gba"),
            extensions: vec!["gba".into()],
        }];
        let strays = crate::library::stray_folders(&roms, &catalog);
        assert!(strays.iter().all(|s| !s.name.eq_ignore_ascii_case("backup")), "backup must not be a stray folder: {strays:?}");

        // 2. Storage page: counted ONLY in `Usage::save_history`, never in `Backups`, `Games`, or `Saves`.
        let roots = crate::storage::Roots {
            roms: roms.clone(),
            data: d.join("data"),
            backups: roms.join("backup/pocket-ui"),
            history: hist_roms.clone(),
        };
        let sys_dirs = vec![crate::storage::SystemDir { name: "GBA".into(), path: roms.join("gba") }];
        let usage = crate::storage::measure(&roots, &sys_dirs);
        assert!(usage.save_history > 0);
        assert_eq!(usage.bytes(crate::storage::Kind::Backups), 0, "history must not count as manual backups");

        // 3. backup_saves::on_card: never includes history files.
        let (backup_items, _) = crate::backup_saves::on_card(storage);
        assert!(backup_items.iter().all(|i| !i.path.contains("pocket-ui-history")), "backup_saves leaked history: {backup_items:?}");

        // 4. Pocket Sync: neither beside-ROMs nor separate-saves layout scans history.
        let mut crcs = crate::pocket_sync::CrcCache::default();
        let synced_beside = crate::pocket_sync::scan(&crate::pocket_sync::Layout::beside(roms.clone()), &mut crcs);
        assert_eq!(synced_beside.len(), 1);
        assert_eq!(synced_beside[0].rel, "gba/Zelda.srm");
        let synced_saves = crate::pocket_sync::scan(&crate::pocket_sync::Layout::saves_root(roms.clone(), saves.clone()), &mut crcs);
        assert_eq!(synced_saves.len(), 1);
        assert_eq!(synced_saves[0].rel, "gba/Zelda.srm");

        // 5. Web Companion file list: neither ROCKNIX nor Brick/dArkOS (`saves: Some`) lists history.
        let web_rocknix = crate::web::files::Roots::under(&roms);
        let listed_rocknix = crate::web::saves::card_files(&web_rocknix, true);
        assert!(listed_rocknix.iter().all(|(rel, p, _, _)| !rel.contains("pocket-ui-history") && !p.to_string_lossy().contains("pocket-ui-history")));

        let mut web_brick = crate::web::files::Roots::under(&roms);
        web_brick.saves = Some(saves.clone());
        let listed_brick = crate::web::saves::card_files(&web_brick, true);
        assert!(
            listed_brick.iter().all(|(rel, p, _, _)| !rel.contains("pocket-ui-history") && !p.to_string_lossy().contains("pocket-ui-history")),
            "web companion leaked Brick/dArkOS history: {listed_brick:?}"
        );

        // 6. Capitalized `Backup/` (FAT32 pre-existing folder casing) is equally isolated across
        // Library, Storage, backup_saves, Pocket Sync, and Web Companion!
        fs::rename(roms.join("backup"), roms.join("Backup")).unwrap();
        fs::rename(saves.join("backup"), saves.join("Backup")).unwrap();
        assert!(crate::library::stray_folders(&roms, &catalog).iter().all(|s| !s.name.eq_ignore_ascii_case("backup")));
        let usage_ci = crate::storage::measure(&roots, &sys_dirs);
        assert_eq!(usage_ci.save_history, usage.save_history);
        assert_eq!(usage_ci.bytes(crate::storage::Kind::Saves), usage.bytes(crate::storage::Kind::Saves));
        assert_eq!(usage_ci.bytes(crate::storage::Kind::Backups), 0);
        let (backup_items_ci, _) = crate::backup_saves::on_card(storage);
        assert!(backup_items_ci.iter().all(|i| !i.path.contains("pocket-ui-history")), "backup_saves leaked Backup/: {backup_items_ci:?}");
        let synced_ci = crate::pocket_sync::scan(&crate::pocket_sync::Layout::beside(roms.clone()), &mut crcs);
        assert_eq!(synced_ci.len(), 1);
        let synced_saves_ci = crate::pocket_sync::scan(&crate::pocket_sync::Layout::saves_root(roms.clone(), saves.clone()), &mut crcs);
        assert_eq!(synced_saves_ci.len(), 1);
        let listed_ci = crate::web::saves::card_files(&web_brick, true);
        assert!(
            listed_ci.iter().all(|(rel, p, _, _)| !rel.contains("pocket-ui-history") && !p.to_string_lossy().contains("pocket-ui-history")),
            "web companion leaked Backup/ history: {listed_ci:?}"
        );
    }

    /// Putting an older save back parks the Continue and nothing else of the game's moments; while the game runs it changes
    /// nothing at all.
    #[test]
    fn the_history_only_parks() {
        let d = TestDir::new("hist-parks");
        let (hist, roms, states) = (d.join("roms/backup/pocket-ui-history"), d.join("roms"), d.join("roms/savestates"));
        let sram = roms.join("gba/Zelda.srm");
        let base = states.join("gba/Zelda");
        for dir in [sram.parent().unwrap(), base.parent().unwrap()] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(&sram, b"NOW").unwrap();
        let packed = |text: &str| crate::state_file::pack(text.as_bytes()).unwrap();
        let auto = crate::slots::auto_path(&base);
        fs::write(&auto, packed("the Continue")).unwrap();
        fs::write(crate::slots::prev_path(&auto), packed("Previous quit")).unwrap();
        fs::write(crate::slots::state_path(&base, 0), b"slot one").unwrap();
        fs::write(base.with_file_name("Zelda.pstate.auto.z.kept"), packed("kept")).unwrap();
        let all = || -> std::collections::BTreeMap<String, Vec<u8>> {
            fs::read_dir(base.parent().unwrap()).unwrap().flatten().filter(|e| e.path().is_file()).map(|e| (e.file_name().to_string_lossy().into_owned(), fs::read(e.path()).unwrap())).collect()
        };
        let before = all();
        let CaptureOutcome::Saved(old) = capture(&hist, &roms, &sram, b"OLD", None, None, Reason::BeforeOverwrite, 1000, test_limits()).unwrap() else { panic!("not saved") };
        let back = || restore_battery(&hist, &roms, &states, "gba", "Zelda", &sram, None, &old.id, 2000, test_limits());

        let playing = outside::lock(&outside::data_dir(), &base).unwrap().unwrap();
        assert!(back().is_err(), "the game runs");
        assert!(all() == before && fs::read(&sram).unwrap() == b"NOW" && !hist.join(RESTORE_TX).exists());
        drop(playing);

        assert_eq!(back().unwrap().parked_auto, 1);
        assert_eq!(fs::read(&sram).unwrap(), b"OLD");
        let after = all();
        let parked: Vec<&String> = after.keys().filter(|n| n.contains(".parked-")).collect();
        assert_eq!(parked.len(), 1, "{:?}", after.keys());
        assert!(after[parked[0]] == packed("the Continue") && !auto.exists());
        for (name, bytes) in before.iter().filter(|(n, _)| base.with_file_name(n) != auto) {
            assert!(after.get(name) == Some(bytes), "{name} was touched");
        }
    }


    /// A restore a power cut ended goes on under the game's lock, also when there was no Continue to put aside.
    #[test]
    fn a_replayed_restore_waits_for_the_games_lock() {
        let d = TestDir::new("hist-tx-lock");
        let (hist, roms, states) = (d.join("roms/backup/pocket-ui-history"), d.join("roms"), d.join("roms/savestates"));
        for dir in [&hist, &roms.join("gba"), &states.join("gba")] {
            fs::create_dir_all(dir).unwrap();
        }
        let dest = roms.join("gba/Game.srm");
        for bases in [Vec::new(), vec![states.join("gba/Game")]] {
            fs::write(&dest, b"OLD-ACTIVE").unwrap();
            let staged = stage_temp_file(&dest, b"RESTORED-BYTES").unwrap();
            let tx = RestoreTx {
                version: 2,
                now: 5000,
                sram: FileMove { from: staged, to: dest.clone() },
                sram_sha256: sha256_bytes(b"RESTORED-BYTES"),
                rtc: None,
                rtc_sha256: None,
                rtc_remove: None,
                park_auto: Vec::new(),
                bases,
            };
            crate::fsutil::write_atomic(&hist.join(RESTORE_TX), &serde_json::to_vec(&tx).unwrap()).unwrap();
            crate::moments::tests::locks::waits("save history", &outside::data_dir(), &states.join("gba/Game"), &[&roms], &mut || recover_pending_restore(&hist, &roms, &states).is_ok());
            assert_eq!(fs::read(&dest).unwrap(), b"RESTORED-BYTES");
        }
    }
}
