//! Updates from the card, for handhelds without Wi-Fi (the RG28XX, the R36S and its clones) or with Wi-Fi off or broken
//! (docs/user/updates.md "No Wi-Fi? Update from the card", docs/UPDATE-CHANNEL.md "The update file").
//!
//! The release page has one update file per kind of card, `pocket-ui-update-<version>-<rocknix|trimui|darkos>.zip`
//! (`scripts/make-card-update.py`): the channel's own signed `update.json` and `update.json.sig`, the app's tarball that
//! list names, and for the Brick and dArkOS the component packages it needs (`assets/`), all stored as they are (no
//! compression). Nothing new is trusted: the list's signature with the store key, then every file by the size and SHA-256
//! the signed list (or the signed tarball's `asset-packages.json`) gives, then the very install a Wi-Fi update runs
//! (`update::install_app`, `update::install`), whose download step takes its file from here instead of a server
//! (`from_bundle`). A folder of the same name holding those files counts the same: a Mac unpacks a downloaded zip by
//! itself.
//!
//! Where it is looked for (`places_for`): `<roms>/pocket-ui/updates/` and `<roms>/pocket-ui/` first (plus
//! `/storage/pocket-ui/updates/` and `/storage/pocket-ui/` on Linux for SSH users), then the legacy locations for
//! backwards compatibility. On a ROCKNIX card that covers `/storage/roms`, `/storage/games-external` (the RG28XX's GAMES
//! drive or a games card in the second slot) and `/flash`; on the Brick the card's `Roms/pocket-ui/`, `pocket-ui/` and
//! card root; on dArkOS the port's own folder (`ports/pocket-ui/updates/` and `ports/pocket-ui/`, visible inside the
//! chroot on both `/roms` and second-card `/roms2` setups) plus single-card `/roms` (`EASYROMS`) paths.
//!
//! The file is deleted after a good install (`remove_used`; of an unpacked folder only the package's own files, and the
//! folder only when nothing else is in it; `/flash` is mounted read-only, so it is mounted writable for that
//! moment). If that fails, nothing loops: a file whose version is not newer is passed over in silence.

use std::cell::RefCell;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use super::{Cancel, Manifest, Release};

/// The start of the update file's name (and of a folder made by unpacking it), in any case.
pub const PREFIX: &str = "pocket-ui-update";
/// The tidy non-ROM subfolder inside a games folder (`roms/pocket-ui/`).
pub const POCKET_UI_DIR: &str = "pocket-ui";
/// The offline update subfolder inside `pocket-ui/` (`roms/pocket-ui/updates/`).
pub const UPDATES_SUBDIR: &str = "updates";
/// Linux SSH location for non-ROM files on the storage partition.
const SSH_POCKET_UI_DIR: &str = "/storage/pocket-ui";

pub const INCOMPLETE: &str = "The update file on the card is incomplete or damaged. Copy it onto the card again. Nothing was installed.";
pub const NOT_SIGNED: &str = "The update file on the card isn't signed by us. Nothing was installed.";
pub const OTHER_TARGET: &str = "The update file on the card is for another kind of handheld. Get the one for this handheld at pocketui.xyz/install. Nothing was installed.";
pub const NOTHING: &str = "No update file on the card. Put the update file from pocketui.xyz/install on the card, then look again.";
/// [`NOTHING`] after a check that found no network, on a handheld with Wi-Fi: the check never reached the internet, and
/// Wi-Fi is the first way on (`App::card_update_looked`).
pub const NOTHING_OFFLINE: &str = "Not connected to Wi-Fi, and no update file on the card. Connect in Settings › Connections › Wi-Fi, or put the update file from pocketui.xyz/install on the card.";
pub const NEEDS_MORE: &str = "This update needs files that aren't in the update file on the card. Get the newest update file, or update over Wi-Fi. Nothing was installed.";
/// [`NEEDS_MORE`] on a handheld without Wi-Fi (`device::no_wifi_chip`): the card is the only way there.
pub const NEEDS_MORE_NO_WIFI: &str = "This update needs files that aren't in the update file on the card. Get the newest update file from pocketui.xyz/install. Nothing was installed.";

/// What an update file that lacks a component says, on a handheld with (`no_chip` false) or without Wi-Fi.
pub fn needs_more(no_chip: bool) -> &'static str {
    if no_chip { NEEDS_MORE_NO_WIFI } else { NEEDS_MORE }
}

/// "The update on the card (0.4.2) isn't newer than this pocket-ui."
pub fn not_newer(version: &str) -> String {
    format!("The update on the card ({version}) isn't newer than this pocket-ui. Nothing was changed.")
}

/// The question on the shelf when a newer update lies on the card.
pub fn found(version: &str) -> String {
    format!("Update to pocket-ui {version} found on the card. Your games and settings stay.")
}

/// The notice's last line for [`found`].
pub const FOUND_ACTIONS: &str = "Press A to install it, B to close.";

/// Which card's channel a list belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target { Rocknix, Brick, Darkos, Baseos }

impl Target {
    /// This build on this card.
    pub fn here() -> Target {
        #[cfg(feature = "brick")]
        {
            if crate::darkos::host() { return Target::Darkos; }
            // BaseOS also names its card folder in POCKETUI_BRICK_CARD; its list is its own (`baseos-h700`).
            if crate::baseos::host() { return Target::Baseos; }
            if super::brick_card().is_some() { return Target::Brick; }
        }
        Target::Rocknix
    }

