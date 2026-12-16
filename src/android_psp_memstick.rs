//! Android player PSP memory stick bridge (`PSP/PLUGINS`, `PSP/TEXTURES`, `PSP/SAVEDATA`).
//!
//! Android's embedded PPSSPP core runs with an app-private save directory (`data/saves/<key>/`),
//! while players who also use standalone PPSSPP keep plugins (`PSP/PLUGINS`), HD texture packs
//! (`PSP/TEXTURES`), and in-game saves (`PSP/SAVEDATA`) beside their PSP ROMs on shared storage.
//!
//! This module bridges both locations without relying on symlinks (which Android FUSE/sdcardfs
//! often reject) and without mixing incompatible save states (`PSP/PPSSPP_STATE`):
//!
//! - Every directory walk, read, staging copy, atomic publish, and cleanup is anchored on open
//!   `DirFd` handles (`openat(..., O_NOFOLLOW | O_DIRECTORY)`) from the verified root into
//!   `PSP/{PLUGINS,TEXTURES,SAVEDATA}`, preventing symlink redirection at any path component.
//! - `PSP/PLUGINS` and `PSP/TEXTURES` are mirrored one-way from external storage into
//!   `<saves>/PSP/{PLUGINS,TEXTURES}` with fixed-buffer streaming copies, size + modification-time
//!   comparison, atomic replacement, and fail-closed stale-file cleanup (never deleting when the
//!   source scan was truncated, hit an I/O error, or saw a case collision).
//! - When `PSP/TEXTURES` contains at least one real texture file after mirroring,
//!   `("ppsspp_texture_replacement", "enabled")` is offered in the `recommended` core-option layer
//!   (below explicit user `opt.*` choices so the player can still disable it in the pause menu).
//! - `PSP/SAVEDATA/<slot>/` folders are synchronised bidirectionally as indivisible atomic slot
//!   units using a private slot-level baseline manifest (`<saves>/.psp-memstick-sync.json`).
//!   Whenever only one side changed relative to the baseline, that side wins unconditionally
//!   (immune to FAT32/exFAT 2-second mtime rounding). On a genuine two-sided conflict (or an
//!   unbaselined divergence), the losing slot is backed up atomically into
//!   `<saves>/.psp-memstick-conflicts/` before the winning slot is staged in a sibling temp
//!   directory and switched into place.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::fsutil::dirfd::{DirFd, EntryKind, FileId, PublishNoReplace, FAT32_MAX_FILE_BYTES};

/// Recommended core option added when mirrored `PSP/TEXTURES` contains at least one texture file.
pub const TEXTURE_REPLACEMENT_OPTION: (&str, &str) = ("ppsspp_texture_replacement", "enabled");

const MANIFEST_NAME: &str = ".psp-memstick-sync.json";
const CONFLICTS_DIR_NAME: &str = ".psp-memstick-conflicts";
const MANIFEST_FORMAT: u32 = 2;
const TEMP_SUFFIX: &str = ".pui.tmp";
const MAX_DEPTH: usize = 16;
const MAX_MIRROR_FILES: usize = 50_000;
const MAX_SAVEDATA_FILES: usize = 4_096;
const MAX_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ANCESTOR_WALK: usize = 4;
const STREAM_BUF_BYTES: usize = 64 * 1024;
const MAX_MIRROR_FILE_BYTES: u64 = FAT32_MAX_FILE_BYTES;
const MAX_SAVEDATA_FILE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_PINNED_SLOT_FDS: usize = 32;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct SlotSyncEntry {
    slot_name: String,
    slot_sha256: String,
    file_count: usize,
    total_bytes: u64,
    internal_ms: u64,
    external_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct SyncManifest {
    format: u32,
    slots: BTreeMap<String, SlotSyncEntry>,
}

/// Summary of mirroring one one-way subfolder (`PSP/PLUGINS` or `PSP/TEXTURES`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MirrorReport {
    pub copied: usize,
    pub unchanged: usize,
    pub removed: usize,
    pub total_files: usize,
    pub symlinks_skipped: usize,
    pub errors: usize,
}

/// Summary of a start-of-session sync from the external memory stick into app-private saves.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncInReport {
    pub plugins: MirrorReport,
    pub textures: MirrorReport,
    pub has_textures: bool,
    pub savedata_copied_in: usize,
    pub savedata_unchanged: usize,
    pub savedata_kept_local: usize,
    pub savedata_conflicts_backed_up: usize,
    pub savedata_symlinks_skipped: usize,
    pub savedata_errors: usize,
}

impl SyncInReport {
    /// Adds `("ppsspp_texture_replacement", "enabled")` to the `recommended` core-option layer
    /// when mirrored `PSP/TEXTURES` contains at least one real texture file and no recommended
    /// entry for that key is already present.
    pub fn apply_recommended(&self, recommended: &mut Vec<(String, String)>) -> bool {
        if !self.has_textures {
            return false;
        }
        let (key, val) = TEXTURE_REPLACEMENT_OPTION;
        if recommended.iter().any(|(k, _)| k == key) {
            return false;
        }
        recommended.push((key.to_string(), val.to_string()));
        true
    }

    /// Formats a concise single-line summary for player logs.
    pub fn log_line(&self, external_root: &Path) -> String {
        format!(
            "psp memstick sync_in ({}): plugins(copied={} same={} removed={} total={}) textures(copied={} same={} removed={} total={} replace={}) savedata(in={} same={} kept_local={} conflicts={} err={})",
            external_root.display(),
            self.plugins.copied,
            self.plugins.unchanged,
            self.plugins.removed,
            self.plugins.total_files,
            self.textures.copied,
            self.textures.unchanged,
            self.textures.removed,
            self.textures.total_files,
            self.has_textures,
            self.savedata_copied_in,
            self.savedata_unchanged,
            self.savedata_kept_local,
            self.savedata_conflicts_backed_up,
            self.savedata_errors,
        )
    }
}

/// Summary of a flush or end-of-session `PSP/SAVEDATA` sync back to external storage.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncOutReport {
    pub savedata_copied_out: usize,
    pub savedata_unchanged: usize,
    pub savedata_kept_external: usize,
    pub savedata_conflicts_backed_up: usize,
    pub savedata_skipped_readonly: usize,
    pub savedata_symlinks_skipped: usize,
    pub savedata_errors: usize,
    pub external_read_only: bool,
}

impl SyncOutReport {
    /// Formats a concise single-line summary for player logs.
    pub fn log_line(&self, external_root: &Path) -> String {
        format!(
            "psp memstick sync_out ({}): savedata(out={} same={} kept_ext={} conflicts={} ro_skip={} readonly={} err={})",
            external_root.display(),
            self.savedata_copied_out,
            self.savedata_unchanged,
            self.savedata_kept_external,
            self.savedata_conflicts_backed_up,
            self.savedata_skipped_readonly,
            self.external_read_only,
            self.savedata_errors,
        )
    }
}

/// Pair of external PSP memory stick root (parent of `PSP/`) and app-private saves directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PspMemstickBridge {
    external_root: PathBuf,
    internal_saves: PathBuf,
}

impl PspMemstickBridge {
    /// Creates a bridge for an already-known external memory stick root and app-private save dir.
    pub fn new(external_root: PathBuf, internal_saves: PathBuf) -> Self {
        Self { external_root, internal_saves }
    }

    /// Discovers the external PSP memory stick root from candidate ROM paths.
    ///
    /// Ignores URI paths (`content://`, etc.), relative paths, and any path that resolves to
    /// `internal_saves` itself. Checks `<parent>/PSP`, `<grandparent>/PSP`, and up to two further
    /// ancestors whose folder name is `psp` (case-insensitive), matching standalone PPSSPP layouts
    /// including subfolders. Rejects symlinked `PSP` directories using `openat(..., O_NOFOLLOW)`.
    pub fn discover(rom_candidates: &[&Path], internal_saves: &Path) -> Option<Self> {
        let external_root = find_external_stick(rom_candidates, internal_saves)?;
        Some(Self { external_root, internal_saves: internal_saves.to_path_buf() })
    }

    /// External folder containing `PSP/`.
    pub fn external_root(&self) -> &Path {
        &self.external_root
    }

    /// App-private save folder passed to libretro `ppsspp` as `save_dir`.
    pub fn internal_saves(&self) -> &Path {
        &self.internal_saves
    }

    /// Runs start-of-session sync: mirrors `PSP/PLUGINS` and `PSP/TEXTURES`, checks whether real
    /// replacement textures are present, and imports missing or updated `PSP/SAVEDATA/<slot>/`
    /// units atomically without overwriting newer local saves silently.
    pub fn sync_in(&self) -> SyncInReport {
        self.sync_in_with_limits(MAX_MIRROR_FILES, MAX_SAVEDATA_FILES)
    }

    /// Runs flush/teardown sync: copies modified or newer local `PSP/SAVEDATA/<slot>/` units
    /// atomically back to external storage. Tolerates read-only storage and never deletes saves.
    pub fn sync_out(&self) -> SyncOutReport {
        self.sync_out_with_limits(MAX_SAVEDATA_FILES)
    }

    fn sync_in_with_limits(&self, max_mirror_files: usize, max_savedata_files: usize) -> SyncInReport {
        let mut report = SyncInReport::default();
        if same_dir_path(&self.external_root, &self.internal_saves) {
            return report;
        }
        let Ok(int_root_fd) = open_or_create_root_dir(&self.internal_saves) else {
            report.plugins.errors += 1;
            report.textures.errors += 1;
            report.savedata_errors += 1;
            return report;
        };
        let ext_root_fd = match DirFd::open_root_allow_mount(&self.external_root) {
            Ok(fd) => fd,
            Err(_) => {
                report.plugins.errors += 1;
                report.textures.errors += 1;
                report.savedata_errors += 1;
                report.plugins.total_files = count_real_files_under_psp(&int_root_fd, "PLUGINS", max_mirror_files);
                report.textures.total_files = count_real_files_under_psp(&int_root_fd, "TEXTURES", max_mirror_files);
                report.has_textures = report.textures.total_files > 0;
                return report;
            }
        };
        if same_dir_fd(&ext_root_fd, &int_root_fd) {
            return report;
        }
        let ext_psp_fd = match ext_root_fd.open_subdir(OsStr::new("PSP")) {
            Ok(fd) => fd,
            Err(e) if is_entry_symlink(&ext_root_fd, OsStr::new("PSP"), &e) => {
                report.plugins.symlinks_skipped += 1;
                report.textures.symlinks_skipped += 1;
                report.savedata_symlinks_skipped += 1;
                report.plugins.total_files = count_real_files_under_psp(&int_root_fd, "PLUGINS", max_mirror_files);
                report.textures.total_files = count_real_files_under_psp(&int_root_fd, "TEXTURES", max_mirror_files);
                report.has_textures = report.textures.total_files > 0;
                return report;
            }
            Err(_) => {
                report.plugins.errors += 1;
                report.textures.errors += 1;
                report.savedata_errors += 1;
                report.plugins.total_files = count_real_files_under_psp(&int_root_fd, "PLUGINS", max_mirror_files);
                report.textures.total_files = count_real_files_under_psp(&int_root_fd, "TEXTURES", max_mirror_files);
                report.has_textures = report.textures.total_files > 0;
                return report;
            }
        };

        report.plugins = mirror_subdir(&ext_psp_fd, &int_root_fd, "PLUGINS", max_mirror_files);
        report.textures = mirror_subdir(&ext_psp_fd, &int_root_fd, "TEXTURES", max_mirror_files);
        report.has_textures = report.textures.total_files > 0;
        sync_savedata_in(&ext_psp_fd, &int_root_fd, max_savedata_files, &mut report);
        report
    }

    fn sync_out_with_limits(&self, max_savedata_files: usize) -> SyncOutReport {
        let mut report = SyncOutReport::default();
        if same_dir_path(&self.external_root, &self.internal_saves) {
            return report;
        }
        let Ok(int_root_fd) = DirFd::open_root_allow_mount(&self.internal_saves) else {
            return report;
        };
        let ext_root_fd = match DirFd::open_root_allow_mount(&self.external_root) {
            Ok(fd) => fd,
            Err(e) if is_read_only_err(&e) => {
                report.external_read_only = true;
                return report;
            }
            Err(_) => {
                report.savedata_errors += 1;
                return report;
            }
        };
        if same_dir_fd(&ext_root_fd, &int_root_fd) {
            return report;
        }
        sync_savedata_out(&ext_root_fd, &int_root_fd, max_savedata_files, &mut report);
        report
    }
}

fn is_uri_path(path: &Path) -> bool {
    path.to_str().is_some_and(|s| s.contains("://") || s.starts_with("content:"))
}

fn canonical_or_raw(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn same_dir_path(a: &Path, b: &Path) -> bool {
    a == b || canonical_or_raw(a) == canonical_or_raw(b)
}

fn same_dir_fd(a: &DirFd, b: &DirFd) -> bool {
    if let (Ok(ia), Ok(ib)) = (a.identity(), b.identity()) {
        return ia.same_dir(&ib);
    }
    if let (Ok(sa), Ok(sb)) = (a.stat(), b.stat()) {
        return sa.st_dev == sb.st_dev && sa.st_ino == sb.st_ino;
    }
    false
}

fn open_or_create_root_dir(path: &Path) -> io::Result<DirFd> {
    if let Ok(fd) = DirFd::open_root_allow_mount(path) {
        return Ok(fd);
    }
    fs::create_dir_all(path)?;
    DirFd::open_root_allow_mount(path)
}

fn find_external_stick(rom_candidates: &[&Path], internal_saves: &Path) -> Option<PathBuf> {
    let internal_canon = canonical_or_raw(internal_saves);
    let internal_id = DirFd::open_root_allow_mount(internal_saves)
        .ok()
        .and_then(|fd| fd.identity().ok());
    for candidate in rom_candidates {
        if candidate.as_os_str().is_empty() || is_uri_path(candidate) || !candidate.is_absolute() {
            continue;
        }
        let mut cur = candidate.parent();
        let mut depth = 0usize;
        while let Some(dir) = cur {
            if depth >= MAX_ANCESTOR_WALK {
                break;
            }
            let allow = depth < 2
                || dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("psp"));
            if allow && dir != internal_saves && canonical_or_raw(dir) != internal_canon {
                if let Ok(dir_fd) = DirFd::open_root_allow_mount(dir) {
                    let is_same = match (&internal_id, dir_fd.identity().ok()) {
                        (Some(a), Some(b)) => a.same_dir(&b),
                        _ => false,
                    };
                    if !is_same {
                        if let Ok(psp_fd) = dir_fd.open_subdir(OsStr::new("PSP")) {
                            if read_dir_entries_strict(&psp_fd).is_ok() {
                                return Some(dir.to_path_buf());
                            }
                        }
                    }
                }
            }
            cur = dir.parent();
            depth += 1;
        }
    }
    None
}

fn is_safe_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

fn is_temp_name(name: &str) -> bool {
    name.ends_with(TEMP_SUFFIX)
        || name.ends_with(".tmp")
        || name.ends_with(".part")
        || name.contains(".tmp.")
}

fn is_symlink_err(e: &io::Error) -> bool {
    e.raw_os_error() == Some(libc::ELOOP)
}

fn is_not_dir_err(e: &io::Error) -> bool {
    e.raw_os_error() == Some(libc::ENOTDIR)
}