    /// The last part of the update file's name.
    pub fn file_part(self) -> &'static str {
        match self { Target::Rocknix => "rocknix", Target::Brick => "trimui", Target::Darkos => "darkos", Target::Baseos => "baseos" }
    }
}

/// Read from the signed list itself: dArkOS's and BaseOS's name their target, the Brick's app is the card folder's tarball, ROCKNIX's
/// the aarch64 one (docs/UPDATE-CHANNEL.md "Layout").
fn target_of(json: &[u8], manifest: &Manifest) -> Option<Target> {
    let value: serde_json::Value = serde_json::from_slice(json).ok()?;
    match value.get("target") {
        Some(t) if t.as_str() == Some("darkos-port") && manifest.os.is_none() => return Some(Target::Darkos),
        Some(t) if t.as_str() == Some("baseos-h700") && manifest.os.is_none() => return Some(Target::Baseos),
        Some(_) => return None,
        None => {}
    }
    let name = manifest.app.as_ref()?.url.rsplit('/').next()?.to_string();
    if name.starts_with("pocket-ui-brick-") { Some(Target::Brick) }
    else if name.starts_with("pocket-ui-") && name.ends_with("-aarch64.tar.gz") { Some(Target::Rocknix) }
    else { None }
}

/// Splits `dir` into an anchor path and trailing managed segments (`pocket-ui`, `updates`, or an unpacked update
/// folder and its `assets` child) that must each be traversed with `O_DIRECTORY | O_NOFOLLOW`.
fn split_managed_dir(dir: &Path) -> std::io::Result<(PathBuf, Vec<std::ffi::OsString>)> {
    use std::path::Component;
    let comps: Vec<Component<'_>> = dir.components().collect();
    if comps.is_empty() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let window_start = comps.len().saturating_sub(4);
    let split = (window_start..comps.len()).find(|&i| {
        matches!(comps[i], Component::Normal(seg) if {
            let low = seg.to_string_lossy().to_lowercase();
            low == POCKET_UI_DIR || low == UPDATES_SUBDIR || low.starts_with(PREFIX)
        })
    });
    let Some(split) = split else {
        return Ok((dir.to_path_buf(), Vec::new()));
    };
    let mut base = PathBuf::new();
    for c in &comps[..split] {
        base.push(c.as_os_str());
    }
    if base.as_os_str().is_empty() {
        base.push(".");
    }
    let mut tail = Vec::with_capacity(comps.len() - split);
    for c in &comps[split..] {
        match c {
            Component::Normal(seg) => tail.push(seg.to_os_string()),
            _ => return Err(std::io::ErrorKind::InvalidInput.into()),
        }
    }
    Ok((base, tail))
}

fn c_name(name: &std::ffi::OsStr) -> std::io::Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.contains(&b'/') {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    std::ffi::CString::new(bytes).map_err(|_| std::io::ErrorKind::InvalidInput.into())
}

fn open_dir_at(parent: &std::fs::File, name: &std::ffi::OsStr) -> std::io::Result<std::fs::File> {
    use std::os::unix::io::{AsRawFd, FromRawFd};
    let cname = c_name(name)?;
    // SAFETY: parent is an open directory FD; O_DIRECTORY | O_NOFOLLOW refuses symlinks and non-directories.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            cname.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: fd is a newly opened owned descriptor.
    Ok(unsafe { std::fs::File::from_raw_fd(fd) })
}

fn open_managed_dir(dir: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let (base, tail) = split_managed_dir(dir)?;
    let mut cur = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&base)?;
    for seg in &tail {
        cur = open_dir_at(&cur, seg)?;
    }
    Ok(cur)
}

fn open_file_at(parent: &std::fs::File, name: &std::ffi::OsStr) -> std::io::Result<std::fs::File> {
    use std::os::unix::io::{AsRawFd, FromRawFd};
    let cname = c_name(name)?;
    // SAFETY: parent is an open directory FD; O_NOFOLLOW refuses symlinks and O_NONBLOCK prevents FIFO stalls.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            cname.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: fd is a newly opened owned descriptor.
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    if !file.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}