/// Returns true when `open_subdir(name)` failed because `name` is a symlink.
/// On Linux, `openat(..., O_DIRECTORY | O_NOFOLLOW)` may report either `ELOOP` or `ENOTDIR`
/// for a symlink, so `ENOTDIR` is disambiguated via `fstatat(..., AT_SYMLINK_NOFOLLOW)`.
fn is_entry_symlink(dir: &DirFd, name: &OsStr, err: &io::Error) -> bool {
    if is_symlink_err(err) {
        return true;
    }
    if is_not_dir_err(err) {
        if let Ok(st) = dir.stat_entry(name) {
            return (st.st_mode as libc::mode_t & libc::S_IFMT) == libc::S_IFLNK;
        }
    }
    false
}

fn is_read_only_err(e: &io::Error) -> bool {
    if e.kind() == io::ErrorKind::PermissionDenied {
        return true;
    }
    if matches!(
        e.raw_os_error(),
        Some(libc::EROFS | libc::EACCES | libc::EPERM)
    ) {
        return true;
    }
    false
}

fn clear_errno() {
    #[cfg(target_os = "android")]
    // SAFETY: `__errno` returns thread-local errno pointer on Android bionic.
    unsafe {
        *libc::__errno() = 0;
    }
    #[cfg(all(target_os = "linux", not(target_os = "android")))]
    // SAFETY: `__errno_location` returns thread-local errno pointer on Linux.
    unsafe {
        *libc::__errno_location() = 0;
    }
    #[cfg(target_os = "macos")]
    // SAFETY: `__error` returns thread-local errno pointer on macOS.
    unsafe {
        *libc::__error() = 0;
    }
}

fn stat_mtime_ms(st: &libc::stat) -> u64 {
    if st.st_mtime < 0 {
        return 0;
    }
    let secs = st.st_mtime as u64;
    let nsecs = st.st_mtime_nsec.clamp(0, 999_999_999) as u64;
    secs.saturating_mul(1_000).saturating_add(nsecs / 1_000_000)
}

fn file_id_mtime_ms(id: FileId) -> u64 {
    if id.mtime_sec < 0 {
        return 0;
    }
    let secs = id.mtime_sec as u64;
    let nsecs = id.mtime_nsec.clamp(0, 999_999_999) as u64;
    secs.saturating_mul(1_000).saturating_add(nsecs / 1_000_000)
}

fn file_id_system_time(id: FileId) -> Option<SystemTime> {
    if id.mtime_sec < 0 {
        return None;
    }
    let secs = id.mtime_sec as u64;
    let nsecs = id.mtime_nsec.clamp(0, 999_999_999) as u32;
    Some(UNIX_EPOCH + Duration::new(secs, nsecs))
}

struct StrictDirEntry {
    name: OsString,
    kind: EntryKind,
    size: u64,
    mtime_ms: u64,
}

struct StrictDirListing {
    entries: Vec<StrictDirEntry>,
    stat_errors: usize,
}

/// Lists direct entries in `dir` strictly via `fdopendir` + `fstatat(AT_SYMLINK_NOFOLLOW)`,
/// returning `Err` on `fdopendir`/`readdir` I/O failure and counting per-entry `stat` errors
/// instead of silently dropping entries.
fn read_dir_entries_strict(dir: &DirFd) -> io::Result<StrictDirListing> {
    let dup = dir.try_clone()?;
    let raw = dup.as_raw_fd();
    // SAFETY: raw is an open directory fd; F_DUPFD_CLOEXEC duplicates it atomically with FD_CLOEXEC.
    let dup_fd = unsafe { libc::fcntl(raw, libc::F_DUPFD_CLOEXEC, 0) };
    drop(dup);
    if dup_fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: dup_fd is a fresh open directory descriptor; fdopendir takes ownership on success.
    let dirp = unsafe { libc::fdopendir(dup_fd) };
    if dirp.is_null() {
        let err = io::Error::last_os_error();
        // SAFETY: fdopendir failed, so dup_fd is still owned here.
        unsafe { libc::close(dup_fd) };
        return Err(err);
    }
    struct DirGuard(*mut libc::DIR);
    impl Drop for DirGuard {
        fn drop(&mut self) {
            // SAFETY: self.0 came from a successful fdopendir.
            unsafe { libc::closedir(self.0) };
        }
    }
    let _guard = DirGuard(dirp);
    // Ensure cursor starts at the beginning of the directory stream.
    // SAFETY: valid DIR* owned by _guard.
    unsafe { libc::rewinddir(dirp) };

    let mut entries = Vec::new();
    let mut stat_errors = 0usize;
    loop {
        clear_errno();
        // SAFETY: valid DIR* held by _guard.
        let ent = unsafe { libc::readdir(dirp) };
        if ent.is_null() {
            let err = io::Error::last_os_error();
            if err.raw_os_error().is_some_and(|code| code != 0) {
                return Err(err);
            }
            break;
        }
        // SAFETY: d_name is a NUL-terminated C string inside the returned dirent.
        let c_name = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
        let bytes = c_name.to_bytes();
        if bytes == b"." || bytes == b".." || bytes.is_empty() {
            continue;
        }
        let name = OsString::from_vec(bytes.to_vec());
        match dir.stat_entry(&name) {
            Ok(st) => {
                let kind = match st.st_mode as libc::mode_t & libc::S_IFMT {
                    libc::S_IFREG => EntryKind::File,
                    libc::S_IFDIR => EntryKind::Dir,
                    libc::S_IFLNK => EntryKind::Symlink,
                    _ => EntryKind::Other,
                };
                entries.push(StrictDirEntry {
                    name,
                    kind,
                    size: st.st_size.max(0) as u64,
                    mtime_ms: stat_mtime_ms(&st),
                });
            }
            Err(_) => {
                stat_errors += 1;
            }
        }
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(StrictDirListing { entries, stat_errors })
}

fn c_single_name(name: &OsStr) -> io::Result<CString> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes == b"." || bytes == b".." || bytes.contains(&b'/') || bytes.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid entry name"));
    }
    CString::new(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid entry name"))
}

/// Atomically exchanges two directory entries inside `dir` via `renameat2(RENAME_EXCHANGE)` when
/// supported by the underlying filesystem (ext4/tmpfs). Returns `ErrorKind::Unsupported` on
/// filesystems without `RENAME_EXCHANGE` (such as FAT32/exFAT/FUSE).
fn rename_exchange_within(dir: &DirFd, a: &OsStr, b: &OsStr) -> io::Result<()> {
    let ca = c_single_name(a)?;
    let cb = c_single_name(b)?;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        const RENAME_EXCHANGE: libc::c_uint = 2;
        // SAFETY: dir is an open directory fd; ca and cb are validated single-component NUL-terminated names.
        if unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                dir.as_raw_fd(),
                ca.as_ptr(),
                dir.as_raw_fd(),
                cb.as_ptr(),
                RENAME_EXCHANGE,
            )
        } == 0
        {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if matches!(err.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)) {
            return Err(io::Error::new(io::ErrorKind::Unsupported, err));
        }
        return Err(err);
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let _ = (ca, cb);
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}

fn format_sha256(digest: [u8; 32]) -> String {
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn hash_file_stream(file: &mut File, max_bytes: u64) -> io::Result<(String, u64)> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; STREAM_BUF_BYTES];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total
            .checked_add(n as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "file size overflow"))?;
        if total > max_bytes {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "file exceeds size limit"));
        }
        hasher.update(&buf[..n]);
    }
    let digest: [u8; 32] = hasher.finalize().into();
    Ok((format_sha256(digest), total))
}

fn copy_stream_fixed_buf(
    src: &mut File,
    dst: &mut File,
    mut hasher: Option<&mut Sha256>,
    max_bytes: u64,
) -> io::Result<u64> {
    let mut buf = vec![0u8; STREAM_BUF_BYTES];
    let mut total = 0u64;
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total
            .checked_add(n as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "file size overflow"))?;
        if total > max_bytes {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "file exceeds size limit"));
        }
        if let Some(h) = hasher.as_deref_mut() {
            h.update(&buf[..n]);
        }
        dst.write_all(&buf[..n])?;
    }
    Ok(total)
}

fn rel_path_from_parts(parts: &[String]) -> PathBuf {
    let mut out = PathBuf::new();
    for p in parts {
        out.push(p);
    }
    out
}

fn next_temp_label(prefix: &str) -> String {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    format!(".{prefix}-{}-{seq}{TEMP_SUFFIX}", std::process::id())
}

fn create_temp_dir_pui(parent: &DirFd, prefix: &str) -> io::Result<(String, DirFd)> {
    let mut last = io::Error::from(io::ErrorKind::AlreadyExists);
    for _ in 0..32 {
        let name = next_temp_label(prefix);
        let c = c_single_name(OsStr::new(&name))?;
        // SAFETY: parent is an open directory fd; c is a validated single entry name.
        if unsafe { libc::mkdirat(parent.as_raw_fd(), c.as_ptr(), 0o755) } == 0 {
            let dir = parent.open_subdir(OsStr::new(&name))?;
            return Ok((name, dir));
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::AlreadyExists {
            last = err;
            continue;
        }
        return Err(err);
    }
    Err(last)
}

fn dir_is_empty(dir: &DirFd) -> bool {
    read_dir_entries_strict(dir)
        .is_ok_and(|listing| listing.stat_errors == 0 && listing.entries.is_empty())
}

// ============================================================================
// One-way mirroring for PSP/PLUGINS and PSP/TEXTURES (DirFd + streamed copy)
// ============================================================================

#[derive(Clone, Debug)]
struct MirrorEntry {
    orig_parts: Vec<String>,
    size: u64,
    mtime_ms: u64,
}

struct MirrorScan {
    files: BTreeMap<String, MirrorEntry>,
    truncated: bool,
    incomplete: bool,
    case_collisions: usize,
    symlinks_skipped: usize,
    errors: usize,
}

fn scan_mirror_tree(root_fd: &DirFd, max_files: usize) -> MirrorScan {
    let mut scan = MirrorScan {
        files: BTreeMap::new(),
        truncated: false,
        incomplete: false,
        case_collisions: 0,
        symlinks_skipped: 0,
        errors: 0,
    };
    let mut orig_parts = Vec::new();
    let mut lower_parts = Vec::new();
    walk_mirror_tree(root_fd, &mut orig_parts, &mut lower_parts, max_files, &mut scan);
    scan
}

fn walk_mirror_tree(
    dir_fd: &DirFd,
    orig_parts: &mut Vec<String>,
    lower_parts: &mut Vec<String>,
    max_files: usize,
    scan: &mut MirrorScan,
) {
    let Ok(listing) = read_dir_entries_strict(dir_fd) else {
        scan.incomplete = true;
        scan.errors += 1;
        return;
    };
    if listing.stat_errors > 0 {
        scan.incomplete = true;
        scan.errors += listing.stat_errors;
    }

    // Detect ASCII-lowercase collisions among real entries in this directory first.
    let mut seen_lower: BTreeMap<String, usize> = BTreeMap::new();
    for entry in &listing.entries {
        if entry.kind == EntryKind::Symlink {
            continue;
        }
        let Some(name) = entry.name.to_str() else {
            scan.incomplete = true;
            scan.errors += 1;
            continue;
        };
        if !is_safe_name(name) || is_temp_name(name) {
            continue;
        }
        *seen_lower.entry(name.to_ascii_lowercase()).or_insert(0) += 1;
    }
    let collided: BTreeSet<String> = seen_lower
        .into_iter()
        .filter_map(|(k, count)| (count > 1).then_some(k))
        .collect();
    if !collided.is_empty() {
        scan.case_collisions += collided.len();
        scan.incomplete = true;
        scan.errors += collided.len();
    }

    for entry in listing.entries {
        if entry.kind == EntryKind::Symlink {
            scan.symlinks_skipped += 1;
            continue;
        }
        let Some(name) = entry.name.to_str().map(str::to_string) else {
            continue;
        };
        if !is_safe_name(&name) || is_temp_name(&name) {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if collided.contains(&lower) {
            continue;
        }
        match entry.kind {
            EntryKind::Dir => {
                if orig_parts.len() + 1 >= MAX_DEPTH {
                    scan.truncated = true;
                    scan.incomplete = true;
                    scan.errors += 1;
                    continue;
                }
                if scan.files.len() >= max_files {
                    scan.truncated = true;
                    scan.incomplete = true;
                    scan.errors += 1;
                    break;
                }
                match dir_fd.open_subdir(OsStr::new(&name)) {
                    Ok(sub_fd) => {
                        orig_parts.push(name);
                        lower_parts.push(lower);
                        walk_mirror_tree(&sub_fd, orig_parts, lower_parts, max_files, scan);
                        lower_parts.pop();
                        orig_parts.pop();
                    }
                    Err(e) if is_symlink_err(&e) || is_not_dir_err(&e) => {
                        scan.symlinks_skipped += 1;
                        scan.incomplete = true;
                    }
                    Err(_) => {
                        scan.incomplete = true;
                        scan.errors += 1;
                    }
                }
            }
            EntryKind::File => {
                if scan.files.len() >= max_files {
                    scan.truncated = true;
                    scan.incomplete = true;
                    scan.errors += 1;
                    break;
                }
                orig_parts.push(name);
                lower_parts.push(lower);
                let rel_lower = lower_parts.join("/");
                let entry_parts = orig_parts.clone();
                lower_parts.pop();
                orig_parts.pop();
                scan.files.insert(
                    rel_lower,
                    MirrorEntry {
                        orig_parts: entry_parts,
                        size: entry.size,
                        mtime_ms: entry.mtime_ms,
                    },
                );
            }
            EntryKind::Symlink => {
                scan.symlinks_skipped += 1;
            }
            EntryKind::Other => {
                scan.incomplete = true;
                scan.errors += 1;
            }
        }
    }
}

fn count_real_files_under_psp(root_fd: &DirFd, subdir: &str, max_files: usize) -> usize {
    let Ok(psp_fd) = root_fd.open_subdir(OsStr::new("PSP")) else {
        return 0;
    };
    let Ok(sub_fd) = psp_fd.open_subdir(OsStr::new(subdir)) else {
        return 0;
    };
    scan_mirror_tree(&sub_fd, max_files).files.len()
}

fn copy_mirror_file_fd(
    src_root_fd: &DirFd,
    dst_root_fd: &DirFd,
    orig_parts: &[String],
) -> io::Result<()> {
    let Some((file_name, parent_parts)) = orig_parts.split_last() else {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    };
    if !is_safe_name(file_name) || is_temp_name(file_name) {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    let rel_src = rel_path_from_parts(orig_parts);
    let (mut src_file, src_id) = src_root_fd.open_rel_file_read(&rel_src)?;
    if src_id.size > MAX_MIRROR_FILE_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "mirrored file exceeds limit"));
    }
    let src_mtime = file_id_system_time(src_id);

    let rel_parent = rel_path_from_parts(parent_parts);
    let (dst_parent_fd, _) = dst_root_fd.ensure_rel_dir(&rel_parent)?;

    // Fail closed if destination has multiple case variants of this entry or a non-file there.
    let target_lower = file_name.to_ascii_lowercase();
    let listing = read_dir_entries_strict(&dst_parent_fd)?;
    let mut matching_names = Vec::new();
    for ent in &listing.entries {
        if let Some(n) = ent.name.to_str() {
            if !is_temp_name(n) && n.to_ascii_lowercase() == target_lower {
                matching_names.push((n.to_string(), ent.kind));
            }
        }
    }
    if matching_names.len() > 1 {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "destination case collision"));
    }
    if let Some((_, kind)) = matching_names.first() {
        if *kind != EntryKind::File {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
    }

    let (tmp_name, mut tmp_file, _) = dst_parent_fd.create_temp_file(".psp-mirror", 0o644)?;
    let write_res = (|| -> io::Result<()> {
        copy_stream_fixed_buf(&mut src_file, &mut tmp_file, None, MAX_MIRROR_FILE_BYTES)?;
        if let Some(mtime) = src_mtime {
            tmp_file.set_modified(mtime).ok();
        }
        drop(tmp_file);
        if let Ok(st) = dst_parent_fd.stat_entry(OsStr::new(file_name)) {
            if (st.st_mode as libc::mode_t & libc::S_IFMT) != libc::S_IFREG {
                return Err(io::Error::from(io::ErrorKind::InvalidInput));
            }
        }
        dst_parent_fd.rename_replace_within(OsStr::new(&tmp_name), OsStr::new(file_name))?;
        Ok(())
    })();
    if let Err(err) = write_res {
        dst_parent_fd.unlink_file(OsStr::new(&tmp_name)).ok();
        return Err(err);
    }
    Ok(())
}