fn lstat_at(parent: &std::fs::File, name: &std::ffi::OsStr) -> std::io::Result<libc::stat> {
    use std::os::unix::io::AsRawFd;
    let cname = c_name(name)?;
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: parent is an open directory FD, cname is NUL-terminated, st is valid writable storage.
    let rc = unsafe { libc::fstatat(parent.as_raw_fd(), cname.as_ptr(), st.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
    if rc < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: fstatat succeeded and initialized st.
    Ok(unsafe { st.assume_init() })
}

fn is_reg(st: &libc::stat) -> bool {
    (st.st_mode & libc::S_IFMT) == libc::S_IFREG
}

fn is_dir(st: &libc::stat) -> bool {
    (st.st_mode & libc::S_IFMT) == libc::S_IFDIR
}

fn is_lnk(st: &libc::stat) -> bool {
    (st.st_mode & libc::S_IFMT) == libc::S_IFLNK
}

fn list_names_in_dir(dir_fd: &std::fs::File) -> std::io::Result<Vec<std::ffi::OsString>> {
    use std::ffi::{CStr, OsString};
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::io::AsRawFd;
    // SAFETY: dup clones dir_fd so fdopendir/closedir owns its own descriptor without closing dir_fd.
    let dup_fd = unsafe { libc::fcntl(dir_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if dup_fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: dup_fd is an owned open directory descriptor.
    let raw_dir = unsafe { libc::fdopendir(dup_fd) };
    if raw_dir.is_null() {
        let err = std::io::Error::last_os_error();
        // SAFETY: fdopendir failed so dup_fd is still owned by us.
        unsafe { libc::close(dup_fd) };
        return Err(err);
    }
    unsafe { libc::rewinddir(raw_dir) };
    let mut out = Vec::new();
    loop {
        // SAFETY: raw_dir is a valid DIR* stream.
        let entry = unsafe { libc::readdir(raw_dir) };
        if entry.is_null() {
            break;
        }
        // SAFETY: d_name is NUL-terminated within the dirent buffer returned by readdir.
        let bytes = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()).to_bytes().to_vec() };
        if bytes == b"." || bytes == b".." {
            continue;
        }
        out.push(OsString::from_vec(bytes));
    }
    // SAFETY: closes both raw_dir and dup_fd.
    unsafe { libc::closedir(raw_dir) };
    Ok(out)
}

fn sha256_file_at(dir_fd: &std::fs::File, name: &std::ffi::OsStr) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    let mut f = open_file_at(dir_fd, name)?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn unlink_reg_at(parent: &std::fs::File, name: &std::ffi::OsStr) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;
    match lstat_at(parent, name) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
        Ok(st) if !is_reg(&st) => return Err(std::io::Error::from_raw_os_error(libc::ELOOP)),
        Ok(_) => {}
    }
    let cname = c_name(name)?;
    // SAFETY: parent is an open directory FD and cname is a verified non-symlink regular file name.
    let rc = unsafe { libc::unlinkat(parent.as_raw_fd(), cname.as_ptr(), 0) };
    if rc < 0 {
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::NotFound {
            return Err(err);
        }
    }
    Ok(())
}

fn rmdir_at(parent: &std::fs::File, name: &std::ffi::OsStr) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;
    let cname = c_name(name)?;
    // SAFETY: parent is an open directory FD; AT_REMOVEDIR fails on non-empty dirs and symlinks.
    let rc = unsafe { libc::unlinkat(parent.as_raw_fd(), cname.as_ptr(), libc::AT_REMOVEDIR) };
    if rc < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn fsync_fd(dir_fd: &std::fs::File) {
    use std::os::unix::io::AsRawFd;
    // SAFETY: dir_fd is an open descriptor.
    unsafe {
        let _ = libc::fsync(dir_fd.as_raw_fd());
    }
}

/// One file of an update file: in a zip `at` bytes into it, in a folder a file of its own.
#[derive(Clone, Debug)]
struct Entry { name: String, path: PathBuf, at: u64, size: u64 }

/// An update file opened: what is in it, nothing read yet.
#[derive(Clone, Debug)]
pub struct Bundle { entries: Vec<Entry> }

impl Bundle {
    pub fn open(file: &Path) -> Result<Bundle, String> {
        let (Some(parent), Some(name)) = (file.parent(), file.file_name()) else {
            return Err(INCOMPLETE.to_string());
        };
        let parent_fd = open_managed_dir(parent).map_err(|_| INCOMPLETE.to_string())?;
        let st = lstat_at(&parent_fd, name).map_err(|_| INCOMPLETE.to_string())?;
        let mut entries = Vec::new();
        if is_dir(&st) {
            let root_fd = open_dir_at(&parent_fd, name).map_err(|_| INCOMPLETE.to_string())?;
            let mut scan_folder = |dir_fd: &std::fs::File, base: &Path, prefix: &str| {
                let Ok(names) = list_names_in_dir(dir_fd) else { return };
                for raw in names {
                    let entry_name = raw.to_string_lossy().into_owned();
                    if entry_name.starts_with("._") { continue; }
                    let Ok(est) = lstat_at(dir_fd, &raw) else { continue };
                    if is_reg(&est) {
                        entries.push(Entry {
                            name: format!("{prefix}{entry_name}"),
                            path: base.join(&raw),
                            at: 0,
                            size: est.st_size.max(0) as u64,
                        });
                    }
                }
            };
            scan_folder(&root_fd, file, "");
            if let Ok(assets_fd) = open_dir_at(&root_fd, std::ffi::OsStr::new("assets")) {
                scan_folder(&assets_fd, &file.join("assets"), "assets/");
            }
        } else if is_reg(&st) {
            let mut f = open_file_at(&parent_fd, name).map_err(|_| INCOMPLETE.to_string())?;
            let list = crate::archive::stored_entries_in(&mut f).map_err(|_| INCOMPLETE.to_string())?.ok_or(INCOMPLETE)?;
            entries = list.into_iter().map(|(name, at, size)| Entry { name, path: file.to_path_buf(), at, size }).collect();
        } else {
            return Err(INCOMPLETE.to_string());
        }
        Ok(Bundle { entries })
    }