/// Removes stale mirrored files and leftover temps under `dst_dir_fd` via `DirFd` without ever
/// following symlinks, and prunes empty subdirectories.
fn cleanup_mirrored_tree(
    dir_fd: &DirFd,
    keep_lower: &BTreeSet<String>,
    keep_exact: &BTreeSet<String>,
    lower_parts: &mut Vec<String>,
    exact_parts: &mut Vec<String>,
    removed: &mut usize,
    symlinks_skipped: &mut usize,
    errors: &mut usize,
) {
    if lower_parts.len() >= MAX_DEPTH {
        return;
    }
    let Ok(listing) = read_dir_entries_strict(dir_fd) else {
        *errors += 1;
        return;
    };
    if listing.stat_errors > 0 {
        *errors += listing.stat_errors;
    }

    // Count non-temp case variants per directory so on case-sensitive filesystems we drop a stale
    // old-case sibling when the new-case file is present, while never deleting on case-insensitive FS.
    let mut lower_counts: BTreeMap<String, usize> = BTreeMap::new();
    for entry in &listing.entries {
        if entry.kind == EntryKind::File {
            if let Some(n) = entry.name.to_str() {
                if is_safe_name(n) && !is_temp_name(n) {
                    *lower_counts.entry(n.to_ascii_lowercase()).or_insert(0) += 1;
                }
            }
        }
    }

    for entry in listing.entries {
        if entry.kind == EntryKind::Symlink {
            *symlinks_skipped += 1;
            continue;
        }
        let Some(name) = entry.name.to_str().map(str::to_string) else {
            continue;
        };
        if !is_safe_name(&name) {
            continue;
        }
        match entry.kind {
            EntryKind::Dir => {
                if is_temp_name(&name) {
                    if dir_fd.remove_tree_entry(OsStr::new(&name)).is_err() {
                        *errors += 1;
                    }
                    continue;
                }
                match dir_fd.open_subdir(OsStr::new(&name)) {
                    Ok(sub_fd) => {
                        lower_parts.push(name.to_ascii_lowercase());
                        exact_parts.push(name.clone());
                        cleanup_mirrored_tree(
                            &sub_fd,
                            keep_lower,
                            keep_exact,
                            lower_parts,
                            exact_parts,
                            removed,
                            symlinks_skipped,
                            errors,
                        );
                        exact_parts.pop();
                        lower_parts.pop();
                        let empty = dir_is_empty(&sub_fd);
                        drop(sub_fd);
                        if empty {
                            dir_fd.unlink_dir(OsStr::new(&name)).ok();
                        }
                    }
                    Err(e) if is_symlink_err(&e) || is_not_dir_err(&e) => *symlinks_skipped += 1,
                    Err(_) => *errors += 1,
                }
            }
            EntryKind::File => {
                let is_scrap = is_temp_name(&name);
                let lower = name.to_ascii_lowercase();
                lower_parts.push(lower.clone());
                exact_parts.push(name.clone());
                let rel_lower = lower_parts.join("/");
                let rel_exact = exact_parts.join("/");
                exact_parts.pop();
                lower_parts.pop();

                let stale_case_dup = lower_counts.get(&lower).copied().unwrap_or(0) > 1
                    && !keep_exact.contains(&rel_exact);
                if is_scrap || !keep_lower.contains(&rel_lower) || stale_case_dup {
                    match dir_fd.unlink_file(OsStr::new(&name)) {
                        Ok(()) => {
                            if !is_scrap {
                                *removed += 1;
                            }
                        }
                        Err(_) => *errors += 1,
                    }
                }
            }
            EntryKind::Symlink => *symlinks_skipped += 1,
            EntryKind::Other => {}
        }
    }
}

fn mirror_subdir(
    ext_psp_fd: &DirFd,
    int_root_fd: &DirFd,
    subdir: &str,
    max_files: usize,
) -> MirrorReport {
    let mut report = MirrorReport::default();
    let src_dir_fd = match ext_psp_fd.open_subdir(OsStr::new(subdir)) {
        Ok(fd) => fd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // Confirmed absent under the verified external PSP/ directory handle: clean mirrored copies.
            if let Ok(int_psp_fd) = int_root_fd.open_subdir(OsStr::new("PSP")) {
                if let Ok(dst_dir_fd) = int_psp_fd.open_subdir(OsStr::new(subdir)) {
                    let empty = BTreeSet::new();
                    cleanup_mirrored_tree(
                        &dst_dir_fd,
                        &empty,
                        &empty,
                        &mut Vec::new(),
                        &mut Vec::new(),
                        &mut report.removed,
                        &mut report.symlinks_skipped,
                        &mut report.errors,
                    );
                    let is_empty = dir_is_empty(&dst_dir_fd);
                    drop(dst_dir_fd);
                    if is_empty {
                        int_psp_fd.unlink_dir(OsStr::new(subdir)).ok();
                    }
                }
            }
            report.total_files = count_real_files_under_psp(int_root_fd, subdir, max_files);
            return report;
        }
        Err(e) if is_symlink_err(&e) || is_not_dir_err(&e) => {
            report.symlinks_skipped += 1;
            report.total_files = count_real_files_under_psp(int_root_fd, subdir, max_files);
            return report;
        }
        Err(_) => {
            report.errors += 1;
            report.total_files = count_real_files_under_psp(int_root_fd, subdir, max_files);
            return report;
        }
    };

    let scan = scan_mirror_tree(&src_dir_fd, max_files);
    report.symlinks_skipped += scan.symlinks_skipped;
    report.errors += scan.errors;

    let dst_sub_rel = Path::new("PSP").join(subdir);
    let dst_dir_fd = if scan.files.is_empty() {
        int_root_fd.open_rel_dir(&dst_sub_rel).ok()
    } else {
        match int_root_fd.ensure_rel_dir(&dst_sub_rel) {
            Ok((fd, _)) => Some(fd),
            Err(e) if is_symlink_err(&e) || is_not_dir_err(&e) => {
                report.symlinks_skipped += 1;
                report.total_files = count_real_files_under_psp(int_root_fd, subdir, max_files);
                return report;
            }
            Err(_) => {
                report.errors += 1;
                report.total_files = count_real_files_under_psp(int_root_fd, subdir, max_files);
                return report;
            }
        }
    };

    if let Some(dst_fd) = dst_dir_fd.as_ref() {
        for src_meta in scan.files.values() {
            let Some((file_name, parent_parts)) = src_meta.orig_parts.split_last() else {
                continue;
            };
            let rel_parent = rel_path_from_parts(parent_parts);
            if let Ok(dst_parent_fd) = dst_fd.open_rel_dir(&rel_parent) {
                if let Ok(st) = dst_parent_fd.stat_entry(OsStr::new(file_name)) {
                    let mode = st.st_mode as libc::mode_t & libc::S_IFMT;
                    if mode == libc::S_IFLNK {
                        report.symlinks_skipped += 1;
                        continue;
                    }
                    if mode == libc::S_IFREG
                        && st.st_size.max(0) as u64 == src_meta.size
                        && stat_mtime_ms(&st) == src_meta.mtime_ms
                    {
                        report.unchanged += 1;
                        continue;
                    }
                }
            }
            match copy_mirror_file_fd(&src_dir_fd, dst_fd, &src_meta.orig_parts) {
                Ok(()) => report.copied += 1,
                Err(_) => report.errors += 1,
            }
        }

        // Fail-closed cleanup: NEVER delete stale mirrored files if the source scan was truncated,
        // encountered any I/O error, or observed any case collision.
        if !scan.truncated && !scan.incomplete && scan.errors == 0 && scan.case_collisions == 0 {
            let keep_lower: BTreeSet<String> = scan.files.keys().cloned().collect();
            let keep_exact: BTreeSet<String> =
                scan.files.values().map(|e| e.orig_parts.join("/")).collect();
            cleanup_mirrored_tree(
                dst_fd,
                &keep_lower,
                &keep_exact,
                &mut Vec::new(),
                &mut Vec::new(),
                &mut report.removed,
                &mut report.symlinks_skipped,
                &mut report.errors,
            );
            if keep_lower.is_empty() && dir_is_empty(dst_fd) {
                if let Ok(int_psp_fd) = int_root_fd.open_subdir(OsStr::new("PSP")) {
                    int_psp_fd.unlink_dir(OsStr::new(subdir)).ok();
                }
            }
        }
    }

    report.total_files = count_real_files_under_psp(int_root_fd, subdir, max_files);
    report
}

// ============================================================================
// Slot-level manifest (DirFd-anchored)
// ============================================================================

fn load_manifest_fd(int_root_fd: &DirFd) -> SyncManifest {
    let Ok((mut file, id)) = int_root_fd.open_file_read(OsStr::new(MANIFEST_NAME)) else {
        return SyncManifest { format: MANIFEST_FORMAT, slots: BTreeMap::new() };
    };
    if id.size > MAX_MANIFEST_BYTES {
        return SyncManifest { format: MANIFEST_FORMAT, slots: BTreeMap::new() };
    }
    let mut text = String::new();
    if file.read_to_string(&mut text).is_err() {
        return SyncManifest { format: MANIFEST_FORMAT, slots: BTreeMap::new() };
    }
    match serde_json::from_str::<SyncManifest>(&text) {
        Ok(mut m) if m.format == MANIFEST_FORMAT => {
            m.slots.retain(|k, v| {
                is_safe_name(k)
                    && !is_temp_name(k)
                    && k == &k.to_ascii_lowercase()
                    && is_safe_name(&v.slot_name)
                    && v.slot_sha256.len() == 64
                    && v.slot_sha256.bytes().all(|b| b.is_ascii_hexdigit())
            });
            m
        }
        _ => SyncManifest { format: MANIFEST_FORMAT, slots: BTreeMap::new() },
    }
}

fn save_manifest_fd(int_root_fd: &DirFd, manifest: &SyncManifest) -> io::Result<()> {
    if let Ok(st) = int_root_fd.stat_entry(OsStr::new(MANIFEST_NAME)) {
        if (st.st_mode as libc::mode_t & libc::S_IFMT) != libc::S_IFREG {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
    }
    let mut out = manifest.clone();
    out.format = MANIFEST_FORMAT;
    let bytes = serde_json::to_vec_pretty(&out)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let (tmp_name, mut tmp_file, _) = int_root_fd.create_temp_file(".psp-memstick-sync", 0o644)?;
    let write_res = (|| -> io::Result<()> {
        tmp_file.write_all(&bytes)?;
        tmp_file.sync_all()?;
        drop(tmp_file);
        int_root_fd.rename_replace_within(OsStr::new(&tmp_name), OsStr::new(MANIFEST_NAME))?;
        let _ = int_root_fd.sync_checked();
        Ok(())
    })();
    if let Err(err) = write_res {
        int_root_fd.unlink_file(OsStr::new(&tmp_name)).ok();
        return Err(err);
    }
    Ok(())
}

// ============================================================================
// Atomic PSP/SAVEDATA/<slot>/ scanning, comparison, conflict backup & publish
// ============================================================================

struct ScannedSlotFile {
    rel_lower: String,
    orig_parts: Vec<String>,
    size: u64,
    mtime_ms: u64,
    mtime: Option<SystemTime>,
    sha256: String,
    pinned_file: Option<File>,
}

struct ScannedSlot {
    slot_name: String,
    slot_fd: DirFd,
    files: BTreeMap<String, ScannedSlotFile>,
    slot_sha256: String,
    max_mtime_ms: u64,
    total_bytes: u64,
    has_symlinks: bool,
}

enum SlotState {
    Valid(ScannedSlot),
    Blocked,
}

struct SavedataScan {
    savedata_fd: DirFd,
    slots: BTreeMap<String, SlotState>,
    incomplete: bool,
    symlinks_skipped: usize,
    errors: usize,
}

enum SavedataScanOutcome {
    Missing,
    SymlinkOrInvalid,
    Unreadable(io::Error),
    Present(SavedataScan),
}

fn compute_slot_digest(files: &BTreeMap<String, ScannedSlotFile>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"psp-savedata-slot-v1\0");
    for (rel_lower, f) in files {
        hasher.update((rel_lower.len() as u64).to_le_bytes());
        hasher.update(rel_lower.as_bytes());
        hasher.update(f.size.to_le_bytes());
        hasher.update(f.sha256.as_bytes());
    }
    let digest: [u8; 32] = hasher.finalize().into();
    format_sha256(digest)
}