    fn entry(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.name == name)
    }

    fn reader(e: &Entry) -> std::io::Result<impl Read> {
        let (Some(parent), Some(name)) = (e.path.parent(), e.path.file_name()) else {
            return Err(std::io::ErrorKind::InvalidInput.into());
        };
        let parent_fd = open_managed_dir(parent)?;
        let mut f = open_file_at(&parent_fd, name)?;
        f.seek(SeekFrom::Start(e.at))?;
        Ok(f.take(e.size))
    }

    fn read_small(&self, name: &str, limit: u64) -> Option<Vec<u8>> {
        let e = self.entry(name).filter(|e| e.size <= limit)?;
        let mut out = Vec::new();
        Self::reader(e).ok()?.read_to_end(&mut out).ok()?;
        (out.len() as u64 == e.size).then_some(out)
    }

    fn sha256(e: &Entry) -> std::io::Result<String> {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        let mut r = Self::reader(e)?;
        let mut buf = vec![0u8; 1 << 20];
        let mut seen = 0u64;
        loop {
            let n = r.read(&mut buf)?;
            if n == 0 { break; }
            seen += n as u64;
            hash.update(&buf[..n]);
        }
        if seen != e.size { return Err(std::io::ErrorKind::UnexpectedEof.into()); }
        Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
    }

    /// The file with exactly this size and SHA-256, whatever its name: the signed hash decides, not the name.
    fn find(&self, size: u64, sha256: &str) -> Option<&Entry> {
        let want = sha256.to_lowercase();
        self.entries.iter().filter(|e| e.size == size).find(|e| Self::sha256(e).is_ok_and(|h| h == want))
    }

    /// Copies `e` to `dest` in pieces, with the progress and the cancel of a download.
    fn copy_to(e: &Entry, dest: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
        let mut r = Self::reader(e).map_err(|_| INCOMPLETE.to_string())?;
        let mut out = std::fs::File::create(dest).map_err(|_| super::CARD_WRITE.to_string())?;
        let mut buf = vec![0u8; 1 << 20];
        let mut done = 0u64;
        progress(0);
        loop {
            if cancel.is_cancelled() { return Err("Download cancelled.".into()); }
            let n = r.read(&mut buf).map_err(|_| INCOMPLETE.to_string())?;
            if n == 0 { break; }
            out.write_all(&buf[..n]).map_err(|_| super::CARD_WRITE.to_string())?;
            done += n as u64;
            progress(done);
        }
        out.flush().map_err(|_| super::CARD_WRITE.to_string())
    }
}

thread_local! {
    /// The update file the install on this thread takes its files from, and the SHA-256 of its app (`install_with`).
    static ACTIVE: RefCell<Option<(Bundle, String)>> = const { RefCell::new(None) };
    /// The files of an unpacked folder that install took, checked by their signed hash (`from`): only these go after it.
    static USED: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
    /// The component packages the install on this thread named (`note_named`): the only ones in `assets/` it owns.
    static NAMED: RefCell<std::collections::HashSet<String>> = RefCell::new(std::collections::HashSet::new());
}

/// The download step of an install from the card (`update::download_checked`): None when this thread installs from a
/// server. Else the file comes from the update file, checked by the signed size and SHA-256 like a download. An install
/// from the card never goes to a server: what the file lacks is said, not tried for minutes.
pub(super) fn from_bundle(rel: &Release, dest: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Option<Result<(), String>> {
    let (bundle, app) = ACTIVE.with(|a| a.borrow().clone())?;
    Some(from(&bundle, &app, rel, dest, cancel, progress))
}

fn from(bundle: &Bundle, app: &str, rel: &Release, dest: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    let Some(entry) = bundle.find(rel.size, &rel.sha256) else {
        // The app itself changed since the look (copied again, half): the file. A component package: the update needs more.
        return Err(if rel.sha256.eq_ignore_ascii_case(app) { INCOMPLETE } else { needs_more(crate::device::no_wifi_chip()) }.into());
    };
    cancel.set_phase(super::WorkerPhase::Downloading);
    USED.with(|u| u.borrow_mut().push(entry.path.clone()));
    let copied = Bundle::copy_to(entry, dest, cancel, progress).and_then(|()| {
        cancel.set_phase(super::WorkerPhase::CheckingDownload);
        let size = std::fs::metadata(dest).map_or(0, |m| m.len());
        let hash = crate::store::sha256_file(dest).map_err(|e| e.to_string())?;
        if size != rel.size || hash != rel.sha256.to_lowercase() { return Err(super::DAMAGED.to_string()); }
        cancel.set_phase(super::WorkerPhase::Preparing);
        Ok(())
    });
    if copied.is_err() { let _ = std::fs::remove_file(dest); }
    copied
}

/// A newer update that passed every check before the install: the signed list (only its app) and where it lies.
#[derive(Clone, Debug)]
pub struct Found {
    pub file: PathBuf,
    pub manifest: Manifest,
    /// Name, size and time of the file: the start says each file once (`App::card_update_looked`).
    pub id: String,
}

impl Found {
    pub fn version(&self) -> &str {
        self.manifest.app.as_ref().map_or("", |a| a.version.as_str())
    }
}

/// What the card holds.
#[derive(Clone, Debug)]
pub enum Look {
    Nothing,
    Offer(Found),
    System(super::system::Offer),
    /// The newest file there is this version or older (also the file of the update just installed).
    NotNewer { version: String },
    /// A file that can't be installed, and why (in the player's words).
    Refused { id: String, why: String },
}

impl Look {
    /// The line for the Updates page.
    pub fn message(&self) -> String {
        match self {
            Look::Nothing => NOTHING.into(),
            Look::System(o) => format!("Update system to BaseOS {}", super::system::short(o.version())),
            Look::Offer(found) => found_message(found.version()),
            Look::NotNewer { version } => not_newer(version),
            Look::Refused { why, .. } => why.clone(),
        }
    }
}

/// The page's line above "Install now / Later" for an update from the card.
pub fn found_message(version: &str) -> String {
    format!("Update to pocket-ui {version} found on the card.")
}

fn file_id(file: &Path) -> String {
    let st = file.parent().and_then(|p| file.file_name().map(|n| (p, n)))
        .and_then(|(p, n)| open_managed_dir(p).ok().and_then(|fd| lstat_at(&fd, n).ok()));
    let mtime = st.as_ref().map_or(0, |s| s.st_mtime.max(0) as u64);
    let size = st.as_ref().filter(|s| is_reg(s)).map_or(0, |s| s.st_size.max(0) as u64);
    format!("{}|{size}|{mtime}", file.display())
}

enum Refusal { Not(String), NotNewer(String) }

/// Every check of one update file, in the order a Wi-Fi update does them, and the app's tarball read once whole.
fn inspect(file: &Path, current: &str, release_build: bool, key: &[u8; 32], target: Target) -> Result<Found, Refusal> {
    inspect_for(file, current, release_build, key, target, crate::device::current(), Path::new(super::APP_ROOT))
}

fn inspect_for(
    file: &Path,
    current: &str,
    release_build: bool,
    key: &[u8; 32],
    target: Target,
    device: &crate::device::Device,
    app_root: &Path,
) -> Result<Found, Refusal> {
    let bundle = Bundle::open(file).map_err(Refusal::Not)?;
    let json = bundle.read_small("update.json", 1 << 20).ok_or_else(|| Refusal::Not(INCOMPLETE.into()))?;
    let sig = bundle.read_small("update.json.sig", 4096).ok_or_else(|| Refusal::Not(INCOMPLETE.into()))?;
    crate::signed_data::verify_signed(&json, &String::from_utf8_lossy(&sig), key).map_err(|_| Refusal::Not(NOT_SIGNED.into()))?;
    let mut manifest: Manifest = serde_json::from_slice(&json).map_err(|_| Refusal::Not(INCOMPLETE.into()))?;
    if manifest.format != 1 || target_of(&json, &manifest) != Some(target) {
        return Err(Refusal::Not(OTHER_TARGET.into()));
    }
    let app = manifest.app.clone().ok_or_else(|| Refusal::Not(OTHER_TARGET.into()))?;
    if !release_build {
        return Err(Refusal::Not(super::DEVELOPMENT_BUILD.into()));
    }
    // On Xbox-capable ROCKNIX handhelds, allow the same release version when the live hakuX core is
    // missing, damaged or older so a user who already upgraded (e.g. from 0.8.x) can repair from the ZIP.
    #[cfg(target_os = "linux")]
    let hakux_capable = target == Target::Rocknix && crate::hakux::supported(device);
    #[cfg(not(target_os = "linux"))]
    let hakux_capable = { let _ = (device, app_root); false };
    #[cfg(target_os = "linux")]
    let hakux_repair = hakux_capable
        && app.version == current
        && manifest.hakux.as_ref().is_some_and(|h| crate::hakux::needs_update(app_root, &h.version));
    #[cfg(not(target_os = "linux"))]
    let hakux_repair = false;
    if !super::newer(&app.version, current) && !hakux_repair {
        return Err(Refusal::NotNewer(app.version));
    }
    if bundle.find(app.size, &app.sha256).is_none() {
        return Err(Refusal::Not(INCOMPLETE.into()));
    }
    // Fail closed on Xbox-capable ROCKNIX handhelds if a needed companion hakuX archive is missing.
    #[cfg(target_os = "linux")]
    if hakux_capable {
        match manifest.hakux.as_ref() {
            Some(h) if crate::hakux::needs_update(app_root, &h.version) => {
                if bundle.find(h.size, &h.sha256).is_none() {
                    return Err(Refusal::Not(INCOMPLETE.into()));
                }
            }
            None if crate::hakux::needs_update(app_root, "") => {
                return Err(Refusal::Not(INCOMPLETE.into()));
            }
            _ => {}
        }
    }
    // Only the app (and optional hakuX package for ROCKNIX Xbox-capable devices): a system update or people's downloads are ignored.
    manifest = Manifest { format: manifest.format, app: Some(app), hakux: manifest.hakux, ..Default::default() };
    Ok(Found { file: file.to_path_buf(), manifest, id: file_id(file) })
}

/// The update files and unpacked folders directly in `dir`, refusing symlinks in managed directories (`pocket-ui`,
/// `updates`) and on candidate entries themselves.
fn candidates(dir: &Path) -> Vec<PathBuf> {
    let Ok(dir_fd) = open_managed_dir(dir) else { return Vec::new() };
    let Ok(names) = list_names_in_dir(&dir_fd) else { return Vec::new() };
    let mut out: Vec<PathBuf> = names.into_iter().filter_map(|raw| {
        let name = raw.to_string_lossy().to_lowercase();
        if !name.starts_with(PREFIX) {
            return None;
        }
        let st = lstat_at(&dir_fd, &raw).ok()?;
        if is_reg(&st) && name.ends_with(".zip") {
            return Some(dir.join(&raw));
        }
        if is_dir(&st) {
            // A folder without the signed list is none (any more): what a player kept there after an install (`remove_used`).
            let sub_fd = open_dir_at(&dir_fd, &raw).ok()?;
            let has_list = ["update.json", "update.json.sig"].iter().any(|f| {
                lstat_at(&sub_fd, std::ffi::OsStr::new(f)).is_ok_and(|s| is_reg(&s))
            });
            if has_list {
                return Some(dir.join(&raw));
            }
        }
        None
    }).collect();
    out.sort();
    out
}

fn push_unique(out: &mut Vec<PathBuf>, dir: PathBuf) {
    if !dir.as_os_str().is_empty() && !out.contains(&dir) {
        out.push(dir);
    }
}

fn push_pocket_ui_update_dirs(out: &mut Vec<PathBuf>, root: &Path) {
    let base = root.join(POCKET_UI_DIR);
    push_unique(out, base.join(UPDATES_SUBDIR));
    push_unique(out, base);
}

fn rocknix_places(storage: &Path, flash: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let roms = storage.join("roms");
    let external = storage.join("games-external");
    // Primary tidy locations first (visible from Windows/macOS on the games partition or share).
    push_pocket_ui_update_dirs(&mut out, &roms);
    push_pocket_ui_update_dirs(&mut out, &external);
    // Linux SSH option on the storage partition.
    push_pocket_ui_update_dirs(&mut out, storage);
    // Legacy locations kept as silent fallback.
    push_unique(&mut out, flash.to_path_buf());
    push_unique(&mut out, external);
    push_unique(&mut out, roms);
    out
}

/// Where a computer puts the file, for this kind of card. `card`: the Brick's or the dArkOS port's pocket-ui folder.
/// Checks `<roms>/pocket-ui/updates/` and `<roms>/pocket-ui/` first (plus `/storage/pocket-ui/{updates,}` on Linux),
/// then falls back silently to all legacy locations without duplicate entries.
pub fn places_for(target: Target, card: Option<&Path>) -> Vec<PathBuf> {
    if let Ok(list) = std::env::var("POCKETUI_CARD_PLACES") {
        let mut out = Vec::new();
        for p in std::env::split_paths(&list) {
            push_unique(&mut out, p);
        }
        return out;
    }
    let ssh = Path::new(SSH_POCKET_UI_DIR);
    match (target, card) {
        (Target::Rocknix, _) | (_, None) => rocknix_places(Path::new("/storage"), Path::new("/flash")),
        // Primary: <card_root>/Roms/pocket-ui/{updates,} and <card>/updates; SSH bonus; legacy card root and <card>.
        (Target::Brick, Some(card)) => {
            let mut out = Vec::new();
            if let Some(root) = card.parent() {
                push_pocket_ui_update_dirs(&mut out, &root.join("Roms"));
            }
            push_unique(&mut out, card.join(UPDATES_SUBDIR));
            push_unique(&mut out, ssh.join(UPDATES_SUBDIR));
            push_unique(&mut out, ssh.to_path_buf());
            if let Some(root) = card.parent() {
                push_unique(&mut out, root.to_path_buf());
            }
            push_unique(&mut out, card.to_path_buf());
            out
        }
        // BaseOS: the Brick's places on TF1, and the games card's `Roms/pocket-ui/{updates,}` (TF2 when one holds the games,
        // seen as /storage/roms in pocket-ui's view) right after TF1's own.
        (Target::Baseos, Some(card)) => {
            let mut out = Vec::new();
            if let Some(root) = card.parent() {
                push_pocket_ui_update_dirs(&mut out, &root.join("Roms"));
            }
            push_pocket_ui_update_dirs(&mut out, Path::new("/storage/roms"));
            push_unique(&mut out, card.join(UPDATES_SUBDIR));
            push_unique(&mut out, ssh.join(UPDATES_SUBDIR));
            push_unique(&mut out, ssh.to_path_buf());
            if let Some(root) = card.parent() {
                push_unique(&mut out, root.to_path_buf());
            }
            push_unique(&mut out, card.to_path_buf());
            out
        }
        // Primary: <port>/updates (always visible inside the dArkOS chroot on both /roms and second-card /roms2);
        // single-card /roms also exposes <roms>/pocket-ui/{updates,}; /storage/pocket-ui/{updates,} maps to
        // <port>/storage/pocket-ui/{updates,}; legacy fallbacks: <port> and single-card <roms>.
        (Target::Darkos, Some(card)) => {
            let mut out = Vec::new();
            let roms = card.parent().and_then(Path::parent);
            push_unique(&mut out, card.join(UPDATES_SUBDIR));
            if let Some(roms) = roms {
                push_pocket_ui_update_dirs(&mut out, roms);
            }
            push_unique(&mut out, ssh.join(UPDATES_SUBDIR));
            push_unique(&mut out, ssh.to_path_buf());
            push_unique(&mut out, card.to_path_buf());
            if let Some(roms) = roms {
                push_unique(&mut out, roms.to_path_buf());
            }
            out
        }
    }
}

/// This device's places.
pub fn places() -> Vec<PathBuf> {
    #[cfg(feature = "brick")]
    let card = super::brick_card();
    #[cfg(not(feature = "brick"))]
    let card: Option<PathBuf> = None;
    places_for(Target::here(), card.as_deref())
}

/// What the card holds for this pocket-ui: the newest update that passes, else the first file that doesn't and why, else
/// the newest that isn't newer. The same file seen twice (a folder bound into another) counts once.
pub fn look_in(places: &[PathBuf], current: &str, release_build: bool, key: &[u8; 32], target: Target) -> Look {
    let mut seen: std::collections::HashSet<(u64, u64)> = std::collections::HashSet::new();
    let (mut offer, mut refused, mut older): (Option<Found>, Option<Look>, Option<String>) = (None, None, None);
    for file in places.iter().flat_map(|p| candidates(p)) {
        let Some((dev, ino)) = file.parent().and_then(|p| file.file_name().map(|n| (p, n)))
            .and_then(|(p, n)| open_managed_dir(p).ok().and_then(|fd| lstat_at(&fd, n).ok()))
            .filter(|s| is_reg(s) || is_dir(s))
            .map(|s| (s.st_dev as u64, s.st_ino as u64)) else { continue };
        if !seen.insert((dev, ino)) { continue; }
        match inspect(&file, current, release_build, key, target) {
            Ok(found) => {
                if offer.as_ref().is_none_or(|o| super::newer(found.version(), o.version())) { offer = Some(found); }
            }
            Err(Refusal::NotNewer(v)) => {
                if older.as_ref().is_none_or(|o| super::newer(&v, o)) { older = Some(v); }
            }
            Err(Refusal::Not(why)) => {
                eprintln!("update from the card: {}: {why}", file.display());
                refused.get_or_insert(Look::Refused { id: file_id(&file), why });
            }
        }
    }
    offer.map(Look::Offer).or(refused).or(older.map(|version| Look::NotNewer { version })).unwrap_or(Look::Nothing)
}

/// This device, this pocket-ui.
pub fn look() -> Look {
    let places = places();
    let app = look_in(&places, super::app_version(), super::release_build(), &crate::store::PUBLIC_KEY, Target::here());
    if let Some(host) = super::system::Host::current().filter(|_| super::release_build()) {
        with_system(&host, &places, app)
    } else { app }
}

/// Only the two designated games folders are system sources. The app's legacy
/// locations include the card root, which belongs to the boot scanner.
pub(super) fn with_system(host: &super::system::Host, places: &[PathBuf], app: Look) -> Look {
    use crate::fsutil::dirfd::DirFd;
    if matches!(app, Look::Offer(_)) { return app; }
    let mut best: Option<super::system::Offer> = None;
    let mut refused = None;
    for dir in places {
        if !dir.ends_with("Roms/pocket-ui/updates") && !dir.ends_with("roms/pocket-ui/updates") { continue; }
        let Ok(fd) = DirFd::open_path_no_follow(dir) else { continue };
        for entry in fd.read_entries().unwrap_or_default() {
            let Some(name) = entry.name.to_str() else { continue };
            if !name.starts_with("pocket-ui-system-") || !name.ends_with(".bosupd") { continue; }
            let Ok((file, _)) = fd.open_file_read(&entry.name) else { continue };
            let path = dir.join(name);
            match host.inspect(&path, file) {
                Ok(Some(o)) if best.as_ref().is_none_or(|b| super::newer(o.version(), b.version())) => best = Some(o),
                Err(why) => { refused.get_or_insert(Look::Refused { id: file_id(&path), why }); }
                _ => {}
            }
        }
    }
    best.map(Look::System).or(refused).unwrap_or(app)
}

/// Installs the app of `found` from its update file the way a Wi-Fi update installs it, then deletes the file.
pub fn install(found: &Found, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    let rel = found.manifest.app.clone().ok_or(INCOMPLETE)?;
    let hakux = found.manifest.hakux.clone();
    install_with(&found.file, &rel, cancel, progress, &|rel, url, cancel, progress| {
        #[cfg(feature = "brick")]
        let _ = &hakux;
        #[cfg(feature = "brick")]
        return super::install(rel, url, cancel, progress);
        #[cfg(not(feature = "brick"))]
        {
            if let Some(h) = hakux.as_ref() {
                note_named(std::iter::once(h.sha256.clone()));
            }
            super::install_app_with_hakux(rel, hakux.as_ref(), url, Path::new(super::APP_ROOT), cancel, progress)
        }
    })
}

type Installer<'a> = dyn Fn(&Release, &str, &Cancel, &dyn Fn(u64)) -> Result<(), String> + 'a;

pub(super) fn install_with(file: &Path, rel: &Release, cancel: &Cancel, progress: &dyn Fn(u64), installer: &Installer) -> Result<(), String> {
    // Where relative names in the list would point; every file is taken from the bundle anyway.
    let url = format!("file://{}/update.json", file.display());
    USED.with(|u| u.borrow_mut().clear());
    NAMED.with(|n| n.borrow_mut().clear());
    with_file(file, &rel.sha256, || installer(rel, &url, cancel, progress))??;
    let used = USED.with(|u| std::mem::take(&mut *u.borrow_mut()));
    let named = NAMED.with(|n| std::mem::take(&mut *n.borrow_mut()));
    if !remove_used(file, &used, &named) {
        eprintln!("update from the card: {} stays (couldn't delete it); it is older than the new version now", file.display());
    }
    Ok(())
}

/// The install on this thread names these component packages (SHA-256, lowercase): called by the installer where it reads
/// the release's `asset-packages.json` (`brick_assets::from_json`), so the cleanup needs no second pass over the archive.
#[cfg_attr(not(feature = "brick"), allow(dead_code))]
pub(super) fn note_named(shas: impl Iterator<Item = String>) {
    NAMED.with(|n| n.borrow_mut().extend(shas.map(|s| s.to_lowercase())));
}

/// Runs `f` with every download on this thread taken from the update file `file` (`from_bundle`); `app`: the SHA-256 of
/// the app it installs.
pub(super) fn with_file<T>(file: &Path, app: &str, f: impl FnOnce() -> T) -> Result<T, String> {
    let bundle = Bundle::open(file)?;
    struct Reset;
    impl Drop for Reset { fn drop(&mut self) { ACTIVE.with(|a| *a.borrow_mut() = None); } }
    ACTIVE.with(|a| *a.borrow_mut() = Some((bundle, app.to_string())));
    let _reset = Reset;
    Ok(f())
}

/// Deletes the update file, or of an unpacked one only its signed list and our README (`remove_used`).
pub fn remove_after_use(file: &Path) -> bool {
    remove_used(file, &[], &Default::default())
}

/// Deletes the update file; of an unpacked folder only the package's own files: the signed list, `used` (the files the
/// install took by their signed hash), component packages the installed release names (`named`, their SHA-256s) whose
/// content matches the hash in their name, our README and the Mac's `._` shadows of those, then `assets/` and the folder
/// only when nothing else is left. A save or anything else the player put beside them stays, and with it the folder;
/// a package of another release too. Symbolic links to folders are never followed: a linked update folder or `assets`
/// keeps what is behind it.
fn remove_used(file: &Path, used: &[PathBuf], named: &std::collections::HashSet<String>) -> bool {
    let remove = |f: &Path| -> std::io::Result<bool> {
        let (Some(parent), Some(name)) = (f.parent(), f.file_name()) else {
            return Err(std::io::ErrorKind::InvalidInput.into());
        };
        let parent_fd = open_managed_dir(parent)?;
        let st = lstat_at(&parent_fd, name)?;
        if is_lnk(&st) {
            return Err(std::io::Error::from_raw_os_error(libc::ELOOP));
        }
        if is_reg(&st) {
            unlink_reg_at(&parent_fd, name)?;
            fsync_fd(&parent_fd);
            return Ok(true);
        }
        if !is_dir(&st) {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        let folder_fd = open_dir_at(&parent_fd, name)?;
        let assets_path = f.join("assets");
        let assets_fd = open_dir_at(&folder_fd, std::ffi::OsStr::new("assets")).ok();
        let ours = open_file_at(&folder_fd, std::ffi::OsStr::new("README.txt")).ok().is_some_and(|mut r| {
            let mut head = [0u8; 17];
            r.read_exact(&mut head).is_ok() && &head == b"pocket-ui update "
        });
        let mut root_members: Vec<std::ffi::OsString> = vec![
            std::ffi::OsString::from("update.json"),
            std::ffi::OsString::from("update.json.sig"),
        ];
        if ours {
            root_members.push(std::ffi::OsString::from("README.txt"));
        }
        let mut asset_members: Vec<std::ffi::OsString> = Vec::new();
        for p in used {
            if let Some(m) = p.file_name() {
                if p.parent() == Some(f) {
                    root_members.push(m.to_os_string());
                } else if p.parent() == Some(assets_path.as_path()) && assets_fd.is_some() {
                    asset_members.push(m.to_os_string());
                }
            }
        }
        // Unpacked ROCKNIX hakuX tarball on a non-Xbox device (named by manifest.hakux, not installed here):
        // remove it only when its SHA-256 matches what the signed manifest named.
        if let Ok(names) = list_names_in_dir(&folder_fd) {
            for raw in names {
                let s = raw.to_string_lossy();
                if s.starts_with("pocket-ui-hakux-") && s.ends_with(".tar.gz")
                    && lstat_at(&folder_fd, &raw).is_ok_and(|m| is_reg(&m))
                    && sha256_file_at(&folder_fd, &raw).is_ok_and(|h| named.contains(&h.to_lowercase()))
                {
                    root_members.push(raw);
                }
            }
        }
        // A component package this handheld already had (so the install didn't take it): ours when the installed release
        // names it and its content is the SHA-256 its name carries (`<platform>-asset-<sha256>.tar.gz`,
        // scripts/brick-update-pack.py).
        if let Some(afd) = assets_fd.as_ref() {
            if let Ok(names) = list_names_in_dir(afd) {
                for raw in names {
                    let s = raw.to_string_lossy();
                    let Some((_, sha)) = s.strip_suffix(".tar.gz").and_then(|n| n.rsplit_once("asset-")) else { continue };
                    if sha.len() == 64 && named.contains(&sha.to_lowercase())
                        && lstat_at(afd, &raw).is_ok_and(|m| is_reg(&m))
                        && sha256_file_at(afd, &raw).is_ok_and(|h| h.eq_ignore_ascii_case(sha))
                    {
                        asset_members.push(raw);
                    }
                }
            }
        }
        let unlink_with_shadow = |dir_fd: &std::fs::File, member: &std::ffi::OsStr| -> std::io::Result<()> {
            match lstat_at(dir_fd, member) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
                Ok(m) if is_reg(&m) => unlink_reg_at(dir_fd, member)?,
                Ok(_) => {}
            }
            let mut shadow = std::ffi::OsString::from("._");
            shadow.push(member);
            if lstat_at(dir_fd, &shadow).is_ok_and(|m| is_reg(&m)) {
                let _ = unlink_reg_at(dir_fd, &shadow);
            }
            Ok(())
        };
        for m in &root_members {
            unlink_with_shadow(&folder_fd, m)?;
        }
        if let Some(afd) = assets_fd.as_ref() {
            for m in &asset_members {
                unlink_with_shadow(afd, m)?;
            }
            fsync_fd(afd);
            drop(assets_fd);
            // AT_REMOVEDIR fails on a folder that still holds something (and on a link): that's the point.
            let _ = rmdir_at(&folder_fd, std::ffi::OsStr::new("assets"));
        }
        fsync_fd(&folder_fd);
        drop(folder_fd);
        let _ = rmdir_at(&parent_fd, name);
        fsync_fd(&parent_fd);
        // A folder kept for the player's own files is no failure; it isn't newer any more and is passed over in silence.
        let gone_or_kept_dir = match lstat_at(&parent_fd, name) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
            Ok(m) => is_dir(&m),
            _ => false,
        };
        Ok(gone_or_kept_dir)
    };
    let delete = || remove(file);
    let res = if file.starts_with("/flash") {
        crate::fsutil::with_writable_flash(delete)
    } else {
        delete()
    };
    matches!(res, Ok(true))
}

#[cfg(test)]
#[path = "card_tests.rs"]
mod tests;