fn walk_slot_dir(
    dir_fd: &DirFd,
    orig_parts: &mut Vec<String>,
    lower_parts: &mut Vec<String>,
    max_files: usize,
    total_files_seen: &mut usize,
    files: &mut BTreeMap<String, ScannedSlotFile>,
    slot_has_symlinks: &mut bool,
    symlinks_skipped: &mut usize,
    slot_blocked: &mut bool,
    scan_incomplete: &mut bool,
    errors: &mut usize,
) {
    let Ok(listing) = read_dir_entries_strict(dir_fd) else {
        *slot_blocked = true;
        *scan_incomplete = true;
        *errors += 1;
        return;
    };
    if listing.stat_errors > 0 {
        *slot_blocked = true;
        *scan_incomplete = true;
        *errors += listing.stat_errors;
    }

    let mut seen_lower: BTreeMap<String, usize> = BTreeMap::new();
    for entry in &listing.entries {
        if entry.kind == EntryKind::Symlink {
            continue;
        }
        let Some(name) = entry.name.to_str() else {
            *slot_blocked = true;
            *scan_incomplete = true;
            *errors += 1;
            continue;
        };
        if !is_safe_name(name) || is_temp_name(name) {
            continue;
        }
        *seen_lower.entry(name.to_ascii_lowercase()).or_insert(0) += 1;
    }
    if seen_lower.values().any(|&c| c > 1) {
        *slot_blocked = true;
        *errors += 1;
        return;
    }

    for entry in listing.entries {
        if entry.kind == EntryKind::Symlink {
            *symlinks_skipped += 1;
            *slot_has_symlinks = true;
            continue;
        }
        let Some(name) = entry.name.to_str().map(str::to_string) else {
            continue;
        };
        if !is_safe_name(&name) || is_temp_name(&name) {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        match entry.kind {
            EntryKind::Dir => {
                if orig_parts.len() + 2 >= MAX_DEPTH {
                    *slot_blocked = true;
                    *scan_incomplete = true;
                    *errors += 1;
                    return;
                }
                if *total_files_seen >= max_files {
                    *slot_blocked = true;
                    *scan_incomplete = true;
                    *errors += 1;
                    return;
                }
                match dir_fd.open_subdir(OsStr::new(&name)) {
                    Ok(sub_fd) => {
                        orig_parts.push(name);
                        lower_parts.push(lower);
                        walk_slot_dir(
                            &sub_fd,
                            orig_parts,
                            lower_parts,
                            max_files,
                            total_files_seen,
                            files,
                            slot_has_symlinks,
                            symlinks_skipped,
                            slot_blocked,
                            scan_incomplete,
                            errors,
                        );
                        lower_parts.pop();
                        orig_parts.pop();
                        if *slot_blocked {
                            return;
                        }
                    }
                    Err(e) if is_symlink_err(&e) || is_not_dir_err(&e) => {
                        *symlinks_skipped += 1;
                        *slot_has_symlinks = true;
                        *slot_blocked = true;
                    }
                    Err(_) => {
                        *slot_blocked = true;
                        *scan_incomplete = true;
                        *errors += 1;
                        return;
                    }
                }
            }
            EntryKind::File => {
                if *total_files_seen >= max_files {
                    *slot_blocked = true;
                    *scan_incomplete = true;
                    *errors += 1;
                    return;
                }
                let (mut file, id) = match dir_fd.open_file_read(OsStr::new(&name)) {
                    Ok(v) => v,
                    Err(e) if is_symlink_err(&e) => {
                        *symlinks_skipped += 1;
                        *slot_has_symlinks = true;
                        continue;
                    }
                    Err(_) => {
                        *slot_blocked = true;
                        *scan_incomplete = true;
                        *errors += 1;
                        return;
                    }
                };
                if id.size > MAX_SAVEDATA_FILE_BYTES {
                    *slot_blocked = true;
                    *errors += 1;
                    return;
                }
                let (sha256, bytes_read) = match hash_file_stream(&mut file, MAX_SAVEDATA_FILE_BYTES) {
                    Ok(v) => v,
                    Err(_) => {
                        *slot_blocked = true;
                        *scan_incomplete = true;
                        *errors += 1;
                        return;
                    }
                };
                // Verify inode did not change in-flight while hashing.
                let Ok(after_id) = FileId::from_file(&file) else {
                    *slot_blocked = true;
                    *scan_incomplete = true;
                    *errors += 1;
                    return;
                };
                if after_id.size != bytes_read || after_id != id {
                    *slot_blocked = true;
                    *errors += 1;
                    return;
                }
                *total_files_seen += 1;
                let pinned_file = (files.len() < MAX_PINNED_SLOT_FDS).then_some(file);
                orig_parts.push(name);
                lower_parts.push(lower);
                let rel_lower = lower_parts.join("/");
                let entry_parts = orig_parts.clone();
                lower_parts.pop();
                orig_parts.pop();
                files.insert(
                    rel_lower.clone(),
                    ScannedSlotFile {
                        rel_lower,
                        orig_parts: entry_parts,
                        size: bytes_read,
                        mtime_ms: file_id_mtime_ms(id),
                        mtime: file_id_system_time(id),
                        sha256,
                        pinned_file,
                    },
                );
            }
            EntryKind::Symlink => {
                *symlinks_skipped += 1;
                *slot_has_symlinks = true;
            }
            EntryKind::Other => {
                *slot_blocked = true;
                *scan_incomplete = true;
                *errors += 1;
                return;
            }
        }
    }
}

fn scan_savedata_slots(psp_fd: &DirFd, max_files: usize) -> SavedataScanOutcome {
    let savedata_fd = match psp_fd.open_subdir(OsStr::new("SAVEDATA")) {
        Ok(fd) => fd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return SavedataScanOutcome::Missing,
        Err(e) if is_symlink_err(&e) || is_not_dir_err(&e) => {
            return SavedataScanOutcome::SymlinkOrInvalid;
        }
        Err(e) => return SavedataScanOutcome::Unreadable(e),
    };

    let listing = match read_dir_entries_strict(&savedata_fd) {
        Ok(l) => l,
        Err(e) => return SavedataScanOutcome::Unreadable(e),
    };

    let mut scan = SavedataScan {
        savedata_fd,
        slots: BTreeMap::new(),
        incomplete: listing.stat_errors > 0,
        symlinks_skipped: 0,
        errors: listing.stat_errors,
    };

    // Detect top-level ASCII-lowercase collisions across all non-temp entries in SAVEDATA.
    let mut top_counts: BTreeMap<String, usize> = BTreeMap::new();
    for entry in &listing.entries {
        let Some(name) = entry.name.to_str() else {
            scan.incomplete = true;
            scan.errors += 1;
            continue;
        };
        if !is_safe_name(name) || is_temp_name(name) {
            continue;
        }
        *top_counts.entry(name.to_ascii_lowercase()).or_insert(0) += 1;
    }
    let collided_top: BTreeSet<String> = top_counts
        .into_iter()
        .filter_map(|(k, count)| (count > 1).then_some(k))
        .collect();
    for key in &collided_top {
        scan.slots.insert(key.clone(), SlotState::Blocked);
        scan.errors += 1;
    }

    let mut total_files_seen = 0usize;
    for entry in listing.entries {
        let Some(name) = entry.name.to_str().map(str::to_string) else {
            continue;
        };
        if !is_safe_name(&name) || is_temp_name(&name) {
            continue;
        }
        let slot_key = name.to_ascii_lowercase();
        if collided_top.contains(&slot_key) {
            continue;
        }
        match entry.kind {
            EntryKind::Symlink => {
                scan.symlinks_skipped += 1;
                scan.slots.insert(slot_key, SlotState::Blocked);
            }
            EntryKind::Dir => {
                if total_files_seen >= max_files {
                    scan.incomplete = true;
                    scan.errors += 1;
                    scan.slots.insert(slot_key, SlotState::Blocked);
                    continue;
                }
                let slot_fd = match scan.savedata_fd.open_subdir(OsStr::new(&name)) {
                    Ok(fd) => fd,
                    Err(e) if is_symlink_err(&e) || is_not_dir_err(&e) => {
                        scan.symlinks_skipped += 1;
                        scan.slots.insert(slot_key, SlotState::Blocked);
                        continue;
                    }
                    Err(_) => {
                        scan.incomplete = true;
                        scan.errors += 1;
                        scan.slots.insert(slot_key, SlotState::Blocked);
                        continue;
                    }
                };
                let mut files = BTreeMap::new();
                let mut slot_has_symlinks = false;
                let mut slot_blocked = false;
                walk_slot_dir(
                    &slot_fd,
                    &mut Vec::new(),
                    &mut Vec::new(),
                    max_files,
                    &mut total_files_seen,
                    &mut files,
                    &mut slot_has_symlinks,
                    &mut scan.symlinks_skipped,
                    &mut slot_blocked,
                    &mut scan.incomplete,
                    &mut scan.errors,
                );
                if slot_blocked {
                    scan.slots.insert(slot_key, SlotState::Blocked);
                } else {
                    let slot_sha256 = compute_slot_digest(&files);
                    let max_mtime_ms = files.values().map(|f| f.mtime_ms).max().unwrap_or(0);
                    let total_bytes = files.values().map(|f| f.size).fold(0u64, u64::saturating_add);
                    scan.slots.insert(
                        slot_key,
                        SlotState::Valid(ScannedSlot {
                            slot_name: name,
                            slot_fd,
                            files,
                            slot_sha256,
                            max_mtime_ms,
                            total_bytes,
                            has_symlinks: slot_has_symlinks,
                        }),
                    );
                }
            }
            EntryKind::File | EntryKind::Other => {
                scan.slots.insert(slot_key, SlotState::Blocked);
            }
        }
    }

    SavedataScanOutcome::Present(scan)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SlotDecision {
    /// Only source changed relative to baseline: source ALWAYS wins, regardless of FAT 2s mtime rounding.
    TakeSourceClean,
    /// Both sides changed since baseline (or no baseline exists yet) and source is strictly newer:
    /// preserve losing destination slot as a conflict copy before replacing atomically.
    TakeSourceConflict,
    /// Destination wins (only destination changed, or conflict where destination is newer/tied).
    KeepDestination,
}

fn decide_slot_sync(
    src_sha: &str,
    src_ms: u64,
    dst_sha: &str,
    dst_ms: u64,
    base: Option<&SlotSyncEntry>,
) -> SlotDecision {
    let src_changed = base.is_none_or(|b| b.slot_sha256 != src_sha);
    let dst_changed = base.is_none_or(|b| b.slot_sha256 != dst_sha);
    if src_changed && !dst_changed {
        SlotDecision::TakeSourceClean
    } else if !src_changed && dst_changed {
        SlotDecision::KeepDestination
    } else if src_ms > dst_ms {
        SlotDecision::TakeSourceConflict
    } else {
        SlotDecision::KeepDestination
    }
}

/// Stages every file of `src_slot` into `stage_dir_fd` using the pinned `File` FDs (or
/// `DirFd::open_rel_file_read` for slots exceeding `MAX_PINNED_SLOT_FDS`), hashing the exact bytes
/// copied in a single streaming pass and verifying the staged slot matches `src_slot.slot_sha256`.
fn stage_slot_contents(
    src_slot: &mut ScannedSlot,
    stage_dir_fd: &DirFd,
) -> io::Result<u64> {
    let mut copied_digest_hasher = Sha256::new();
    copied_digest_hasher.update(b"psp-savedata-slot-v1\0");
    let mut max_dst_ms = 0u64;
    let mut dirs_to_sync: Vec<DirFd> = Vec::new();

    for entry in src_slot.files.values_mut() {
        let Some((file_name, parent_parts)) = entry.orig_parts.split_last() else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        };
        let rel_parent = rel_path_from_parts(parent_parts);
        let (dst_parent_fd, created_dirs) = stage_dir_fd.ensure_rel_dir(&rel_parent)?;
        dirs_to_sync.extend(created_dirs);

        let mut reopened;
        let src_file: &mut File = if let Some(pinned) = entry.pinned_file.as_mut() {
            pinned.seek(SeekFrom::Start(0))?;
            pinned
        } else {
            let rel_src = rel_path_from_parts(&entry.orig_parts);
            let (f, id) = src_slot.slot_fd.open_rel_file_read(&rel_src)?;
            if id.size > MAX_SAVEDATA_FILE_BYTES {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "save file exceeds limit"));
            }
            reopened = Some(f);
            reopened.as_mut().expect("just set")
        };

        let (tmp_name, mut dst_file, _) = dst_parent_fd.create_temp_file(".psp-sf", 0o644)?;
        let copy_res = (|| -> io::Result<(String, u64, u64)> {
            let mut file_hasher = Sha256::new();
            let written = copy_stream_fixed_buf(
                src_file,
                &mut dst_file,
                Some(&mut file_hasher),
                MAX_SAVEDATA_FILE_BYTES,
            )?;
            let copied_sha = format_sha256(file_hasher.finalize().into());
            if written != entry.size || copied_sha != entry.sha256 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "source save changed during copy",
                ));
            }
            dst_file.sync_all()?;
            if let Some(mtime) = entry.mtime {
                dst_file.set_modified(mtime).ok();
            }
            let dst_id = FileId::from_file(&dst_file)?;
            let dst_ms = file_id_mtime_ms(dst_id);
            drop(dst_file);
            match dst_parent_fd.rename_no_replace_within(OsStr::new(&tmp_name), OsStr::new(file_name))? {
                PublishNoReplace::Published | PublishNoReplace::PublishedTempLeftBehind(_) => {}
                PublishNoReplace::AlreadyExists => {
                    return Err(io::Error::from(io::ErrorKind::AlreadyExists));
                }
            }
            Ok((copied_sha, written, dst_ms))
        })();
        match copy_res {
            Ok((copied_sha, written, dst_ms)) => {
                max_dst_ms = max_dst_ms.max(dst_ms);
                copied_digest_hasher.update((entry.rel_lower.len() as u64).to_le_bytes());
                copied_digest_hasher.update(entry.rel_lower.as_bytes());
                copied_digest_hasher.update(written.to_le_bytes());
                copied_digest_hasher.update(copied_sha.as_bytes());
            }
            Err(err) => {
                dst_parent_fd.unlink_file(OsStr::new(&tmp_name)).ok();
                return Err(err);
            }
        }
    }

    let copied_slot_sha = format_sha256(copied_digest_hasher.finalize().into());
    if copied_slot_sha != src_slot.slot_sha256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "staged slot digest mismatch",
        ));
    }
    for dir in dirs_to_sync.iter().rev() {
        let _ = dir.sync_checked();
    }
    let _ = stage_dir_fd.sync_checked();
    Ok(max_dst_ms)
}

/// Durably archives `losing_slot` under `<internal_saves>/.psp-memstick-conflicts/<slot>-<ts>/`
/// via `DirFd` staging + atomic publish so a conflict never discards save data.
fn backup_conflict_slot(int_root_fd: &DirFd, losing_slot: &mut ScannedSlot) -> io::Result<()> {
    let (conflicts_fd, created) = int_root_fd.ensure_rel_dir(Path::new(CONFLICTS_DIR_NAME))?;
    let (stage_name, stage_fd) = create_temp_dir_pui(&conflicts_fd, "psp-conflict")?;
    let stage_res = stage_slot_contents(losing_slot, &stage_fd);
    drop(stage_fd);
    if let Err(err) = stage_res {
        conflicts_fd.remove_tree_entry(OsStr::new(&stage_name)).ok();
        return Err(err);
    }

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut published = false;
    let mut last_err = io::Error::from(io::ErrorKind::AlreadyExists);
    for attempt in 0..64u64 {
        let backup_name = if attempt == 0 {
            format!("{}-{ts}", losing_slot.slot_name)
        } else {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            format!("{}-{ts}-{seq}", losing_slot.slot_name)
        };
        match conflicts_fd.rename_no_replace_within(OsStr::new(&stage_name), OsStr::new(&backup_name)) {
            Ok(PublishNoReplace::Published) => {
                published = true;
                break;
            }
            Ok(PublishNoReplace::AlreadyExists) => continue,
            Ok(PublishNoReplace::PublishedTempLeftBehind(_)) => {
                published = true;
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                match conflicts_fd.stat_entry(OsStr::new(&backup_name)) {
                    Err(ne) if ne.kind() == io::ErrorKind::NotFound => {
                        match conflicts_fd.rename_replace_within(
                            OsStr::new(&stage_name),
                            OsStr::new(&backup_name),
                        ) {
                            Ok(()) => {
                                published = true;
                                break;
                            }
                            Err(re) => {
                                last_err = re;
                                break;
                            }
                        }
                    }
                    Ok(_) => continue,
                    Err(se) => {
                        last_err = se;
                        break;
                    }
                }
            }
            Err(e) => {
                last_err = e;
                break;
            }
        }
    }

    if !published {
        conflicts_fd.remove_tree_entry(OsStr::new(&stage_name)).ok();
        return Err(last_err);
    }
    let _ = conflicts_fd.sync_checked();
    for dir in created.iter().rev() {
        let _ = dir.sync_checked();
    }
    Ok(())
}

/// Publishes a freshly staged slot directory `stage_name` inside `dst_savedata_fd` as
/// `target_slot_name`, replacing `existing_slot_name` (if any) atomically via `RENAME_EXCHANGE`
/// or a rollback-protected two-step rename.
fn publish_staged_slot(
    dst_savedata_fd: &DirFd,
    stage_name: &str,
    target_slot_name: &str,
    existing_slot_name: Option<&str>,
) -> io::Result<()> {
    let Some(existing_name) = existing_slot_name else {
        match dst_savedata_fd.rename_no_replace_within(OsStr::new(stage_name), OsStr::new(target_slot_name)) {
            Ok(PublishNoReplace::Published | PublishNoReplace::PublishedTempLeftBehind(_)) => {
                let _ = dst_savedata_fd.sync_checked();
                return Ok(());
            }
            Ok(PublishNoReplace::AlreadyExists) => {
                return Err(io::Error::from(io::ErrorKind::AlreadyExists));
            }
            Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                if dst_savedata_fd.stat_entry(OsStr::new(target_slot_name)).is_ok() {
                    return Err(io::Error::from(io::ErrorKind::AlreadyExists));
                }
                dst_savedata_fd.rename_replace_within(OsStr::new(stage_name), OsStr::new(target_slot_name))?;
                let _ = dst_savedata_fd.sync_checked();
                return Ok(());
            }
            Err(e) => return Err(e),
        }
    };

    if existing_name == target_slot_name {
        match rename_exchange_within(dst_savedata_fd, OsStr::new(stage_name), OsStr::new(target_slot_name)) {
            Ok(()) => {
                let _ = dst_savedata_fd.sync_checked();
                // `stage_name` now holds the replaced previous slot; remove it cleanly.
                let _ = dst_savedata_fd.remove_tree_entry(OsStr::new(stage_name));
                let _ = dst_savedata_fd.sync_checked();
                return Ok(());
            }
            Err(e) if e.kind() == io::ErrorKind::Unsupported => {}
            Err(e) => return Err(e),
        }
    }

    // Two-step fallback (for filesystems without RENAME_EXCHANGE or case-renamed slots):
    // move existing aside, publish staged slot, and roll back if the second rename fails.
    let old_tmp = next_temp_label("psp-old");
    dst_savedata_fd.rename_replace_within(OsStr::new(existing_name), OsStr::new(&old_tmp))?;
    if let Err(err) =
        dst_savedata_fd.rename_replace_within(OsStr::new(stage_name), OsStr::new(target_slot_name))
    {
        let _ = dst_savedata_fd.rename_replace_within(OsStr::new(&old_tmp), OsStr::new(existing_name));
        return Err(err);
    }
    let _ = dst_savedata_fd.sync_checked();
    let _ = dst_savedata_fd.remove_tree_entry(OsStr::new(&old_tmp));
    let _ = dst_savedata_fd.sync_checked();
    Ok(())
}

/// Stages `src_slot` in `dst_savedata_fd`, optionally backs up `losing_dst` as a conflict copy
/// under `<internal_saves>/.psp-memstick-conflicts/` before switching, and publishes atomically.
fn install_slot_atomic(
    src_slot: &mut ScannedSlot,
    dst_savedata_fd: &DirFd,
    int_root_fd: &DirFd,
    losing_dst: Option<(&mut ScannedSlot, bool)>,
) -> io::Result<(u64, bool)> {
    let (stage_name, stage_fd) = create_temp_dir_pui(dst_savedata_fd, "psp-stage")?;
    let stage_res = stage_slot_contents(src_slot, &stage_fd);
    drop(stage_fd);
    let new_dst_ms = match stage_res {
        Ok(ms) => ms,
        Err(err) => {
            dst_savedata_fd.remove_tree_entry(OsStr::new(&stage_name)).ok();
            return Err(err);
        }
    };

    let mut backed_up_conflict = false;
    let existing_name = if let Some((dst_slot, need_conflict_backup)) = losing_dst {
        if need_conflict_backup {
            if let Err(err) = backup_conflict_slot(int_root_fd, dst_slot) {
                dst_savedata_fd.remove_tree_entry(OsStr::new(&stage_name)).ok();
                return Err(err);
            }
            backed_up_conflict = true;
        }
        Some(dst_slot.slot_name.clone())
    } else {
        None
    };

    if let Err(err) = publish_staged_slot(
        dst_savedata_fd,
        &stage_name,
        &src_slot.slot_name,
        existing_name.as_deref(),
    ) {
        dst_savedata_fd.remove_tree_entry(OsStr::new(&stage_name)).ok();
        return Err(err);
    }

    Ok((new_dst_ms, backed_up_conflict))
}

fn sync_savedata_in(
    ext_psp_fd: &DirFd,
    int_root_fd: &DirFd,
    max_files: usize,
    report: &mut SyncInReport,
) {
    let mut ext_scan = match scan_savedata_slots(ext_psp_fd, max_files) {
        SavedataScanOutcome::Missing => return,
        SavedataScanOutcome::Unreadable(_) => {
            report.savedata_errors += 1;
            return;
        }
        SavedataScanOutcome::SymlinkOrInvalid => {
            report.savedata_symlinks_skipped += 1;
            return;
        }
        SavedataScanOutcome::Present(s) => s,
    };
    report.savedata_symlinks_skipped += ext_scan.symlinks_skipped;
    report.savedata_errors += ext_scan.errors;
    if ext_scan.slots.is_empty() {
        return;
    }

    let (mut int_slots, int_savedata_fd_opt, int_incomplete) = match int_root_fd.open_subdir(OsStr::new("PSP")) {
        Ok(int_psp_fd) => match scan_savedata_slots(&int_psp_fd, max_files) {
            SavedataScanOutcome::Missing => (BTreeMap::new(), None, false),
            SavedataScanOutcome::Unreadable(_) => {
                report.savedata_errors += 1;
                return;
            }
            SavedataScanOutcome::SymlinkOrInvalid => {
                report.savedata_symlinks_skipped += 1;
                return;
            }
            SavedataScanOutcome::Present(s) => {
                report.savedata_symlinks_skipped += s.symlinks_skipped;
                report.savedata_errors += s.errors;
                (s.slots, Some(s.savedata_fd), s.incomplete)
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => (BTreeMap::new(), None, false),
        Err(e) if is_symlink_err(&e) || is_not_dir_err(&e) => {
            report.savedata_symlinks_skipped += 1;
            return;
        }
        Err(_) => {
            report.savedata_errors += 1;
            return;
        }
    };

    let mut int_savedata_fd = int_savedata_fd_opt;
    let mut manifest = load_manifest_fd(int_root_fd);
    let mut manifest_dirty = false;

    for (slot_key, ext_state) in &mut ext_scan.slots {
        let SlotState::Valid(ext_slot) = ext_state else {
            continue;
        };
        if ext_slot.files.is_empty() {
            continue;
        }

        match int_slots.get_mut(slot_key) {
            Some(SlotState::Blocked) => {
                // Destination slot is collided, symlinked, or unreadable: fail closed.
                continue;
            }
            None => {
                // Fail-closed: if destination scan was truncated or hit I/O errors, NEVER assume
                // a slot is absent and overwrite it!
                if int_incomplete {
                    report.savedata_errors += 1;
                    continue;
                }
                let dst_fd = match int_savedata_fd.as_ref() {
                    Some(fd) => fd,
                    None => match int_root_fd.ensure_rel_dir(Path::new("PSP/SAVEDATA")) {
                        Ok((fd, _)) => {
                            int_savedata_fd = Some(fd);
                            int_savedata_fd.as_ref().expect("just set")
                        }
                        Err(e) if is_symlink_err(&e) || is_not_dir_err(&e) => {
                            report.savedata_symlinks_skipped += 1;
                            continue;
                        }
                        Err(_) => {
                            report.savedata_errors += 1;
                            continue;
                        }
                    },
                };
                match install_slot_atomic(ext_slot, dst_fd, int_root_fd, None) {
                    Ok((new_int_ms, _)) => {
                        report.savedata_copied_in += ext_slot.files.len();
                        manifest.slots.insert(
                            slot_key.clone(),
                            SlotSyncEntry {
                                slot_name: ext_slot.slot_name.clone(),
                                slot_sha256: ext_slot.slot_sha256.clone(),
                                file_count: ext_slot.files.len(),
                                total_bytes: ext_slot.total_bytes,
                                internal_ms: new_int_ms,
                                external_ms: ext_slot.max_mtime_ms,
                            },
                        );
                        manifest_dirty = true;
                    }
                    Err(_) => report.savedata_errors += 1,
                }
            }
            Some(SlotState::Valid(int_slot)) => {
                if int_slot.has_symlinks {
                    // Never overwrite a destination slot containing symlinks.
                    continue;
                }
                if ext_slot.slot_sha256 == int_slot.slot_sha256 {
                    report.savedata_unchanged += ext_slot.files.len();
                    let entry = SlotSyncEntry {
                        slot_name: int_slot.slot_name.clone(),
                        slot_sha256: ext_slot.slot_sha256.clone(),
                        file_count: ext_slot.files.len(),
                        total_bytes: ext_slot.total_bytes,
                        internal_ms: int_slot.max_mtime_ms,
                        external_ms: ext_slot.max_mtime_ms,
                    };
                    if manifest.slots.get(slot_key) != Some(&entry) {
                        manifest.slots.insert(slot_key.clone(), entry);
                        manifest_dirty = true;
                    }
                    continue;
                }
                let base = manifest.slots.get(slot_key);
                match decide_slot_sync(
                    &ext_slot.slot_sha256,
                    ext_slot.max_mtime_ms,
                    &int_slot.slot_sha256,
                    int_slot.max_mtime_ms,
                    base,
                ) {
                    SlotDecision::KeepDestination => {
                        report.savedata_kept_local += int_slot.files.len();
                    }
                    decision @ (SlotDecision::TakeSourceClean | SlotDecision::TakeSourceConflict) => {
                        let Some(dst_fd) = int_savedata_fd.as_ref() else {
                            report.savedata_errors += 1;
                            continue;
                        };
                        let need_conflict_backup = decision == SlotDecision::TakeSourceConflict;
                        match install_slot_atomic(
                            ext_slot,
                            dst_fd,
                            int_root_fd,
                            Some((int_slot, need_conflict_backup)),
                        ) {
                            Ok((new_int_ms, backed_up)) => {
                                report.savedata_copied_in += ext_slot.files.len();
                                if backed_up {
                                    report.savedata_conflicts_backed_up += 1;
                                }
                                manifest.slots.insert(
                                    slot_key.clone(),
                                    SlotSyncEntry {
                                        slot_name: ext_slot.slot_name.clone(),
                                        slot_sha256: ext_slot.slot_sha256.clone(),
                                        file_count: ext_slot.files.len(),
                                        total_bytes: ext_slot.total_bytes,
                                        internal_ms: new_int_ms,
                                        external_ms: ext_slot.max_mtime_ms,
                                    },
                                );
                                manifest_dirty = true;
                            }
                            Err(_) => report.savedata_errors += 1,
                        }
                    }
                }
            }
        }
    }

    if manifest_dirty {
        if save_manifest_fd(int_root_fd, &manifest).is_err() {
            report.savedata_errors += 1;
        }
    }
}

fn sync_savedata_out(
    ext_root_fd: &DirFd,
    int_root_fd: &DirFd,
    max_files: usize,
    report: &mut SyncOutReport,
) {
    let int_psp_fd = match int_root_fd.open_subdir(OsStr::new("PSP")) {
        Ok(fd) => fd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return,
        Err(e) if is_symlink_err(&e) || is_not_dir_err(&e) => {
            report.savedata_symlinks_skipped += 1;
            return;
        }
        Err(_) => {
            report.savedata_errors += 1;
            return;
        }
    };

    let mut int_scan = match scan_savedata_slots(&int_psp_fd, max_files) {
        SavedataScanOutcome::Missing => return,
        SavedataScanOutcome::Unreadable(_) => {
            report.savedata_errors += 1;
            return;
        }
        SavedataScanOutcome::SymlinkOrInvalid => {
            report.savedata_symlinks_skipped += 1;
            return;
        }
        SavedataScanOutcome::Present(s) => s,
    };
    report.savedata_symlinks_skipped += int_scan.symlinks_skipped;
    report.savedata_errors += int_scan.errors;

    let total_int_files: usize = int_scan
        .slots
        .values()
        .map(|s| match s {
            SlotState::Valid(slot) => slot.files.len(),
            SlotState::Blocked => 0,
        })
        .sum();
    if total_int_files == 0 {
        return;
    }

    // Verify external PSP root is still a real directory before writing anything.
    let ext_psp_fd = match ext_root_fd.open_subdir(OsStr::new("PSP")) {
        Ok(fd) => fd,
        Err(e) if is_entry_symlink(ext_root_fd, OsStr::new("PSP"), &e) => {
            report.savedata_symlinks_skipped += 1;
            return;
        }
        Err(e) if is_not_dir_err(&e) || is_read_only_err(&e) => {
            report.external_read_only = true;
            report.savedata_skipped_readonly += total_int_files;
            return;
        }
        Err(_) => {
            report.savedata_errors += 1;
            return;
        }
    };

    let (mut ext_slots, mut ext_savedata_fd, ext_incomplete) =
        match scan_savedata_slots(&ext_psp_fd, max_files) {
            SavedataScanOutcome::Missing => (BTreeMap::new(), None, false),
            SavedataScanOutcome::Unreadable(e) => {
                if is_read_only_err(&e) {
                    report.external_read_only = true;
                    report.savedata_skipped_readonly += total_int_files;
                } else {
                    report.savedata_errors += 1;
                }
                return;
            }
            SavedataScanOutcome::SymlinkOrInvalid => {
                report.savedata_symlinks_skipped += 1;
                return;
            }
            SavedataScanOutcome::Present(s) => {
                report.savedata_symlinks_skipped += s.symlinks_skipped;
                report.savedata_errors += s.errors;
                (s.slots, Some(s.savedata_fd), s.incomplete)
            }
        };

    let mut manifest = load_manifest_fd(int_root_fd);
    let mut manifest_dirty = false;

    for (slot_key, int_state) in &mut int_scan.slots {
        let SlotState::Valid(int_slot) = int_state else {
            continue;
        };
        if int_slot.files.is_empty() {
            continue;
        }

        let (need_write, need_conflict_backup) = match ext_slots.get(slot_key) {
            Some(SlotState::Blocked) => {
                // Destination slot is collided, symlinked, or unreadable: fail closed.
                continue;
            }
            None => {
                if ext_incomplete {
                    report.savedata_errors += 1;
                    continue;
                }
                (true, false)
            }
            Some(SlotState::Valid(ext_slot)) => {
                if ext_slot.has_symlinks {
                    // Never overwrite a destination slot containing symlinks.
                    continue;
                }
                if int_slot.slot_sha256 == ext_slot.slot_sha256 {
                    report.savedata_unchanged += int_slot.files.len();
                    let entry = SlotSyncEntry {
                        slot_name: int_slot.slot_name.clone(),
                        slot_sha256: int_slot.slot_sha256.clone(),
                        file_count: int_slot.files.len(),
                        total_bytes: int_slot.total_bytes,
                        internal_ms: int_slot.max_mtime_ms,
                        external_ms: ext_slot.max_mtime_ms,
                    };
                    if manifest.slots.get(slot_key) != Some(&entry) {
                        manifest.slots.insert(slot_key.clone(), entry);
                        manifest_dirty = true;
                    }
                    (false, false)
                } else {
                    let base = manifest.slots.get(slot_key);
                    match decide_slot_sync(
                        &int_slot.slot_sha256,
                        int_slot.max_mtime_ms,
                        &ext_slot.slot_sha256,
                        ext_slot.max_mtime_ms,
                        base,
                    ) {
                        SlotDecision::KeepDestination => {
                            report.savedata_kept_external += ext_slot.files.len();
                            (false, false)
                        }
                        SlotDecision::TakeSourceClean => (true, false),
                        SlotDecision::TakeSourceConflict => (true, true),
                    }
                }
            }
        };

        if !need_write {
            continue;
        }
        if report.external_read_only {
            report.savedata_skipped_readonly += int_slot.files.len();
            continue;
        }

        let dst_fd = match ext_savedata_fd.as_ref() {
            Some(fd) => fd,
            None => match ext_psp_fd.ensure_rel_dir(Path::new("SAVEDATA")) {
                Ok((fd, _)) => {
                    ext_savedata_fd = Some(fd);
                    ext_savedata_fd.as_ref().expect("just set")
                }
                Err(e) if is_read_only_err(&e) => {
                    report.external_read_only = true;
                    report.savedata_skipped_readonly += int_slot.files.len();
                    continue;
                }
                Err(e) if is_symlink_err(&e) || is_not_dir_err(&e) => {
                    report.savedata_symlinks_skipped += 1;
                    continue;
                }
                Err(_) => {
                    report.savedata_errors += 1;
                    continue;
                }
            },
        };

        let losing_ext = match ext_slots.get_mut(slot_key) {
            Some(SlotState::Valid(ext_slot)) => Some((ext_slot, need_conflict_backup)),
            _ => None,
        };

        match install_slot_atomic(int_slot, dst_fd, int_root_fd, losing_ext) {
            Ok((new_ext_ms, backed_up)) => {
                report.savedata_copied_out += int_slot.files.len();
                if backed_up {
                    report.savedata_conflicts_backed_up += 1;
                }
                manifest.slots.insert(
                    slot_key.clone(),
                    SlotSyncEntry {
                        slot_name: int_slot.slot_name.clone(),
                        slot_sha256: int_slot.slot_sha256.clone(),
                        file_count: int_slot.files.len(),
                        total_bytes: int_slot.total_bytes,
                        internal_ms: int_slot.max_mtime_ms,
                        external_ms: new_ext_ms,
                    },
                );
                manifest_dirty = true;
            }
            Err(e) if is_read_only_err(&e) => {
                report.external_read_only = true;
                report.savedata_skipped_readonly += int_slot.files.len();
            }
            Err(_) => {
                report.savedata_errors += 1;
            }
        }
    }

    if manifest_dirty {
        if save_manifest_fd(int_root_fd, &manifest).is_err() {
            report.savedata_errors += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core_options::{self, OptionDef, OptionLayers, OptionSet};
    use crate::testutil::TestDir;

    fn write_at(path: &Path, bytes: &[u8], unix_secs: u64) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
        let t = UNIX_EPOCH + Duration::from_secs(unix_secs);
        File::options().write(true).open(path).unwrap().set_modified(t).unwrap();
    }

    fn ppsspp_texture_opt_def() -> OptionDef {
        OptionDef {
            key: "ppsspp_texture_replacement".into(),
            label: "Replace textures".into(),
            info: String::new(),
            category: None,
            values: vec![
                ("disabled".into(), "Disabled".into()),
                ("enabled".into(), "Enabled".into()),
            ],
            default: "disabled".into(),
            system_default: None,
            system_underlay: false,
            visible: true,
            hidden: false,
        }
    }

    fn conflict_dirs(saves: &Path) -> Vec<PathBuf> {
        let dir = saves.join(CONFLICTS_DIR_NAME);
        let Ok(read) = fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut out: Vec<PathBuf> = read
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .collect();
        out.sort();
        out
    }

    #[test]
    fn discover_finds_parent_grandparent_and_ignores_content_uris() {
        let dir = TestDir::new("psp-memstick-discover");
        let psp_root = dir.join("roms/psp");
        let saves = dir.join("data/saves/0123456789abcdef");
        fs::create_dir_all(psp_root.join("PSP/PLUGINS")).unwrap();
        fs::create_dir_all(&saves).unwrap();

        let direct_rom = psp_root.join("GTA VCS.iso");
        let sub_rom = psp_root.join("GTA/GTA VCS.iso");
        let deep_rom = psp_root.join("Series/Rockstar/GTA VCS.iso");

        assert_eq!(
            PspMemstickBridge::discover(&[direct_rom.as_path()], &saves)
                .map(|b| b.external_root().to_path_buf()),
            Some(psp_root.clone()),
            "finds <parent>/PSP"
        );
        assert_eq!(
            PspMemstickBridge::discover(&[sub_rom.as_path()], &saves)
                .map(|b| b.external_root().to_path_buf()),
            Some(psp_root.clone()),
            "finds <grandparent>/PSP"
        );
        assert_eq!(
            PspMemstickBridge::discover(&[deep_rom.as_path()], &saves)
                .map(|b| b.external_root().to_path_buf()),
            Some(psp_root.clone()),
            "finds ancestor named psp for nested game folders"
        );

        let content_uri = Path::new("content://com.android.externalstorage.documents/tree/primary%3AROMs/document/primary%3AROMs%2Fpsp%2FGTA.iso");
        assert_eq!(
            PspMemstickBridge::discover(&[content_uri], &saves),
            None,
            "content:// URIs are ignored cleanly"
        );
        assert_eq!(
            PspMemstickBridge::discover(&[content_uri, direct_rom.as_path()], &saves)
                .map(|b| b.external_root().to_path_buf()),
            Some(psp_root),
            "falls through content:// to real filesystem candidate"
        );

        assert_eq!(
            PspMemstickBridge::discover(&[Path::new("0123456789abcdef")], &saves),
            None
        );

        fs::create_dir_all(saves.join("PSP/SAVEDATA")).unwrap();
        let fake_rom_inside_saves = saves.join("Game.iso");
        assert_eq!(
            PspMemstickBridge::discover(&[fake_rom_inside_saves.as_path()], &saves),
            None
        );
    }

    #[test]
    fn plugins_mirror_copies_skips_unchanged_and_cleans_removed_files() {
        let dir = TestDir::new("psp-memstick-plugins");
        let ext = dir.join("roms/psp");
        let saves = dir.join("data/saves/0123456789abcdef");
        fs::create_dir_all(&saves).unwrap();

        write_at(
            &ext.join("PSP/PLUGINS/FusionFix/plugin.ini"),
            b"[options]\nname = FusionFix\n",
            1_700_000_100,
        );
        write_at(
            &ext.join("PSP/PLUGINS/FusionFix/fusionfix.prx"),
            b"\x7fELFplugin-v1",
            1_700_000_100,
        );
        write_at(
            &ext.join("PSP/PLUGINS/DualAnalog/dual.prx"),
            b"\x7fELFdual",
            1_700_000_100,
        );

        let bridge = PspMemstickBridge::new(ext.clone(), saves.clone());
        let r1 = bridge.sync_in();
        assert_eq!(r1.plugins.copied, 3);
        assert_eq!(r1.plugins.unchanged, 0);
        assert_eq!(r1.plugins.removed, 0);
        assert_eq!(r1.plugins.total_files, 3);
        assert!(!r1.has_textures);
        assert_eq!(
            fs::read(saves.join("PSP/PLUGINS/FusionFix/fusionfix.prx")).unwrap(),
            b"\x7fELFplugin-v1"
        );

        let r2 = bridge.sync_in();
        assert_eq!(r2.plugins.copied, 0);
        assert_eq!(r2.plugins.unchanged, 3);
        assert_eq!(r2.plugins.removed, 0);

        write_at(
            &ext.join("PSP/PLUGINS/FusionFix/fusionfix.prx"),
            b"\x7fELFplugin-v2-updated",
            1_700_000_200,
        );
        fs::remove_dir_all(ext.join("PSP/PLUGINS/DualAnalog")).unwrap();

        let r3 = bridge.sync_in();
        assert_eq!(r3.plugins.copied, 1);
        assert_eq!(r3.plugins.unchanged, 1);
        assert_eq!(r3.plugins.removed, 1);
        assert_eq!(r3.plugins.total_files, 2);
        assert_eq!(
            fs::read(saves.join("PSP/PLUGINS/FusionFix/fusionfix.prx")).unwrap(),
            b"\x7fELFplugin-v2-updated"
        );
        assert!(!saves.join("PSP/PLUGINS/DualAnalog").exists());

        fs::remove_dir_all(ext.join("PSP/PLUGINS")).unwrap();
        let r4 = bridge.sync_in();
        assert_eq!(r4.plugins.removed, 2);
        assert_eq!(r4.plugins.total_files, 0);
        assert!(!saves.join("PSP/PLUGINS").exists());
    }

    #[test]
    fn textures_mirror_enables_recommended_option_only_when_textures_exist_and_respects_user_override()
    {
        let dir = TestDir::new("psp-memstick-textures");
        let ext = dir.join("roms/psp");
        let saves = dir.join("data/saves/0123456789abcdef");
        fs::create_dir_all(ext.join("PSP/TEXTURES")).unwrap();
        fs::create_dir_all(&saves).unwrap();

        let bridge = PspMemstickBridge::new(ext.clone(), saves.clone());

        let r_empty = bridge.sync_in();
        assert!(!r_empty.has_textures);
        let mut rec_empty = Vec::new();
        assert!(!r_empty.apply_recommended(&mut rec_empty));
        assert!(rec_empty.is_empty());

        write_at(
            &ext.join("PSP/TEXTURES/ULUS10160/textures.zip"),
            b"PK\x03\x04fake-hd-textures",
            1_700_001_000,
        );
        let r_tex = bridge.sync_in();
        assert!(r_tex.has_textures);
        assert_eq!(r_tex.textures.copied, 1);
        assert!(saves.join("PSP/TEXTURES/ULUS10160/textures.zip").is_file());

        let mut recommended = Vec::new();
        assert!(r_tex.apply_recommended(&mut recommended));
        assert_eq!(
            recommended,
            vec![("ppsspp_texture_replacement".to_string(), "enabled".to_string())]
        );
        assert!(!r_tex.apply_recommended(&mut recommended));
        assert_eq!(recommended.len(), 1);

        let mut opts_default = OptionSet::with_layers(
            core_options::android_curation("ppsspp"),
            &OptionLayers { recommended: recommended.clone(), ..Default::default() },
        );
        opts_default.declare(vec![], vec![ppsspp_texture_opt_def()]);
        assert_eq!(opts_default.get("ppsspp_texture_replacement"), Some("enabled"));

        let mut opts_user_off = OptionSet::with_layers(
            core_options::android_curation("ppsspp"),
            &OptionLayers {
                recommended,
                saved: vec![("ppsspp_texture_replacement".into(), "disabled".into())],
                ..Default::default()
            },
        );
        opts_user_off.declare(vec![], vec![ppsspp_texture_opt_def()]);
        assert_eq!(
            opts_user_off.get("ppsspp_texture_replacement"),
            Some("disabled"),
            "explicit user opt.* choice must still beat recommended"
        );
    }

    #[test]
    fn savedata_syncs_bidirectionally_and_never_mixes_ppsspp_states() {
        let dir = TestDir::new("psp-memstick-savedata-bidir");
        let ext = dir.join("roms/psp");
        let saves = dir.join("data/saves/0123456789abcdef");
        fs::create_dir_all(&saves).unwrap();

        write_at(
            &ext.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"),
            b"standalone-save-1",
            1_700_002_000,
        );
        write_at(
            &ext.join("PSP/SAVEDATA/ULUS101600000/PARAM.SFO"),
            b"sfo-v1",
            1_700_002_000,
        );
        write_at(
            &ext.join("PSP/PPSSPP_STATE/ULUS10160_1.00_0.ppst"),
            b"standalone-state-do-not-copy",
            1_700_002_000,
        );

        let bridge = PspMemstickBridge::new(ext.clone(), saves.clone());

        let r_in = bridge.sync_in();
        assert_eq!(r_in.savedata_copied_in, 2);
        assert_eq!(r_in.savedata_conflicts_backed_up, 0);
        assert_eq!(
            fs::read(saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN")).unwrap(),
            b"standalone-save-1"
        );
        assert!(
            !saves.join("PSP/PPSSPP_STATE").exists(),
            "incompatible PPSSPP_STATE must never be synced in"
        );
        assert!(saves.join(MANIFEST_NAME).is_file());

        write_at(
            &saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"),
            b"embedded-save-2-progressed",
            1_700_002_500,
        );
        write_at(
            &saves.join("PSP/SAVEDATA/ULUS101600001/DATA.BIN"),
            b"embedded-new-slot",
            1_700_002_500,
        );
        write_at(
            &saves.join("PSP/PPSSPP_STATE/internal.ppst"),
            b"libretro-state-do-not-export",
            1_700_002_500,
        );

        // Atomic slot sync publishes the complete updated slot (2 files) + new slot (1 file).
        let r_out = bridge.sync_out();
        assert_eq!(r_out.savedata_copied_out, 3);
        assert_eq!(r_out.savedata_unchanged, 0);
        assert_eq!(r_out.savedata_conflicts_backed_up, 0);
        assert_eq!(
            fs::read(ext.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN")).unwrap(),
            b"embedded-save-2-progressed"
        );
        assert_eq!(
            fs::read(ext.join("PSP/SAVEDATA/ULUS101600001/DATA.BIN")).unwrap(),
            b"embedded-new-slot"
        );
        assert!(
            !ext.join("PSP/PPSSPP_STATE/internal.ppst").exists(),
            "incompatible PPSSPP_STATE must never be synced out"
        );

        // Standalone updates slot 00000; slot 00001 stays unchanged.
        write_at(
            &ext.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"),
            b"standalone-save-3-latest",
            1_700_003_000,
        );
        let r_in2 = bridge.sync_in();
        assert_eq!(r_in2.savedata_copied_in, 2);
        assert_eq!(r_in2.savedata_unchanged, 1);
        assert_eq!(r_in2.savedata_conflicts_backed_up, 0);
        assert_eq!(
            fs::read(saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN")).unwrap(),
            b"standalone-save-3-latest"
        );
    }

    #[test]
    fn savedata_atomic_slot_sync_never_mixes_generations_and_archives_conflicts() {
        let dir = TestDir::new("psp-memstick-atomic-slot");
        let ext = dir.join("roms/psp");
        let saves = dir.join("data/saves/0123456789abcdef");
        fs::create_dir_all(&saves).unwrap();

        // Generation A on external: DATA.BIN is newer (t=200), PARAM.SFO is older (t=100).
        // Generation B on internal: DATA.BIN is older (t=120), PARAM.SFO is newer (t=150).
        // File-by-file sync would mix DATA.BIN from Gen A with PARAM.SFO from Gen B!
        // Atomic slot sync treats the whole slot as one indivisible unit (max mtime 200 > 150)
        // and archives the losing internal Gen B slot before replacing it with Gen A.
        write_at(
            &ext.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"),
            b"gen-A-data",
            1_700_050_200,
        );
        write_at(
            &ext.join("PSP/SAVEDATA/ULUS101600000/PARAM.SFO"),
            b"gen-A-sfo",
            1_700_050_100,
        );
        write_at(
            &saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"),
            b"gen-B-data",
            1_700_050_120,
        );
        write_at(
            &saves.join("PSP/SAVEDATA/ULUS101600000/PARAM.SFO"),
            b"gen-B-sfo",
            1_700_050_150,
        );

        let bridge = PspMemstickBridge::new(ext.clone(), saves.clone());
        let r_in = bridge.sync_in();
        assert_eq!(r_in.savedata_copied_in, 2);
        assert_eq!(r_in.savedata_conflicts_backed_up, 1);
        assert_eq!(
            fs::read(saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN")).unwrap(),
            b"gen-A-data"
        );
        assert_eq!(
            fs::read(saves.join("PSP/SAVEDATA/ULUS101600000/PARAM.SFO")).unwrap(),
            b"gen-A-sfo",
            "PARAM.SFO must come from the same slot generation as DATA.BIN, never mixed"
        );

        // Losing Gen B slot must be preserved completely in .psp-memstick-conflicts/.
        let backups = conflict_dirs(&saves);
        assert_eq!(backups.len(), 1, "expected 1 conflict backup directory: {backups:?}");
        assert_eq!(fs::read(backups[0].join("DATA.BIN")).unwrap(), b"gen-B-data");
        assert_eq!(fs::read(backups[0].join("PARAM.SFO")).unwrap(), b"gen-B-sfo");

        // Now diverge BOTH sides relative to the baseline (Gen A): internal advances to Gen C
        // (newer, t=500), external advances to Gen D (older, t=400). sync_out must back up losing
        // external Gen D before switching external to Gen C, and must remove extra files from Gen D!
        write_at(
            &saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"),
            b"gen-C-data",
            1_700_050_500,
        );
        write_at(
            &saves.join("PSP/SAVEDATA/ULUS101600000/PARAM.SFO"),
            b"gen-C-sfo",
            1_700_050_500,
        );
        write_at(
            &ext.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"),
            b"gen-D-data",
            1_700_050_400,
        );
        write_at(
            &ext.join("PSP/SAVEDATA/ULUS101600000/EXTRA_D.BIN"),
            b"gen-D-extra",
            1_700_050_400,
        );

        let r_out = bridge.sync_out();
        assert_eq!(r_out.savedata_copied_out, 2);
        assert_eq!(r_out.savedata_conflicts_backed_up, 1);
        assert_eq!(
            fs::read(ext.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN")).unwrap(),
            b"gen-C-data"
        );
        assert_eq!(
            fs::read(ext.join("PSP/SAVEDATA/ULUS101600000/PARAM.SFO")).unwrap(),
            b"gen-C-sfo"
        );
        assert!(
            !ext.join("PSP/SAVEDATA/ULUS101600000/EXTRA_D.BIN").exists(),
            "atomic slot replacement must not leave stale files from the previous generation"
        );
        let backups2 = conflict_dirs(&saves);
        assert_eq!(backups2.len(), 2, "both losing generations must be archived");
        let has_d = backups2.iter().any(|b| {
            fs::read(b.join("DATA.BIN")).ok().as_deref() == Some(b"gen-D-data")
                && fs::read(b.join("EXTRA_D.BIN")).ok().as_deref() == Some(b"gen-D-extra")
        });
        assert!(has_d, "conflict archive must contain full Gen D snapshot");
    }

    #[test]
    fn savedata_single_side_change_always_wins_even_with_fat_2s_mtime_rounding() {
        let dir = TestDir::new("psp-memstick-fat-mtime");
        let ext = dir.join("roms/psp");
        let saves = dir.join("data/saves/0123456789abcdef");
        fs::create_dir_all(&saves).unwrap();

        // Initial shared baseline at t=1_700_060_002.
        write_at(
            &ext.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"),
            b"baseline-v1",
            1_700_060_002,
        );
        let bridge = PspMemstickBridge::new(ext.clone(), saves.clone());
        assert_eq!(bridge.sync_in().savedata_copied_in, 1);
        // Simulate internal ext4 keeping exact 1_700_060_003 while external FAT32 rounds a brand-new
        // edit DOWN to 1_700_060_000 (3 seconds earlier than internal!).
        write_at(
            &saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"),
            b"baseline-v1",
            1_700_060_003,
        );
        write_at(
            &ext.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"),
            b"external-updated-on-fat32",
            1_700_060_000,
        );

        let r_in = bridge.sync_in();
        assert_eq!(r_in.savedata_copied_in, 1, "only external changed since baseline -> must win even when ext_ms < int_ms");
        assert_eq!(r_in.savedata_conflicts_backed_up, 0, "clean single-side advance is not a conflict");
        assert_eq!(
            fs::read(saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN")).unwrap(),
            b"external-updated-on-fat32"
        );

        // Reverse direction: only internal changes, with mtime strictly older than external.
        write_at(
            &saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"),
            b"internal-updated-older-clock",
            1_700_059_998,
        );
        let r_out = bridge.sync_out();
        assert_eq!(r_out.savedata_copied_out, 1, "only internal changed since baseline -> must win even when int_ms < ext_ms");
        assert_eq!(r_out.savedata_conflicts_backed_up, 0);
        assert_eq!(
            fs::read(ext.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN")).unwrap(),
            b"internal-updated-older-clock"
        );
    }

    #[test]
    fn savedata_case_normalization_and_collision_fail_closed() {
        let dir = TestDir::new("psp-memstick-case");
        let ext = dir.join("roms/psp");
        let saves = dir.join("data/saves/0123456789abcdef");
        fs::create_dir_all(&saves).unwrap();

        // 1. Different case across ext vs internal refers to the SAME logical slot: newer local
        // save must NOT be blindly overwritten via the None branch!
        write_at(
            &ext.join("PSP/SAVEDATA/ulus101600000/data.bin"),
            b"older-ext-lower",
            1_700_070_000,
        );
        write_at(
            &saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"),
            b"newer-int-upper",
            1_700_070_500,
        );
        let bridge = PspMemstickBridge::new(ext.clone(), saves.clone());
        let r_in = bridge.sync_in();
        assert_eq!(r_in.savedata_copied_in, 0);
        assert_eq!(r_in.savedata_kept_local, 1);
        assert!(
            !saves.join("PSP/SAVEDATA/ulus101600000").exists(),
            "must not duplicate a slot under a second case variant"
        );
        assert_eq!(
            fs::read(saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN")).unwrap(),
            b"newer-int-upper"
        );

        // 2. Duplicate case variants inside the SAME directory (DATA.BIN and data.bin) -> fail closed!
        write_at(
            &ext.join("PSP/SAVEDATA/ULUS999990000/DATA.BIN"),
            b"ext-upper",
            1_700_071_000,
        );
        write_at(
            &ext.join("PSP/SAVEDATA/ULUS999990000/data.bin"),
            b"ext-lower",
            1_700_071_000,
        );
        write_at(
            &saves.join("PSP/SAVEDATA/ULUS999990000/DATA.BIN"),
            b"safe-local",
            1_700_070_100,
        );
        let r_col = bridge.sync_in();
        assert!(r_col.savedata_errors >= 1, "case collision must be reported as an error");
        assert_eq!(
            fs::read(saves.join("PSP/SAVEDATA/ULUS999990000/DATA.BIN")).unwrap(),
            b"safe-local",
            "colliding source slot must never overwrite local save"
        );

        // 3. Duplicate case variants in PLUGINS -> fail closed, no stale deletions!
        write_at(&ext.join("PSP/PLUGINS/Good/ok.prx"), b"ok-v1", 1_700_072_000);
        write_at(&ext.join("PSP/PLUGINS/Keep/keep.prx"), b"keep-v1", 1_700_072_000);
        let _ = bridge.sync_in();
        assert!(saves.join("PSP/PLUGINS/Keep/keep.prx").is_file());
        // Introduce case collision in PLUGINS and remove Keep from external -> cleanup MUST NOT delete Keep!
        write_at(&ext.join("PSP/PLUGINS/Good/OK.PRX"), b"collide", 1_700_072_100);
        fs::remove_dir_all(ext.join("PSP/PLUGINS/Keep")).unwrap();
        let r_plug = bridge.sync_in();
        assert!(r_plug.plugins.errors >= 1);
        assert_eq!(r_plug.plugins.removed, 0, "cleanup must be fail-closed on case collision");
        assert!(
            saves.join("PSP/PLUGINS/Keep/keep.prx").is_file(),
            "existing mirrored plugin must not be deleted when source scan had a collision"
        );
    }

    #[test]
    fn truncated_or_errored_scans_are_strictly_fail_closed() {
        let dir = TestDir::new("psp-memstick-truncated");
        let ext = dir.join("roms/psp");
        let saves = dir.join("data/saves/0123456789abcdef");
        fs::create_dir_all(&saves).unwrap();

        let bridge = PspMemstickBridge::new(ext.clone(), saves.clone());

        // 1. Truncated PLUGINS scan (hits file limit) -> MUST NOT delete stale mirrored files!
        write_at(&ext.join("PSP/PLUGINS/A/1.prx"), b"1", 1_700_080_000);
        write_at(&ext.join("PSP/PLUGINS/B/2.prx"), b"2", 1_700_080_000);
        write_at(&saves.join("PSP/PLUGINS/Old/keepme.prx"), b"keep", 1_700_080_000);
        let r_trunc_plug = bridge.sync_in_with_limits(1, MAX_SAVEDATA_FILES);
        assert!(r_trunc_plug.plugins.errors >= 1);
        assert_eq!(r_trunc_plug.plugins.removed, 0, "truncated mirror scan must never delete");
        assert!(
            saves.join("PSP/PLUGINS/Old/keepme.prx").is_file(),
            "existing mirrored plugin must survive a truncated source scan"
        );

        // 2. Truncated destination SAVEDATA scan (real limit or small limit) -> MUST NOT blindly
        // overwrite an unscanned destination slot via the None branch!
        // Slot A fills the limit (1 file), Slot Z already exists locally with a NEWER save,
        // and external has an OLDER Slot Z.
        write_at(&saves.join("PSP/SAVEDATA/SLOT_A/DATA.BIN"), b"slot-a", 1_700_081_000);
        write_at(&saves.join("PSP/SAVEDATA/SLOT_Z/DATA.BIN"), b"newer-local-z", 1_700_081_900);
        write_at(&ext.join("PSP/SAVEDATA/SLOT_Z/DATA.BIN"), b"older-ext-z", 1_700_081_000);

        let r_trunc_save = bridge.sync_in_with_limits(MAX_MIRROR_FILES, 1);
        assert!(r_trunc_save.savedata_errors >= 1);
        assert_eq!(r_trunc_save.savedata_copied_in, 0, "incomplete dst scan must refuse None overwrites");
        assert_eq!(
            fs::read(saves.join("PSP/SAVEDATA/SLOT_Z/DATA.BIN")).unwrap(),
            b"newer-local-z",
            "unscanned destination slot must never be overwritten when scan hit the file limit"
        );

        // 3. Also prove the real default 4096 file limit triggers fail-closed on destination SAVEDATA!
        let dir_real = TestDir::new("psp-memstick-4096");
        let ext4 = dir_real.join("roms/psp");
        let saves4 = dir_real.join("data/saves/0123456789abcdef");
        let filler_dir = saves4.join("PSP/SAVEDATA/AAA_FILLER");
        fs::create_dir_all(&filler_dir).unwrap();
        for i in 0..MAX_SAVEDATA_FILES {
            fs::write(filler_dir.join(format!("f{i:04}.bin")), b"x").unwrap();
        }
        write_at(&saves4.join("PSP/SAVEDATA/ZZZ_TARGET/DATA.BIN"), b"precious-local", 1_700_082_900);
        write_at(&ext4.join("PSP/SAVEDATA/ZZZ_TARGET/DATA.BIN"), b"older-ext", 1_700_082_000);

        let bridge4 = PspMemstickBridge::new(ext4, saves4.clone());
        let r4 = bridge4.sync_in();
        assert!(r4.savedata_errors >= 1);
        assert_eq!(r4.savedata_copied_in, 0);
        assert_eq!(
            fs::read(saves4.join("PSP/SAVEDATA/ZZZ_TARGET/DATA.BIN")).unwrap(),
            b"precious-local",
            "4096-file limit truncation must block None-branch overwrite of ZZZ_TARGET"
        );

        // 4. Unreadable subdirectory in PLUGINS (non-root) -> fail-closed: zero deletions!
        {
            use std::os::unix::fs::PermissionsExt;
            struct RestorePerms(PathBuf);
            impl Drop for RestorePerms {
                fn drop(&mut self) {
                    fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755)).ok();
                }
            }
            // SAFETY: geteuid has no preconditions.
            if unsafe { libc::geteuid() } != 0 {
                let dir_io = TestDir::new("psp-memstick-io-err");
                let ext_io = dir_io.join("roms/psp");
                let saves_io = dir_io.join("data/saves/0123456789abcdef");
                write_at(&ext_io.join("PSP/PLUGINS/Blocked/a.prx"), b"a", 1_700_083_000);
                write_at(&saves_io.join("PSP/PLUGINS/Existing/keep.prx"), b"keep", 1_700_083_000);
                let blocked_dir = ext_io.join("PSP/PLUGINS/Blocked");
                fs::set_permissions(&blocked_dir, fs::Permissions::from_mode(0o000)).unwrap();
                let _guard = RestorePerms(blocked_dir);
                let b_io = PspMemstickBridge::new(ext_io, saves_io.clone());
                let r_io = b_io.sync_in();
                assert!(r_io.plugins.errors >= 1);
                assert_eq!(r_io.plugins.removed, 0, "I/O error in source mirror scan must not delete existing mirrored files");
                assert!(saves_io.join("PSP/PLUGINS/Existing/keep.prx").is_file());
            }
        }
    }

    #[test]
    fn hash_and_copy_use_the_same_open_fd_and_stream_multi_chunk_textures() {
        use std::os::unix::fs::symlink;

        let dir = TestDir::new("psp-memstick-fd-toctou");
        let ext = dir.join("roms/psp");
        let saves = dir.join("data/saves/0123456789abcdef");
        let outside = dir.join("outside.bin");
        fs::create_dir_all(&saves).unwrap();
        write_at(&outside, b"OUTSIDE-SECRET-PAYLOAD", 1_700_090_000);
        write_at(
            &ext.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"),
            b"authentic-hashed-bytes",
            1_700_090_000,
        );

        // Scan and hash slot (keeps pinned File FD open for this slot).
        let ext_root_fd = DirFd::open_root_allow_mount(&ext).unwrap();
        let ext_psp_fd = ext_root_fd.open_subdir(OsStr::new("PSP")).unwrap();
        let int_root_fd = DirFd::open_root_allow_mount(&saves).unwrap();
        let (int_sd_fd, _) = int_root_fd.ensure_rel_dir(Path::new("PSP/SAVEDATA")).unwrap();

        let SavedataScanOutcome::Present(mut scan) = scan_savedata_slots(&ext_psp_fd, MAX_SAVEDATA_FILES) else {
            panic!("expected scanned slot");
        };
        let Some(SlotState::Valid(mut slot)) = scan.slots.remove("ulus101600000") else {
            panic!("expected valid slot");
        };

        // Swap the source file on disk with a symlink to outside secret AFTER hashing, BEFORE copying!
        fs::remove_file(ext.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN")).unwrap();
        symlink(&outside, ext.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN")).unwrap();

        // Copying reads from the already-opened pinned File FD, never re-opening the swapped symlink.
        install_slot_atomic(&mut slot, &int_sd_fd, &int_root_fd, None).unwrap();
        assert_eq!(
            fs::read(saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN")).unwrap(),
            b"authentic-hashed-bytes",
            "copy must read from the exact File FD that was hashed"
        );

        // Streamed multi-chunk texture pack (> 3 * 64 KiB buffer) copies intact via fixed buffer.
        let big_tex: Vec<u8> = (0..(STREAM_BUF_BYTES * 3 + 123)).map(|i| (i % 251) as u8).collect();
        write_at(
            &ext.join("PSP/TEXTURES/ULUS10160/hd_pack.bin"),
            &big_tex,
            1_700_090_100,
        );
        let bridge = PspMemstickBridge::new(ext, saves.clone());
        let r = bridge.sync_in();
        assert_eq!(r.textures.copied, 1);
        assert!(r.has_textures);
        assert_eq!(fs::read(saves.join("PSP/TEXTURES/ULUS10160/hd_pack.bin")).unwrap(), big_tex);
    }

    #[test]
    fn savedata_conflict_protection_newer_wins_and_older_never_overwrites() {
        let dir = TestDir::new("psp-memstick-conflict");
        let ext = dir.join("roms/psp");
        let saves = dir.join("data/saves/0123456789abcdef");
        fs::create_dir_all(&saves).unwrap();

        let bridge = PspMemstickBridge::new(ext.clone(), saves.clone());

        // Case 1: No baseline yet — local save is newer than external save.
        write_at(
            &ext.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"),
            b"older-external",
            1_700_010_000,
        );
        write_at(
            &saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"),
            b"newer-local",
            1_700_010_500,
        );

        let r_in = bridge.sync_in();
        assert_eq!(r_in.savedata_copied_in, 0);
        assert_eq!(r_in.savedata_kept_local, 1);
        assert_eq!(
            fs::read(saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN")).unwrap(),
            b"newer-local",
            "older external save must never overwrite newer local save"
        );

        // Case 2: No baseline — external is newer than local. sync_in backs up losing local & updates.
        write_at(
            &ext.join("PSP/SAVEDATA/ULUS101600001/DATA.BIN"),
            b"newer-external",
            1_700_011_000,
        );
        write_at(
            &saves.join("PSP/SAVEDATA/ULUS101600001/DATA.BIN"),
            b"older-local",
            1_700_010_100,
        );

        let r_in2 = bridge.sync_in();
        assert_eq!(r_in2.savedata_copied_in, 1);
        assert_eq!(r_in2.savedata_conflicts_backed_up, 1);
        assert_eq!(
            fs::read(saves.join("PSP/SAVEDATA/ULUS101600001/DATA.BIN")).unwrap(),
            b"newer-external"
        );
        assert!(
            conflict_dirs(&saves).iter().any(|b| fs::read(b.join("DATA.BIN")).ok().as_deref() == Some(b"older-local")),
            "losing local copy must be preserved in conflict archive"
        );

        // Case 3: External becomes newer while game is running -> sync_out keeps external.
        write_at(
            &ext.join("PSP/SAVEDATA/ULUS101600001/DATA.BIN"),
            b"even-newer-external",
            1_700_012_000,
        );
        write_at(
            &saves.join("PSP/SAVEDATA/ULUS101600001/DATA.BIN"),
            b"older-local-edit",
            1_700_011_500,
        );

        let r_out = bridge.sync_out();
        assert_eq!(r_out.savedata_kept_external, 1);
        assert_eq!(
            fs::read(ext.join("PSP/SAVEDATA/ULUS101600001/DATA.BIN")).unwrap(),
            b"even-newer-external",
            "older local save must never overwrite newer external save"
        );

        // Case 4: Equal mtime with different bytes and no baseline -> conservative hold on both sides.
        write_at(
            &ext.join("PSP/SAVEDATA/ULUS101600002/DATA.BIN"),
            b"ext-tie",
            1_700_015_000,
        );
        write_at(
            &saves.join("PSP/SAVEDATA/ULUS101600002/DATA.BIN"),
            b"int-tie",
            1_700_015_000,
        );
        let r_tie_in = bridge.sync_in();
        assert!(r_tie_in.savedata_kept_local >= 1);
        assert_eq!(
            fs::read(saves.join("PSP/SAVEDATA/ULUS101600002/DATA.BIN")).unwrap(),
            b"int-tie"
        );
        let r_tie_out = bridge.sync_out();
        assert!(r_tie_out.savedata_kept_external >= 1);
        assert_eq!(
            fs::read(ext.join("PSP/SAVEDATA/ULUS101600002/DATA.BIN")).unwrap(),
            b"ext-tie"
        );
    }

    #[test]
    fn savedata_is_never_deleted_when_one_side_is_empty_or_missing() {
        let dir = TestDir::new("psp-memstick-no-delete");
        let ext = dir.join("roms/psp");
        let saves = dir.join("data/saves/0123456789abcdef");
        fs::create_dir_all(ext.join("PSP/SAVEDATA")).unwrap();
        fs::create_dir_all(&saves).unwrap();

        write_at(
            &saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"),
            b"local-only-save",
            1_700_020_000,
        );

        let bridge = PspMemstickBridge::new(ext.clone(), saves.clone());
        let r_in = bridge.sync_in();
        assert_eq!(r_in.savedata_copied_in, 0);
        assert_eq!(
            fs::read(saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN")).unwrap(),
            b"local-only-save"
        );

        fs::remove_dir_all(ext.join("PSP/SAVEDATA")).unwrap();
        let _ = bridge.sync_in();
        assert_eq!(
            fs::read(saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN")).unwrap(),
            b"local-only-save"
        );

        write_at(
            &ext.join("PSP/SAVEDATA/ULUS109990000/DATA.BIN"),
            b"external-only-save",
            1_700_020_100,
        );
        fs::remove_dir_all(saves.join("PSP/SAVEDATA")).unwrap();
        fs::create_dir_all(saves.join("PSP/SAVEDATA")).unwrap();
        let r_out = bridge.sync_out();
        assert_eq!(r_out.savedata_copied_out, 0);
        assert_eq!(
            fs::read(ext.join("PSP/SAVEDATA/ULUS109990000/DATA.BIN")).unwrap(),
            b"external-only-save"
        );
    }

    #[test]
    fn readonly_external_storage_does_not_fail_or_lose_local_saves() {
        let dir = TestDir::new("psp-memstick-readonly");
        let ext = dir.join("roms/psp");
        let saves = dir.join("data/saves/0123456789abcdef");
        fs::create_dir_all(ext.join("PSP/SAVEDATA")).unwrap();
        fs::create_dir_all(&saves).unwrap();

        write_at(
            &saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"),
            b"precious-local-save",
            1_700_030_000,
        );

        let bridge = PspMemstickBridge::new(ext.clone(), saves.clone());

        {
            use std::os::unix::fs::PermissionsExt;
            struct RestorePerms(PathBuf);
            impl Drop for RestorePerms {
                fn drop(&mut self) {
                    fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755)).ok();
                }
            }
            // SAFETY: geteuid has no preconditions.
            if unsafe { libc::geteuid() } != 0 {
                let ro_dir = ext.join("PSP/SAVEDATA");
                fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();
                let _guard = RestorePerms(ro_dir.clone());

                let r_out = bridge.sync_out();
                assert!(r_out.external_read_only, "must detect read-only external target: {r_out:?}");
                assert_eq!(r_out.savedata_copied_out, 0);
                assert_eq!(r_out.savedata_skipped_readonly, 1);
                assert_eq!(
                    fs::read(saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN")).unwrap(),
                    b"precious-local-save",
                    "local save must remain completely untouched"
                );
                let int_root_fd = DirFd::open_root_allow_mount(&saves).unwrap();
                assert!(load_manifest_fd(&int_root_fd).slots.is_empty());
            }
        }

        let ext2 = dir.join("roms/psp-file");
        fs::create_dir_all(&ext2).unwrap();
        fs::write(ext2.join("PSP"), b"not-a-dir").unwrap();
        let bridge2 = PspMemstickBridge::new(ext2, saves.clone());
        let r_out2 = bridge2.sync_out();
        assert!(r_out2.external_read_only);
        assert_eq!(r_out2.savedata_copied_out, 0);
        assert_eq!(
            fs::read(saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN")).unwrap(),
            b"precious-local-save"
        );
    }

    #[test]
    fn symlink_escapes_are_rejected_across_plugins_textures_savedata_and_parent_swaps() {
        use std::os::unix::fs::symlink;

        let dir = TestDir::new("psp-memstick-symlinks");
        let outside = dir.join("outside-secret");
        fs::create_dir_all(&outside).unwrap();
        let secret_file = outside.join("secret.txt");
        write_at(&secret_file, b"top-secret-data", 1_700_040_000);

        let ext = dir.join("roms/psp");
        let saves = dir.join("data/saves/0123456789abcdef");
        fs::create_dir_all(ext.join("PSP/PLUGINS/Good")).unwrap();
        fs::create_dir_all(ext.join("PSP/TEXTURES")).unwrap();
        fs::create_dir_all(ext.join("PSP/SAVEDATA/ULUS101600000")).unwrap();
        fs::create_dir_all(&saves).unwrap();

        write_at(&ext.join("PSP/PLUGINS/Good/ok.prx"), b"ok-plugin", 1_700_040_000);
        symlink(&secret_file, ext.join("PSP/PLUGINS/Good/escape.prx")).unwrap();
        symlink(&outside, ext.join("PSP/TEXTURES/ULUS10160")).unwrap();
        symlink(&secret_file, ext.join("PSP/SAVEDATA/ULUS101600000/ESCAPE.BIN")).unwrap();

        let bridge = PspMemstickBridge::new(ext.clone(), saves.clone());
        let r_in = bridge.sync_in();
        assert_eq!(r_in.plugins.copied, 1);
        assert_eq!(r_in.plugins.symlinks_skipped, 1);
        assert!(!saves.join("PSP/PLUGINS/Good/escape.prx").exists());

        assert_eq!(r_in.textures.copied, 0);
        assert_eq!(r_in.textures.symlinks_skipped, 1);
        assert!(!r_in.has_textures, "symlinked texture dir must not count as real textures");
        assert!(!saves.join("PSP/TEXTURES/ULUS10160").exists());

        assert_eq!(r_in.savedata_copied_in, 0);
        assert_eq!(r_in.savedata_symlinks_skipped, 1);
        assert!(!saves.join("PSP/SAVEDATA/ULUS101600000/ESCAPE.BIN").exists());

        // Symlinked destination inside external SAVEDATA must never be overwritten on sync_out.
        write_at(
            &saves.join("PSP/SAVEDATA/ULUS101600000/ESCAPE.BIN"),
            b"overwritten-bytes",
            1_700_041_000,
        );
        let r_out = bridge.sync_out();
        assert_eq!(r_out.savedata_copied_out, 0);
        assert_eq!(
            fs::read(&secret_file).unwrap(),
            b"top-secret-data",
            "sync_out must never write through a destination symlink"
        );

        // Symlinked PSP root itself must be refused by discover(), sync_in(), and sync_out()
        // even when swapped after construction (no redirection into outside directory).
        let ext_sym = dir.join("roms/psp-sym");
        fs::create_dir_all(&ext_sym).unwrap();
        symlink(&outside, ext_sym.join("PSP")).unwrap();
        assert_eq!(
            PspMemstickBridge::discover(&[ext_sym.join("Game.iso").as_path()], &saves),
            None,
            "symlinked PSP directory must not be accepted as a memory stick"
        );
        let bridge_swapped = PspMemstickBridge::new(ext_sym.clone(), saves.clone());
        let r_swap_in = bridge_swapped.sync_in();
        assert!(r_swap_in.plugins.symlinks_skipped >= 1 && r_swap_in.savedata_symlinks_skipped >= 1);
        assert!(
            saves.join("PSP/PLUGINS/Good/ok.prx").is_file(),
            "swapped symlinked PSP root must never delete existing mirrored plugins"
        );
        let r_swap_out = bridge_swapped.sync_out();
        assert!(r_swap_out.savedata_symlinks_skipped >= 1);
        assert_eq!(r_swap_out.savedata_copied_out, 0);
        assert!(!outside.join("SAVEDATA").exists());

        // Symlinked internal PSP directory must also be refused by sync_in (no writes through it).
        let saves_sym = dir.join("data/saves/fedcba9876543210");
        fs::create_dir_all(&saves_sym).unwrap();
        symlink(&outside, saves_sym.join("PSP")).unwrap();
        let bridge_int_sym = PspMemstickBridge::new(ext, saves_sym);
        let r_int_sym = bridge_int_sym.sync_in();
        assert!(r_int_sym.plugins.symlinks_skipped >= 1);
        assert!(!outside.join("PLUGINS").exists());
        assert!(!outside.join("SAVEDATA").exists());
    }

    #[test]
    fn save_transfer_and_save_copy_exclude_mirrored_plugins_textures_manifest_and_conflicts() {
        let dir = TestDir::new("psp-memstick-backup-exclude");
        let data = dir.join("data");
        let key = "0123456789abcdef";
        let saves = data.join("saves").join(key);
        let ext = dir.join("roms/psp");
        fs::create_dir_all(&saves).unwrap();

        write_at(&ext.join("PSP/PLUGINS/Fix/fix.prx"), b"plugin-bytes", 1_700_050_000);
        write_at(&ext.join("PSP/TEXTURES/ULUS10160/textures.zip"), b"huge-textures", 1_700_050_000);
        write_at(&ext.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"), b"newer-ext-save", 1_700_050_200);
        write_at(&saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"), b"older-local-save", 1_700_050_100);

        let bridge = PspMemstickBridge::new(ext, saves.clone());
        let r = bridge.sync_in();
        assert_eq!(r.plugins.copied, 1);
        assert_eq!(r.textures.copied, 1);
        assert_eq!(r.savedata_copied_in, 1);
        assert_eq!(r.savedata_conflicts_backed_up, 1);
        assert_eq!(conflict_dirs(&saves).len(), 1);

        let plan = crate::save_transfer::export_plan(&data, &[], 1_700_050_300);
        let names: Vec<&str> = plan.files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            vec![format!("saves/{key}/PSP/SAVEDATA/ULUS101600000/DATA.BIN")],
            "backups must include PSP/SAVEDATA but skip mirrored PLUGINS, TEXTURES, manifest, and conflict copies"
        );

        fs::remove_dir_all(saves.join("PSP/SAVEDATA")).unwrap();
        assert_eq!(crate::save_transfer::games_with_saves(&data), 0);
        assert!(crate::save_copy::keys_with_files(&data).is_empty());
    }

    #[test]
    fn file_source_rule_psp_memstick_manifest_and_files() {
        let dir = TestDir::new("psp-memstick-faults");
        let ext = dir.join("roms/psp");
        let saves = dir.join("data/saves/0123456789abcdef");
        fs::create_dir_all(&saves).unwrap();

        write_at(&ext.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN"), b"save-ext", 1_700_060_000);
        let bridge = PspMemstickBridge::new(ext.clone(), saves.clone());
        bridge.sync_in();
        let seed = fs::read(saves.join(MANIFEST_NAME)).unwrap();
        let int_root_fd = DirFd::open_root_allow_mount(&saves).unwrap();

        for (label, bytes) in crate::file_faults::faults(&seed) {
            match bytes {
                Some(data) => fs::write(saves.join(MANIFEST_NAME), &data).unwrap(),
                None => {
                    fs::remove_file(saves.join(MANIFEST_NAME)).ok();
                }
            }
            let loaded = load_manifest_fd(&int_root_fd);
            assert!(
                loaded.format == 0 || loaded.format == MANIFEST_FORMAT,
                "fault {label}: manifest load must stay valid or fall back cleanly"
            );
            let _ = bridge.sync_in();
            let _ = bridge.sync_out();
            assert_eq!(
                fs::read(saves.join("PSP/SAVEDATA/ULUS101600000/DATA.BIN")).unwrap(),
                b"save-ext",
                "fault {label}: save data must never be lost"
            );
        }
    }
}
