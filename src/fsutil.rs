//! Writing and reading the files a person would be sorry to lose (settings, favourites, game settings,
//! cheats ...), without a power cut or a full card turning them into 0 bytes or half a file.
//!
//! * [`write_atomic`]: temporary file next to the target, `fsync`, rename over the target, `fsync` of the
//!   directory. The target is always either the old or the new content. (Rename alone is not enough on
//!   the card's vfat/exFAT: without the `fsync` the rename can reach the disk before the data does.) The
//!   temporary file has a name of its own (`<name>.<pid>-<n>.tmp`) and is created exclusively without following
//!   links, so nothing found there is ever written through. [`replace_file`]: the same without `fsync`.
//! * [`write_json`]: the same, and the content is kept once more as `<name>.bak`, the last good copy.
//! * [`read_json_or_backup`]: reads the file; when it is there but unreadable (0 bytes, cut off, wrong
//!   shape), says so on stderr and uses the `.bak` instead of quietly starting from defaults.
//! * [`read_to_change`]: the same for whoever writes the file again: a card that gives no answer is an error, never an
//!   empty file, and damaged files are kept beside it first.
//! * [`reap_temp_files`]: a writer killed between its temporary file and the rename leaves the temporary file;
//!   pocket-ui removes those of writers that are gone, a minute after its start ([`reap_temp_files_soon`]).
//! * [`owned`]: the steps a saved moment is put away with, where another program may be busy in the same folder: nothing
//!   is replaced or removed by name, and a file is emptied only when its content and its successor's are proven.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[cfg(unix)]
pub mod owned;

#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
use crate::durable;
/// Android's player has no other use for it, and writes its saves the same way.
#[cfg(all(target_os = "android", not(feature = "handheld")))]
#[path = "durable.rs"]
#[allow(dead_code)]
mod durable;

/// Write to ROCKNIX's boot partition, leaving its mount mode as it was.
pub(crate) fn with_writable_flash<T>(act: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    // The update worker can be removing a package while the report worker writes.
    static FLASH: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _lock = FLASH.lock().unwrap_or_else(|e| e.into_inner());
    retry_flash_write(act, |mode| {
        let status = std::process::Command::new("mount").args(["-o", &format!("remount,{mode}"), "/flash"]).status()?;
        if status.success() { Ok(()) } else { Err(io::Error::from_raw_os_error(libc::EROFS)) }
    })
}

fn retry_flash_write<T>(mut act: impl FnMut() -> io::Result<T>, mount: impl Fn(&str) -> io::Result<()>) -> io::Result<T> {
    match act() {
        Err(e) if e.raw_os_error() == Some(libc::EROFS) => {}
        result => return result,
    }
    mount("rw")?;
    let result = act();
    if let Err(e) = mount("ro") {
        eprintln!("flash: could not restore read-only mount: {e}");
    }
    result
}

/// Renames, or copies when `to` is on another file system: `/storage/roms` can be the GAMES drive or a games card, and
/// the emulators' own folders are on STORAGE. The copy goes to a temporary file beside `to`, is synced and renamed over
/// it, as [`write_atomic`] does, and only then is `from` removed: a full card or a power cut during the copy leaves the
/// old `to` and `from` whole (the copy went straight into `to`).
pub fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    if rename_for_move(from, to).is_ok() {
        return Ok(());
    }
    if std::fs::symlink_metadata(to).is_ok_and(|m| !m.is_file()) {
        return Err(io::Error::other("not a file"));
    }
    let mut src = File::open(from)?;
    let (tmp, mut out) = create_temp(to)?;
    let copied = (|| {
        copy_bytes(&mut src, &mut out)?;
        out.sync_all()?;
        drop(out);
        fs::rename(&tmp, to)
    })();
    if let Err(e) = copied {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    // The rename has to be on the card too before the only other copy goes (a dropped EIO here lost it).
    if let Some(dir) = parent_dir(to) {
        sync_dir_checked(dir)?;
    }
    std::fs::remove_file(from)
}

#[cfg(test)]
thread_local! {
    /// Tests: `move_file`'s rename on this thread answers EXDEV (two file systems), and its copy stops with ENOSPC after
    /// this many bytes (a card that fills up during the copy).
    static MOVE_ACROSS: std::cell::Cell<(bool, Option<u64>)> = const { std::cell::Cell::new((false, None)) };
}

/// Tests: see `MOVE_ACROSS`.
#[cfg(test)]
pub(crate) fn moves_cross_devices(across: bool, full_after: Option<u64>) {
    MOVE_ACROSS.set((across, full_after));
}

fn rename_for_move(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    if MOVE_ACROSS.get().0 {
        return Err(io::Error::from_raw_os_error(libc::EXDEV));
    }
    fs::rename(from, to)
}

/// `io::copy`, with the test seam of a card that fills up (`MOVE_ACROSS`).
fn copy_bytes(from: &mut File, to: &mut File) -> io::Result<u64> {
    #[cfg(test)]
    if let Some(limit) = MOVE_ACROSS.get().1 {
        let n = io::copy(&mut io::Read::take(&mut *from, limit), to)?;
        let mut rest = [0u8; 1];
        if io::Read::read(from, &mut rest)? > 0 {
            return Err(io::Error::from_raw_os_error(libc::ENOSPC));
        }
        return Ok(n);
    }
    io::copy(from, to)
}

/// Renames `from` to `to` only if nothing is at `to`, as one step: what arrives at any moment before stays, and the answer is
/// `AlreadyExists`. ext4, vfat and exFAT all do this in the kernel (`RENAME_NOREPLACE`; seen on 7.2, 2026-11-01). A file system
/// that doesn't gets a hard link, which is as safe; one with neither answers `Unsupported`, never an overwrite.
pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    if let Some(e) = no_way::refuses(from, to) {
        // What the hard link would say.
        let link = io::Error::from_raw_os_error(libc::EPERM);
        return Err(if e.raw_os_error() == Some(libc::EINVAL) { io::Error::new(io::ErrorKind::Unsupported, link) } else { e });
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::unix::ffi::OsStrExt;
        const RENAME_NOREPLACE: libc::c_uint = 1;
        let (a, b) = (std::ffi::CString::new(from.as_os_str().as_bytes())?, std::ffi::CString::new(to.as_os_str().as_bytes())?);
        // SAFETY: both are NUL-terminated paths that outlive the call; the kernel only reads them.
        if unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), RENAME_NOREPLACE) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if !matches!(e.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)) {
            return Err(e);
        }
    }
    match std::fs::hard_link(from, to) {
        Ok(()) => std::fs::remove_file(from),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(e),
        Err(e) => Err(io::Error::new(io::ErrorKind::Unsupported, e)),
    }
}

/// Whether [`rename_no_replace`] failed because the file system has neither way: exFAT on Linux 4.9 knows no
/// `RENAME_NOREPLACE` and no hard links. Any other trouble with the link is only that.
fn has_neither_way(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::Unsupported && e.get_ref().and_then(|e| e.downcast_ref::<io::Error>()).is_some_and(refuses_links)
}

/// The errors of a file system that has no hard links.
fn refuses_links(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::EPERM | libc::EOPNOTSUPP | libc::ENOSYS))
}

/// The lock every rename of ours takes that has to look first whether a name is free. Not for long: nobody plays or copies
/// under it.
fn folder_lock(dir: &Path) -> io::Result<FlockGuard> {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let every = std::time::Duration::from_millis(10);
    FlockGuard::poll(File::open(dir)?, every, || std::time::Instant::now() >= until)?.ok_or_else(|| io::ErrorKind::WouldBlock.into())
}

/// Looks whether `to` is free, then renames. The caller has the [`folder_lock`], which holds off pocket-ui's own programs. One
/// that takes no such lock could still put a file there between the two calls, and lose it: only for a file system that can't
/// do better.
fn rename_if_free(from: &Path, to: &Path) -> io::Result<()> {
    match fs::symlink_metadata(to) {
        Ok(_) => Err(io::Error::from_raw_os_error(libc::EEXIST)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => fs::rename(from, to),
        Err(e) => Err(e),
    }
}

/// [`rename_no_replace`], and [`rename_if_free`] where the file system has no way to do it as one step.
pub(crate) fn rename_no_replace_guarded(from: &Path, to: &Path) -> io::Result<()> {
    match rename_no_replace(from, to) {
        Err(e) if has_neither_way(&e) => {}
        done => return done,
    }
    let _alone = folder_lock(parent_dir(to).unwrap_or(Path::new(".")))?;
    rename_if_free(from, to)
}

/// Tests: a card that answers as exFAT on Linux 4.9 does.
#[cfg(test)]
pub(crate) mod no_way {
    use super::*;

    thread_local! {
        static ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// For as long as it lives, on this thread.
    pub(crate) struct OldExfat;

    pub(crate) fn old_exfat() -> OldExfat {
        ON.set(true);
        OldExfat
    }

    impl Drop for OldExfat {
        fn drop(&mut self) {
            ON.set(false);
        }
    }

    /// The kernel looks at both names before the file system hears of the flag.
    pub(crate) fn refuses(from: &Path, to: &Path) -> Option<io::Error> {
        let errno = match (fs::symlink_metadata(from), fs::symlink_metadata(to)) {
            _ if !ON.get() => return None,
            (Err(e), _) => return Some(e),
            (_, Ok(_)) => libc::EEXIST,
            _ => libc::EINVAL,
        };
        Some(io::Error::from_raw_os_error(errno))
    }

    pub(crate) fn no_links() -> io::Result<()> {
        if ON.get() { Err(io::Error::from_raw_os_error(libc::EPERM)) } else { Ok(()) }
    }
}

/// A game file with nothing in it (0 bytes): a copy that never finished, or a placeholder. No emulator can start it, and
/// no picture belongs to it (new-user test 2026-10-30: an empty Tetris got a cover and a box like a healthy game).
pub fn is_empty_file(path: &Path) -> bool {
    // A game of a folder Android's handheld view reads through Android stands as an empty placeholder: the game is its
    // document, so the size Android listed for it counts (before, Continue said "its file is empty" for every such game).
    // A size Android didn't give is left to the start, which refuses a document with no bytes.
    #[cfg(any(not(target_os = "android"), feature = "handheld"))]
    if crate::android_handheld::picked::is_placeholder(path) {
        return crate::android_handheld::picked::placeholder_size(path) == Some(0);
    }
    crate::background_io::metadata(path).is_ok_and(|m| m.is_file() && m.len() == 0)
}

/// `path` with `suffix` appended to the file name (`favorites.json` -> `favorites.json.bak`).
pub(crate) fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

/// Where [`write_json`] keeps the last good copy of `path`.
pub fn backup_path(path: &Path) -> PathBuf {
    with_suffix(path, ".bak")
}

fn parent_dir(path: &Path) -> Option<&Path> {
    path.parent().filter(|d| !d.as_os_str().is_empty())
}

/// Replaces `path` with `bytes` in one step: the file is the old content or the new one, never a mix or
/// empty. Creates the directory if needed.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_via_temp(path, bytes, Some(sync_dir_any), false)
}

/// [`write_atomic`] for a note that has to be on the card before the next step: a folder that the card can't sync for real (EIO)
/// is an error, and the file may be the old one after a power cut. The kernel reports such an error once, so the sync that asks
/// is the first one after the rename.
pub fn write_atomic_checked(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_via_temp(path, bytes, Some(sync_dir_checked), false)
}

/// Makes `dir` and every folder missing above it, each one's name synced as [`sync_dir_checked`] does.
pub fn create_dir_all_checked(dir: &Path) -> io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    if let Some(up) = parent_dir(dir) {
        create_dir_all_checked(up)?;
    }
    match fs::create_dir(dir) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists || !dir.is_dir() => return Err(e),
        _ => {}
    }
    parent_dir(dir).map_or(Ok(()), sync_dir_checked)
}

/// Worker-only bulk output. Brick shares the updater's pacing and idle I/O policy.
pub fn write_atomic_bulk(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_via_temp(path, bytes, Some(sync_dir_any), true)
}

/// [`write_atomic`] without the `fsync`s, for files that may be lost in a power cut but must never be half written
/// or written through a link (a state's preview picture): nothing waits for the card.
pub fn replace_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_via_temp(path, bytes, None, false)
}

// ---- A save that somebody else may replace meanwhile ----------------------------------------------------------------

/// What lay at a save's path when it was last known to be this session's, read or written and confirmed: what its next
/// write replaces ([`publish_save`]), and nothing else.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Basis {
    /// No file. The first write finds the place empty, or it isn't this session's.
    #[default]
    Absent,
    Bytes(Vec<u8>),
}

/// The cause of [`publish_save`]'s error when another save lies at the path than the one it was to replace. That one stays.
#[derive(Debug)]
pub struct SaveConflict {
    /// The bytes that were to be written, whole and synced, beside it.
    pub kept: PathBuf,
}

impl std::fmt::Display for SaveConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "another save lies there and stays; this one is in {}", self.kept.display())
    }
}

impl std::error::Error for SaveConflict {}

/// The [`SaveConflict`] behind `e`, if it is one.
pub fn save_conflict(e: &io::Error) -> Option<&SaveConflict> {
    e.get_ref()?.downcast_ref()
}

/// The two names a write of a save has on the way (`publish_save`), both beside it and hidden: what goes in and what came
/// out. Each says what it follows from, so the next start finishes or takes back a write that was cut off
/// ([`settle_save`]) by looking at the files alone.
struct OnTheWay {
    next: PathBuf,
    prev: PathBuf,
}

/// The start of both names for the save at `path`, short enough for any file system.
pub(crate) fn way_prefix(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if name.len() <= 180 { format!(".{name}.save-") } else { format!(".{}.save-", &sha256_hex(name.as_bytes())[..32]) }
}

fn short_hash(bytes: &[u8]) -> String {
    sha256_hex(bytes)[..16].to_string()
}

impl OnTheWay {
    fn new(path: &Path, basis: &Basis, bytes: &[u8]) -> OnTheWay {
        let old = match basis {
            Basis::Absent => "none".to_string(),
            Basis::Bytes(b) => short_hash(b),
        };
        let named = |what: &str| path.with_file_name(format!("{}{what}-{old}-{}", way_prefix(path), short_hash(bytes)));
        OnTheWay { next: named("next"), prev: named("prev") }
    }
}

/// Whether `there` is what a session wrote or found: `basis`, or `tried`, a write that failed, whole or cut short.
pub fn follows(there: &[u8], basis: &Basis, tried: Option<&[u8]>) -> bool {
    wrote(there, basis, tried) || tried.is_some_and(|t| cut_short(there, t)) || matches!(basis, Basis::Bytes(b) if cut_short(there, b))
}

/// [`follows`], whole: the same bytes to the last one and no other length.
fn wrote(there: &[u8], basis: &Basis, tried: Option<&[u8]>) -> bool {
    tried == Some(there) || matches!(basis, Basis::Bytes(b) if there == b.as_slice())
}

/// Bytes of ours that the card kept only the start of.
fn cut_short(there: &[u8], ours: &[u8]) -> bool {
    there.len() < ours.len() && ours.starts_with(there)
}

/// Words for the log alone, so nothing translates them.
pub const fn log_line(words: &'static str) -> &'static str {
    words
}

/// A step of a save's write (`crash_point`).
fn save_step(_path: &Path, step: &str) {
    crash_point(step);
    #[cfg(test)]
    {
        let look = ON_SAVE_STEP.lock().unwrap().iter().find(|(p, _)| p == _path).map(|(_, f)| f.clone());
        if let Some(f) = look {
            f(step);
        }
    }
}

#[cfg(test)]
type SaveStep = std::sync::Arc<dyn Fn(&str) + Send + Sync>;
#[cfg(test)]
static ON_SAVE_STEP: std::sync::Mutex<Vec<(PathBuf, SaveStep)>> = std::sync::Mutex::new(Vec::new());

/// Tests: `f` runs at every step of a write of the save at `path`, on whatever thread it is.
#[cfg(test)]
pub(crate) fn on_save_step(path: &Path, f: impl Fn(&str) + Send + Sync + 'static) {
    let mut on = ON_SAVE_STEP.lock().unwrap();
    on.retain(|(p, _)| p != path);
    on.push((path.to_path_buf(), std::sync::Arc::new(f)));
}

/// Writes a save over `basis`, the one it follows from. `tried`: an earlier try that failed after it may have come to lie
/// there. What is at `path` is never replaced on a guess: it goes to a name of its own first, and only when those very bytes
/// are the ones this write follows from does the new save take the place, which has to be empty for it. Anything else goes
/// back, stays as it is, and this write ends in a copy beside it ([`SaveConflict`]).
///
/// Whole and synced before anything moves; a write that is cut off in between is finished or taken back by [`settle_save`].
/// The caller is the only writer of `path` here. Where the file system can't give a name without replacing, the new save goes
/// straight over the one it follows from ([`replace_looked_at`]).
pub fn publish_save(path: &Path, bytes: &[u8], basis: &Basis, tried: Option<&[u8]>) -> io::Result<()> {
    publish_beside(path, path, bytes, basis, tried)
}

/// [`publish_save`] for the copy `kept` beside the save at `path`, which held `last` when this session wrote it. Whatever took
/// its place since stays as well, and this session's goes on in the next free name beside the save.
pub fn publish_kept(path: &Path, kept: &Path, bytes: &[u8], last: &[u8], tried: Option<&[u8]>) -> io::Result<()> {
    publish_beside(kept, path, bytes, &Basis::Bytes(last.to_vec()), tried)
}

/// Writes `path`. A copy of what can't go there gets a name beside the save `save`.
fn publish_beside(path: &Path, save: &Path, bytes: &[u8], basis: &Basis, tried: Option<&[u8]>) -> io::Result<()> {
    #[cfg(test)]
    if let Some(errno) = FAIL_UNDER.lock().unwrap().iter().find(|(d, _)| path.starts_with(d)).map(|(_, e)| *e) {
        return Err(io::Error::from_raw_os_error(errno));
    }
    #[cfg(test)]
    if full_by_now(path) {
        return Err(io::Error::from_raw_os_error(libc::ENOSPC));
    }
    let dir = parent_dir(path).ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let way = OnTheWay::new(path, basis, bytes);
    if fs::symlink_metadata(&way.next).is_ok() || fs::symlink_metadata(&way.prev).is_ok() {
        settle_save(path)?;
    }
    write_new(&way.next, bytes)?;
    let give_up = |e: io::Error| {
        let _ = fs::remove_file(&way.next);
        Err(e)
    };
    if let Err(e) = verify_on_card(&way.next, bytes).and_then(|()| sync_dir_checked(dir)) {
        return give_up(e);
    }
    save_step(path, "save-written-beside");
    // The start of the session's own bytes is a save that the card cut short. In a copy's place it may as well be a shorter file
    // that somebody put there: only the very bytes, to the end, are the session's.
    let ours = |there: &[u8]| there == bytes || if path == save { follows(there, basis, tried) } else { wrote(there, basis, tried) };
    let aside = match rename_no_replace(path, &way.prev) {
        Ok(()) => true,
        // Nothing to replace. Whoever took it away left nothing that could get lost.
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) if has_neither_way(&e) => return replace_looked_at(path, save, bytes, &way.next, &ours),
        Err(e) => return give_up(e),
    };
    if aside {
        save_step(path, "save-set-aside");
        let there = fs::read(&way.prev);
        if !there.as_ref().is_ok_and(|b| ours(b)) {
            // It goes back. Should yet another one lie there by now, that one stays and this one beside it.
            put_back(&way.prev, path, save)?;
            sync_dir(dir);
            return match there {
                Ok(_) => Err(conflict_copy(save, &way.next)?),
                Err(e) => give_up(e),
            };
        }
    }
    save_step(path, "save-checked");
    if let Err(e) = rename_no_replace(&way.next, path) {
        if e.kind() == io::ErrorKind::AlreadyExists {
            let conflict = conflict_copy(save, &way.next)?;
            // Older than both.
            let _ = fs::remove_file(&way.prev);
            return Err(conflict);
        }
        if !aside && has_neither_way(&e) {
            return replace_looked_at(path, save, bytes, &way.next, &ours);
        }
        if aside {
            put_back(&way.prev, path, save)?;
        }
        return give_up(e);
    }
    save_step(path, "save-put-in-place");
    // The file first: on FAT its new entry says 0 bytes until then.
    let _ = durable::sync_file(&File::open(path)?, durable::Change::Same)?;
    sync_dir_checked(dir)?;
    save_step(path, "save-synced");
    if aside {
        let _ = fs::remove_file(&way.prev);
    }
    Ok(())
}

/// The end of [`publish_beside`] on a file system that can neither rename without replacing nor link (exFAT on Linux 4.9).
/// `next` holds `bytes`, whole and synced. Under the folder's lock what lies at `path` is read, and `next` is renamed over it if
/// that is the session's own or nothing: the save is never missing or empty in between.
///
/// A power cut in that rename can leave a FAT or exFAT card with neither name. So what goes is on the card once more until the
/// new one is confirmed, and [`settle_save`] puts it back.
fn replace_looked_at(path: &Path, save: &Path, bytes: &[u8], next: &Path, ours: &dyn Fn(&[u8]) -> bool) -> io::Result<()> {
    use durable::Change;
    let name = |p: &Path| p.file_name().and_then(|n| n.to_str()).map(str::to_string).ok_or(io::ErrorKind::InvalidInput);
    let folder = parent_dir(path).ok_or(io::ErrorKind::InvalidInput)?;
    let dir = dirfd::DirFd::open_root_allow_mount(folder)?;
    let read = || match fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    };
    let alone = folder_lock(folder)?;
    let (mut copy, mut next, mut renamed) = (None, next.to_path_buf(), false);
    // Ok(false): somebody else's save lies there. Any error before the rename leaves all as it was.
    let ready = (|| {
        let there = read()?;
        if there.as_deref().is_some_and(|b| !ours(b)) {
            return Ok(false);
        }
        let _ = durable::sync_file(&File::open(&next)?, Change::Grew)?;
        if let Some(old) = &there {
            // The names say what really lies there: also a write that failed before and got through all the same.
            let named = |what: &str| path.with_file_name(format!("{}{what}-{}-{}", way_prefix(path), short_hash(old), short_hash(bytes)));
            if next != named("next") {
                durable::rename(&dir, &name(&next)?, &name(&named("next"))?)?;
                next = named("next");
            }
            let at = name(&named("copy"))?;
            // One that an earlier try left may be half written.
            match durable::remove(&dir, &at) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => copy = Some(at.clone()),
            }
            let _ = durable::create_new(&dir, &at, old)?;
        }
        let _ = durable::sync_dir(&dir, Change::Grew)?;
        save_step(path, "save-copied");
        // The copy took its time.
        if read()? != there {
            return Ok(false);
        }
        renamed = true;
        durable::rename(&dir, &name(&next)?, &name(path)?)?;
        Ok(true)
    })();
    let drop_copy = || copy.as_ref().is_some_and(|c| durable::remove(&dir, c).is_ok());
    match ready {
        Ok(true) => {}
        Ok(false) => {
            drop_copy();
            drop(alone);
            return Err(conflict_copy(save, &next)?);
        }
        Err(e) => {
            // After an error of the rename itself nobody knows what the card has: the copy stays for the next start.
            if !renamed {
                drop_copy();
            }
            let _ = name(&next).map(|n| durable::remove(&dir, &n));
            return Err(e);
        }
    }
    save_step(path, "save-put-in-place");
    // The file first: on FAT its new entry says 0 bytes until then.
    let _ = durable::sync_file(&File::open(path)?, Change::Grew)?;
    let _ = durable::sync_dir(&dir, Change::Grew)?;
    verify_on_card(path, bytes)?;
    save_step(path, "save-synced");
    if drop_copy() {
        // It may come back after a power cut, and goes again then.
        let _ = durable::sync_dir(&dir, Change::Same);
    }
    Ok(())
}

/// A new file, whole and synced, or none.
fn write_new(at: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = fs::OpenOptions::new().write(true).create_new(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(at)?;
    crash_point("save-begun");
    let done = f.write_all(bytes).and_then(|()| f.sync_all());
    drop(f);
    done.inspect_err(|_| {
        let _ = fs::remove_file(at);
    })
}

/// What was set aside goes back to `path`, or, when something else lies there by now, beside the save `save`.
fn put_back(aside: &Path, path: &Path, save: &Path) -> io::Result<()> {
    match rename_no_replace_guarded(aside, path) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => conflict_copy(save, aside).map(drop),
        other => other,
    }
}

/// `from` stays, under a name of its own beside the save at `path`: `<name>.conflict`, then `.conflict-2` and so on. The error
/// says where; an error of this means that it is still at `from`.
fn conflict_copy(path: &Path, from: &Path) -> io::Result<io::Error> {
    for kept in conflict_names(path) {
        match rename_no_replace_guarded(from, &kept) {
            Ok(()) => {
                if let Some(dir) = parent_dir(path) {
                    sync_dir_checked(dir)?;
                }
                return Ok(io::Error::other(SaveConflict { kept }));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// The names a copy beside the save at `path` can have.
fn conflict_names(path: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    (1..1000).map(move |n| with_suffix(path, &if n == 1 { ".conflict".to_string() } else { format!(".conflict-{n}") }))
}

/// The name of the save that the copy called `name` lies beside (`Game.srm` for `Game.srm.conflict-2`).
pub fn conflict_of(name: &str) -> Option<&str> {
    let (save, end) = name.rsplit_once('.').filter(|(save, _)| !save.is_empty())?;
    let end = end.to_ascii_lowercase();
    let number = end.strip_prefix("conflict")?;
    (number.is_empty() || number.strip_prefix('-').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))).then_some(save)
}

/// The mark beside the save at `path` that another save than the session's lies there. An empty file: a full card, which has no
/// room for a copy, still takes the name.
fn theirs_mark(path: &Path) -> PathBuf {
    path.with_file_name(format!("{}theirs", way_prefix(path)))
}

/// Notes that what lies at `path` is somebody else's save and not an older one of the session that couldn't write its own, or
/// takes that back. The next start asks ([`is_theirs`]) before a moment may win over the save.
pub fn mark_theirs(path: &Path, theirs: bool) {
    let mark = theirs_mark(path);
    let done = if theirs { File::create(&mark).map(drop) } else { fs::remove_file(&mark) };
    match done {
        Ok(()) => {
            if let Some(dir) = parent_dir(path) {
                sync_dir(dir);
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => eprintln!("{}: {e}", mark.display()),
    }
}

/// Whether a session left the save at `path` as somebody else's ([`mark_theirs`]).
pub fn is_theirs(path: &Path) -> bool {
    theirs_mark(path).symlink_metadata().is_ok()
}

/// What became of a file that was to take a save's place ([`swap_save`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Swapped {
    Done,
    /// Another save than the expected one lies there, and stays.
    Stays,
}

/// `made`, whole and synced in the folder of `path`, takes the place of the save there whose SHA-256 is `old` (None: there was
/// none). As [`publish_save`], for a file that is there already and may be large: what lies at `path` is moved out of the way
/// first and looked at there, so one that arrives at any moment is never replaced. `new`: the SHA-256 of `made`, which is gone
/// afterwards. A cut in between is finished by [`settle_save`].
pub fn swap_save(path: &Path, made: &Path, old: Option<&str>, new: &str) -> io::Result<Swapped> {
    let dir = parent_dir(path).ok_or(io::ErrorKind::InvalidInput)?;
    let short = |sha: &str| sha.get(..16).map(str::to_ascii_lowercase).ok_or(io::ErrorKind::InvalidInput);
    let (was, comes) = (old.map_or_else(|| Ok("none".into()), short)?, short(new)?);
    let named = |what: &str| path.with_file_name(format!("{}{what}-{was}-{comes}", way_prefix(path)));
    let (next, prev) = (named("next"), named("prev"));
    if fs::symlink_metadata(&next).is_ok() || fs::symlink_metadata(&prev).is_ok() {
        settle_save(path)?;
    }
    let give_up = |e: io::Error| {
        let _ = fs::remove_file(&next);
        Err(e)
    };
    rename_no_replace(made, &next)?;
    if let Err(e) = sync_dir_checked(dir) {
        return give_up(e);
    }
    save_step(path, "save-written-beside");
    let aside = match rename_no_replace(path, &prev) {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return give_up(e),
    };
    if aside {
        save_step(path, "save-set-aside");
        let there = crate::signed_data::sha256_file(&prev);
        if !there.as_ref().is_ok_and(|sha| old.is_some_and(|o| o.eq_ignore_ascii_case(sha))) {
            put_back(&prev, path, path)?;
            let _ = fs::remove_file(&next);
            sync_dir_checked(dir)?;
            return there.map(|_| Swapped::Stays);
        }
    }
    save_step(path, "save-checked");
    if let Err(e) = rename_no_replace(&next, path) {
        if e.kind() != io::ErrorKind::AlreadyExists {
            if aside {
                put_back(&prev, path, path)?;
            }
            return give_up(e);
        }
        // Older than the one that came, and the caller has a copy of it.
        let _ = fs::remove_file(&next);
        let _ = fs::remove_file(&prev);
        sync_dir_checked(dir)?;
        return Ok(Swapped::Stays);
    }
    save_step(path, "save-put-in-place");
    let _ = durable::sync_file(&File::open(path)?, durable::Change::Same)?;
    sync_dir_checked(dir)?;
    save_step(path, "save-synced");
    if aside {
        let _ = fs::remove_file(&prev);
    }
    Ok(Swapped::Done)
}

/// Whether one of the copies beside the save at `path` starts with `memory`: a session's save that found somebody else's in
/// its place. (A file may hold more than the core's memory, never less.)
pub fn kept_beside(path: &Path, memory: &[u8]) -> bool {
    conflict_names(path).any(|kept| fs::read(kept).is_ok_and(|there| there.starts_with(memory)))
}

/// Before the save at `path` is read: a write of it that was cut off ([`publish_save`]) is finished when both its sides are
/// whole, else taken back. Whatever isn't clearly this write's own stays, at its place or beside it. An error: what lies there
/// can't be told, and nobody may read or write the save now.
///
/// The copies beside it ([`SaveConflict`]) are written the same way and settled with it.
pub fn settle_save(path: &Path) -> io::Result<()> {
    let Some(dir) = parent_dir(path) else { return Ok(()) };
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut open: Vec<(PathBuf, Vec<OpenWrite>)> = Vec::new();
    let mut copies: Vec<(PathBuf, String, PathBuf)> = Vec::new();
    for entry in entries {
        let name = entry?.file_name();
        let Some((prefix, rest)) = name.to_str().filter(|n| n.starts_with('.')).and_then(|n| n.rfind(".save-").map(|at| n.split_at(at + ".save-".len()))) else { continue };
        let [what @ ("next" | "prev" | "copy"), old, new] = rest.split('-').collect::<Vec<_>>()[..] else { continue };
        let Some(of) = std::iter::once(path.to_path_buf()).chain(conflict_names(path)).find(|p| way_prefix(p) == prefix) else { continue };
        if what == "copy" {
            copies.push((of, old.to_string(), dir.join(&name)));
            continue;
        }
        let write = (what == "prev", old.into(), new.into(), dir.join(&name));
        match open.iter_mut().find(|(p, _)| *p == of) {
            Some((_, found)) => found.push(write),
            None => open.push((of, vec![write])),
        }
    }
    for (of, old, copy) in &copies {
        settle_copy(dir, of, old, copy)?;
    }
    // The save first: what can't go back there gets a copy's name.
    open.sort_by_key(|(of, _)| of != path);
    for (of, found) in open {
        settle_one(dir, &of, path, found)?;
    }
    Ok(())
}

/// What [`replace_looked_at`] kept of the save at `path` until the new one was confirmed. It is only needed where the power cut
/// took the save itself, or left an entry of 0 bytes.
fn settle_copy(dir: &Path, path: &Path, old: &str, copy: &Path) -> io::Result<()> {
    let empty = match fs::symlink_metadata(path) {
        Ok(m) => Some(m.is_file() && m.len() == 0),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    // Half a copy: nothing was replaced for it yet.
    if empty == Some(false) || short_hash(&fs::read(copy)?) != old {
        fs::remove_file(copy)?;
        return sync_dir_checked(dir);
    }
    if empty == Some(true) {
        fs::remove_file(path)?;
    }
    rename_no_replace_guarded(copy, path)?;
    sync_dir_checked(dir)
}

/// A file of [`OnTheWay`]: whether it is what came out, the two hashes in its name, and where it is.
type OpenWrite = (bool, String, String, PathBuf);

/// [`settle_save`] for one file `path` that is the save `save` or a copy beside it.
fn settle_one(dir: &Path, path: &Path, save: &Path, mut found: Vec<OpenWrite>) -> io::Result<()> {
    // What was set aside first: its place may be empty.
    found.sort_by_key(|f| (!f.0, f.3.clone()));
    let read = |p: &Path| match fs::read(p) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    };
    for (_, old, new, aside) in found.iter().filter(|f| f.0) {
        let Some(bytes) = read(aside)? else { continue };
        let followed = short_hash(&bytes) == *old;
        let mut there = read(path)?;
        // A cut in a rename on FAT can leave the name with no byte in it. That is no save (a game's own write is never empty,
        // `Core::memory`): what the write left beside it decides, as where the name is gone.
        if followed && there.as_ref().is_some_and(Vec::is_empty) {
            fs::remove_file(path)?;
            there = None;
        }
        match there {
            None => {
                let next = found.iter().find(|f| !f.0 && f.1 == *old && f.2 == *new).map(|f| &f.3);
                let whole = match next {
                    Some(n) => read(n)?.is_some_and(|b| short_hash(&b) == *new),
                    None => false,
                };
                match next.filter(|_| followed && whole) {
                    Some(next) => {
                        rename_no_replace_guarded(next, path)?;
                        let _ = durable::sync_file(&File::open(path)?, durable::Change::Same)?;
                        sync_dir_checked(dir)?;
                        fs::remove_file(aside)?;
                    }
                    None => put_back(aside, path, save)?,
                }
            }
            Some(there) if there == bytes => fs::remove_file(aside)?,
            // The write came through, or somebody's save arrived after it: what it followed from is older than either.
            Some(_) if followed => fs::remove_file(aside)?,
            Some(_) => drop(conflict_copy(save, aside)?),
        }
    }
    for (_, old, new, next) in found.iter().filter(|f| !f.0) {
        let Some(bytes) = read(next)? else { continue };
        let there = read(path)?;
        let at = there.as_deref().map_or_else(|| "none".to_string(), short_hash);
        if short_hash(&bytes) != *new || at == *new || (at == *old && there.is_some()) {
            // Half written, there already, or nothing was moved for it yet: as if it had never begun.
            fs::remove_file(next)?;
        } else if there.is_none() {
            rename_no_replace_guarded(next, path)?;
        } else {
            drop(conflict_copy(save, next)?);
        }
    }
    sync_dir_checked(dir)
}

#[cfg(test)]
mod publish_save_tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    const A: &[u8] = b"SAVE-A--";
    const B: &[u8] = b"SAVE-B--";
    /// Somebody else's, as long as ours.
    const C: &[u8] = b"OTHERS--";
    const D: &[u8] = b"ANOTHER-";

    fn known(b: &[u8]) -> Basis {
        Basis::Bytes(b.to_vec())
    }

    /// Everything in the folder of `path` and what is in it.
    fn all(path: &Path) -> Vec<(String, Vec<u8>)> {
        let mut found: Vec<_> = fs::read_dir(path.parent().unwrap()).unwrap().flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), fs::read(e.path()).unwrap())).collect();
        found.sort();
        found
    }

    fn files(of: &[(&str, &[u8])]) -> Vec<(String, Vec<u8>)> {
        of.iter().map(|(n, b)| (n.to_string(), b.to_vec())).collect()
    }

    #[test]
    fn a_save_replaces_only_the_one_it_follows_from() {
        for (basis, there, tried, after) in [
            (Basis::Absent, None, None, vec![("Game.srm", B)]),
            (known(A), Some(A), None, vec![("Game.srm", B)]),
            // Somebody removed it: nothing gets lost.
            (known(A), None, None, vec![("Game.srm", B)]),
            // The card kept only the start of ours.
            (known(A), Some(&A[..3]), None, vec![("Game.srm", B)]),
            // An earlier try reached the card after all.
            (known(A), Some(D), Some(D), vec![("Game.srm", B)]),
            (Basis::Absent, Some(C), None, vec![("Game.srm", C), ("Game.srm.conflict", B)]),
            (known(A), Some(C), None, vec![("Game.srm", C), ("Game.srm.conflict", B)]),
            (known(A), Some(C), Some(D), vec![("Game.srm", C), ("Game.srm.conflict", B)]),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("Game.srm");
            if let Some(b) = there {
                fs::write(&path, b).unwrap();
            }
            let done = publish_save(&path, B, &basis, tried);
            let case = format!("{basis:?} {there:?} {tried:?}");
            assert_eq!(all(&path), files(&after), "{case}");
            match done {
                Ok(()) => assert_eq!(after.len(), 1, "{case}"),
                Err(e) => assert_eq!(save_conflict(&e).map(|c| c.kept.clone()), Some(dir.path().join("Game.srm.conflict")), "{case}: {e}"),
            }
        }
    }

    /// A shorter file in the place of a copy, though it starts as the session's does (an empty one too): it stays, and the
    /// session's goes on beside it. The same bytes to the end are the session's own.
    #[test]
    fn a_shorter_file_in_a_copys_place_is_not_the_sessions() {
        for (there, last, tried, own) in [
            (&A[..3], A, None, false),
            (&A[..0], A, None, false),
            (&D[..5], A, Some(D), false),
            (A, A, None, true),
            (D, A, Some(D), true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (path, kept) = (dir.path().join("Game.srm"), dir.path().join("Game.srm.conflict"));
            fs::write(&path, C).unwrap();
            fs::write(&kept, there).unwrap();
            let done = publish_kept(&path, &kept, B, last, tried);
            let case = format!("{there:?} {tried:?}: {done:?}");
            if own {
                done.unwrap();
                assert_eq!(all(&path), files(&[("Game.srm", C), ("Game.srm.conflict", B)]), "{case}");
            } else {
                assert!(save_conflict(&done.unwrap_err()).is_some(), "{case}");
                assert_eq!(all(&path), files(&[("Game.srm", C), ("Game.srm.conflict", there), ("Game.srm.conflict-2", B)]), "{case}");
            }
        }
    }

    /// Same size, same time, same inode: only the bytes say whose it is.
    #[test]
    fn a_foreign_save_with_the_same_look_is_seen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Game.srm");
        fs::write(&path, A).unwrap();
        let time = fs::metadata(&path).unwrap().modified().unwrap();
        let mut f = fs::OpenOptions::new().write(true).open(&path).unwrap();
        f.write_all(C).unwrap();
        f.set_modified(time).unwrap();
        drop(f);
        assert!(save_conflict(&publish_save(&path, B, &known(A), None).unwrap_err()).is_some());
        assert_eq!(all(&path), files(&[("Game.srm", C), ("Game.srm.conflict", B)]));
    }

    #[test]
    fn a_save_that_arrives_in_the_middle_stays() {
        for (there, step, after) in [
            (A, "save-set-aside", vec![("Game.srm", D), ("Game.srm.conflict", B)]),
            (A, "save-checked", vec![("Game.srm", D), ("Game.srm.conflict", B)]),
            (C, "save-written-beside", vec![("Game.srm", D), ("Game.srm.conflict", B)]),
            (C, "save-set-aside", vec![("Game.srm", D), ("Game.srm.conflict", C), ("Game.srm.conflict-2", B)]),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("Game.srm");
            fs::write(&path, there).unwrap();
            let at = path.clone();
            on_save_step(&path, move |s| {
                if s == step {
                    fs::write(&at, D).unwrap();
                }
            });
            let e = publish_save(&path, B, &known(A), None).unwrap_err();
            assert!(save_conflict(&e).is_some(), "{step}: {e}");
            assert_eq!(all(&path), files(&after), "{step}");
        }
    }

    #[test]
    fn a_failed_sync_is_no_success_and_the_next_write_knows_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Game.srm");
        fs::write(&path, A).unwrap();
        on_save_step(&path, |s| dir_syncs_fail(s == "save-put-in-place"));
        assert_eq!(publish_save(&path, B, &known(A), None).unwrap_err().raw_os_error(), Some(libc::EIO));
        dir_syncs_fail(false);
        assert_eq!(fs::read(&path).unwrap(), B);
        on_save_step(&path, |_| ());
        publish_save(&path, D, &known(A), Some(B)).unwrap();
        settle_save(&path).unwrap();
        assert_eq!(all(&path), files(&[("Game.srm", D)]));
    }

    const CUT_OFF: &str = "POCKETUI_TEST_SAVE_CUT_OFF";

    /// The process ends at any step of a write; the next start finds the save from before or the new one, whole, and somebody
    /// else's untouched. The one after it finds the same.
    #[test]
    fn a_write_that_is_cut_off_is_finished_or_taken_back() {
        const OLD_EXFAT: &str = "POCKETUI_TEST_SAVE_OLD_EXFAT";
        if let Some(dir) = std::env::var_os(CUT_OFF) {
            let _card = std::env::var_os(OLD_EXFAT).map(|_| no_way::old_exfat());
            let _ = publish_save(&PathBuf::from(dir).join("Game.srm"), B, &known(A), None);
            return;
        }
        for (there, old_exfat) in [(A, false), (C, false), (A, true), (C, true)] {
            let _card = old_exfat.then(no_way::old_exfat);
            let (mut steps, mut old, mut new) = (0, 0, 0);
            for at in 1.. {
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("Game.srm");
                fs::write(&path, there).unwrap();
                let end = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "fsutil::publish_save_tests::a_write_that_is_cut_off_is_finished_or_taken_back"])
                    .env(CUT_OFF, dir.path())
                    .env("POCKETUI_TEST_KILL_AT", at.to_string())
                    .envs(old_exfat.then_some((OLD_EXFAT, "1")))
                    .output()
                    .unwrap()
                    .status;
                if end.success() {
                    break;
                }
                assert_eq!(end.signal(), Some(libc::SIGKILL));
                steps += 1;
                settle_save(&path).unwrap();
                let found = all(&path);
                assert!(found.iter().all(|(n, _)| !n.starts_with('.')), "step {at}: {found:?}");
                let now = fs::read(&path).unwrap();
                if there == C {
                    assert_eq!(now, C, "step {at}: {found:?}");
                } else {
                    assert_eq!(found.len(), 1, "step {at}: {found:?}");
                    assert!(now == A || now == B, "step {at}: {found:?}");
                    if now == A { old += 1 } else { new += 1 }
                }
                settle_save(&path).unwrap();
                assert_eq!(all(&path), found, "step {at}");
                publish_save(&path, D, &known(&now), None).unwrap();
                assert_eq!(fs::read(&path).unwrap(), D);
            }
            // Where nothing is moved out of the way there is one step less that somebody else's save goes through.
            assert!(if there == C { steps >= if old_exfat { 2 } else { 3 } } else { steps >= 4 && old > 0 && new > 0 }, "{steps} steps, {old} old, {new} new");
        }
    }

    /// exFAT on Linux 4.9, which can neither rename without replacing nor link: the first save, a later one, one over a write
    /// that failed and got through, and somebody else's in the place, there before or since.
    #[test]
    fn a_card_that_can_neither_rename_without_replacing_nor_link_takes_saves() {
        let _card = no_way::old_exfat();
        for (basis, there, tried, arrives, after) in [
            (Basis::Absent, None, None, None, vec![("Game.srm", B)]),
            (known(A), None, None, None, vec![("Game.srm", B)]),
            (known(A), Some(A), None, None, vec![("Game.srm", B)]),
            (known(A), Some(D), Some(D), None, vec![("Game.srm", B)]),
            (Basis::Absent, Some(C), None, None, vec![("Game.srm", C), ("Game.srm.conflict", B)]),
            (known(A), Some(C), None, None, vec![("Game.srm", C), ("Game.srm.conflict", B)]),
            (known(A), Some(A), None, Some("save-written-beside"), vec![("Game.srm", C), ("Game.srm.conflict", B)]),
            (known(A), Some(A), None, Some("save-copied"), vec![("Game.srm", C), ("Game.srm.conflict", B)]),
            (Basis::Absent, None, None, Some("save-checked"), vec![("Game.srm", C), ("Game.srm.conflict", B)]),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("Game.srm");
            if let Some(b) = there {
                fs::write(&path, b).unwrap();
            }
            assert_eq!(rename_no_replace(&dir.path().join("none"), &dir.path().join("to")).unwrap_err().kind(), io::ErrorKind::NotFound);
            let at = path.clone();
            on_save_step(&path, move |s| {
                if Some(s) == arrives {
                    fs::write(&at, C).unwrap();
                } else {
                    // Whatever lay there is never missing and never empty on the way.
                    assert!(there.is_none() || fs::read(&at).is_ok_and(|b| !b.is_empty()), "{s}");
                }
            });
            let done = publish_save(&path, B, &basis, tried);
            let case = format!("{basis:?} {there:?} {tried:?} {arrives:?}: {done:?}");
            assert_eq!(all(&path), files(&after), "{case}");
            assert_eq!(done.is_ok(), after.len() == 1, "{case}");
            assert!(done.is_ok() || save_conflict(&done.unwrap_err()).is_some(), "{case}");
        }
        // The copy beside somebody else's goes on, and only over what the session wrote there.
        let dir = tempfile::tempdir().unwrap();
        let (path, kept) = (dir.path().join("Game.srm"), dir.path().join("Game.srm.conflict"));
        fs::write(&path, C).unwrap();
        fs::write(&kept, A).unwrap();
        publish_kept(&path, &kept, B, A, None).unwrap();
        assert_eq!(all(&path), files(&[("Game.srm", C), ("Game.srm.conflict", B)]));
        assert!(save_conflict(&publish_kept(&path, &kept, D, A, None).unwrap_err()).is_some());
        assert_eq!(all(&path), files(&[("Game.srm", C), ("Game.srm.conflict", B), ("Game.srm.conflict-2", D)]));
        // The name is taken: nothing is replaced. The strict rename stays strict.
        let refused = |r: io::Result<()>| r.unwrap_err().kind();
        assert_eq!(refused(rename_no_replace_guarded(&kept, &path)), io::ErrorKind::AlreadyExists);
        assert_eq!(refused(rename_no_replace(&kept, &dir.path().join("free"))), io::ErrorKind::Unsupported);
        rename_no_replace_guarded(&kept, &dir.path().join("free")).unwrap();
        assert_eq!(fs::read(dir.path().join("free")).unwrap(), B);
    }

    /// The power goes at every step of a write on such a card, and what no sync had confirmed is lost, or part of it, the name
    /// of the save included: the next start finds the save from before or the new one, whole. Settling twice changes nothing.
    #[test]
    fn a_power_cut_on_such_a_card_leaves_the_old_save_or_the_new_one() {
        use crate::durable::sim::{every_cut, Loss};
        let _card = no_way::old_exfat();
        for there in [Some(A), None, Some(C)] {
            let start = tempfile::tempdir().unwrap();
            if let Some(b) = there {
                fs::write(start.path().join("Game.srm"), b).unwrap();
            }
            let basis = if there.is_none() { Basis::Absent } else { known(A) };
            let (mut old, mut new) = (0, 0);
            let setup = |c: &mut crate::durable::sim::Card| (c.fat, c.kernel) = (true, "4.9.170".into());
            let act = |dir: &Path| drop(publish_save(&dir.join("Game.srm"), B, &basis, None));
            every_cut(start.path(), setup, act, |left, cut, loss| {
                let path = left.join("Game.srm");
                let what = format!("{there:?}, cut at {cut:?}, {loss:?}: {:?}", all(&path));
                settle_save(&path).unwrap();
                let found = all(&path);
                assert!(found.iter().all(|(n, _)| !n.starts_with('.')), "{what}: {found:?}");
                let now = fs::read(&path).ok();
                if there == Some(C) {
                    assert_eq!(now.as_deref(), Some(C), "{what}");
                } else {
                    assert!(now.as_deref() == there || now.as_deref() == Some(B), "{what}: {found:?}");
                    assert!(found.len() <= 1, "{what}: {found:?}");
                    if now.as_deref() == Some(B) { new += 1 } else { old += 1 }
                    if cut.is_none() {
                        assert_eq!(now.as_deref(), Some(B), "a save that was called written: {what}");
                    }
                }
                settle_save(&path).unwrap();
                assert_eq!(all(&path), found, "{what}");
                assert!(!matches!(loss, Loss::Nothing) || there == Some(C) || cut.is_some() || found == files(&[("Game.srm", B)]));
            });
            assert!(there == Some(C) || (old > 0 && new > 0), "{there:?}: {old} old, {new} new");
        }
    }

    /// FAT can keep a renamed file's new name with no byte in it when the power goes: that is no save. The new one is the
    /// save if it still lies whole beside it, else the one that was set aside.
    #[test]
    fn an_emptied_save_gets_a_whole_one_back() {
        for (next, after) in [(None, A), (Some(B), B), (Some(&B[..0]), A)] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("Game.srm");
            let way = OnTheWay::new(&path, &known(A), B);
            fs::write(&way.prev, A).unwrap();
            if let Some(next) = next {
                fs::write(&way.next, next).unwrap();
            }
            fs::write(&path, b"").unwrap();
            settle_save(&path).unwrap();
            assert_eq!(all(&path), files(&[("Game.srm", after)]), "{next:?}");
        }
    }

    /// What a write replaces is only removed once the card has confirmed the renamed file: until then FAT may have nothing
    /// under its new name.
    #[test]
    fn the_replaced_save_stays_until_the_card_confirms_the_new_one() {
        use crate::durable::sim;
        let ways: [fn(&Path) -> io::Result<()>; 3] = [
            // A game's write.
            |path| {
                fs::write(path, A)?;
                publish_save(path, B, &known(A), None)
            },
            // A restore.
            |path| {
                let made = path.with_file_name("made");
                fs::write(path, A)?;
                fs::write(&made, B)?;
                swap_save(path, &made, Some(&sha256_hex(A)), &sha256_hex(B)).map(drop)
            },
            // The next start, which finishes a write.
            |path| {
                let way = OnTheWay::new(path, &known(A), B);
                fs::write(way.prev, A)?;
                fs::write(way.next, B)?;
                settle_save(path)
            },
        ];
        for (n, way) in ways.into_iter().enumerate() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("Game.srm");
            sim::insert(dir.path(), |c| c.rule = Some(Box::new(|op, _| (op == sim::Op::SyncFile).then_some(sim::Fault::Errno(libc::EIO)))));
            let done = way(&path);
            sim::eject();
            assert_eq!(done.map_err(|e| e.raw_os_error()), Err(Some(libc::EIO)), "way {n}: {:?}", all(&path));
            assert!(all(&path).iter().any(|(_, b)| b == A), "way {n}: {:?}", all(&path));
        }
    }

    /// What a cut-off write left can be damaged itself: the save that was set aside is what counts then, and what nobody can
    /// read locks the save instead of looking like none.
    #[test]
    fn a_damaged_leftover_never_becomes_the_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Game.srm");
        let way = OnTheWay::new(&path, &known(A), B);
        fs::write(&way.prev, A).unwrap();
        fs::write(&way.next, &B[..4]).unwrap();
        settle_save(&path).unwrap();
        assert_eq!(all(&path), files(&[("Game.srm", A)]));
        // Not what this write set aside: somebody else's.
        fs::rename(&path, dir.path().join("away")).unwrap();
        fs::remove_file(dir.path().join("away")).unwrap();
        fs::write(&way.prev, C).unwrap();
        fs::write(&way.next, B).unwrap();
        settle_save(&path).unwrap();
        assert_eq!(all(&path), files(&[("Game.srm", C), ("Game.srm.conflict", B)]));
        // Half of the very first save, with nothing set aside for it.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Game.srm");
        fs::write(OnTheWay::new(&path, &Basis::Absent, B).next, &B[..4]).unwrap();
        settle_save(&path).unwrap();
        assert_eq!(all(&path), files(&[]));
        // A folder where the file was: it can't be read, and that isn't "no save".
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Game.srm");
        fs::create_dir(&OnTheWay::new(&path, &known(A), B).prev).unwrap();
        assert!(settle_save(&path).is_err());
    }
}

/// Copies `from` to `to` unless something is at `to` already: the bytes go to a temporary file beside it, then
/// `rename_no_replace`, so `to` is whole or absent, and a file that is there (a player's own) is never replaced.
/// `Ok(true)` when it was copied, `Ok(false)` when `to` existed. Creates the folder.
pub fn copy_if_absent(from: &Path, to: &Path) -> io::Result<bool> {
    copy_if_absent_inner(from, to, true)
}

fn copy_if_absent_inner(from: &Path, to: &Path, durable: bool) -> io::Result<bool> {
    if fs::symlink_metadata(to).is_ok() {
        return Ok(false);
    }
    if let Some(dir) = parent_dir(to) {
        fs::create_dir_all(dir)?;
    }
    let (tmp, mut out) = create_temp(to)?;
    let done = (|| {
        io::copy(&mut File::open(from)?, &mut out)?;
        if durable {
            out.sync_all()?;
        }
        drop(out);
        rename_no_replace(&tmp, to)
    })();
    match done {
        Ok(()) => Ok(true),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            if e.kind() == io::ErrorKind::AlreadyExists {
                Ok(false)
            } else {
                Err(e)
            }
        }
    }
}

/// `bytes` as a new file at `path`: whole or not there at all, and what is at `path` already stays (`AlreadyExists`).
pub fn create_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let (tmp, mut out) = create_temp(path)?;
    out.write_all(bytes).and_then(|()| out.sync_all()).and_then(|()| rename_no_replace_guarded(&tmp, path)).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// Numbers the temporary files of this process.
static TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A new temporary file beside `path`, `<name>.<pid>-<n>.tmp`, made now: created exclusively and without following
/// links (`O_CREAT | O_EXCL | O_NOFOLLOW`), so whatever lies there already, a planted symlink included, is never
/// opened, written through or reused, and two writers of one file never share a temporary file.
fn create_temp(path: &Path) -> io::Result<(PathBuf, File)> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut last = io::Error::from(io::ErrorKind::AlreadyExists);
    for _ in 0..16 {
        let n = TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = with_suffix(path, &format!(".{}-{n}.tmp", std::process::id()));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&tmp)
        {
            Ok(f) => return Ok((tmp, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

#[cfg(test)]
thread_local! {
    /// Tests: the next write on this thread fails as a full card would.
    static FAIL_NEXT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Tests: makes the next [`write_atomic`] / [`replace_file`] on this thread fail (a full card), leaving the file as
/// it was.
#[cfg(test)]
pub fn fail_next_write() {
    FAIL_NEXT.set(true);
}

/// Tests: `POCKETUI_TEST_KILL_AT=<n>` ends this process with SIGKILL at the n-th write step (a power cut or `kill -9`
/// between two steps); `POCKETUI_TEST_KILL_LOG=<file>` lists every step reached, numbered. Nothing in other builds.
#[cfg(test)]
pub(crate) fn crash_point(step: &str) {
    static REACHED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let Some(at) = std::env::var("POCKETUI_TEST_KILL_AT").ok().and_then(|v| v.parse::<u32>().ok()) else { return };
    let n = REACHED.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    if let Some(log) = std::env::var_os("POCKETUI_TEST_KILL_LOG") {
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(log) {
            let _ = writeln!(f, "{n} {step}");
            let _ = f.sync_all();
        }
    }
    if n == at {
        // SAFETY: raise(2) with a signal number; SIGKILL ends the process at once, as a power cut ends the program.
        unsafe { libc::raise(libc::SIGKILL) };
    }
}

#[cfg(not(test))]
#[inline(always)]
pub(crate) fn crash_point(_: &str) {}

/// Writes of pocket-ui's own files that the card refused, the newest last: a full card, one that turned read-only, one
/// that fails. Settings, Favourites, Recently played, play time and the other lists used to log that and go on, so the
/// change was there until the next start and then gone without a word. pocket-ui looks here
/// ([`take_write_trouble`]) and says it once on the shelf. A failure of another kind (a folder that was just removed)
/// is not counted: it says nothing about the card.
static REFUSED: std::sync::Mutex<Vec<(PathBuf, crate::save_trouble::Trouble)>> = std::sync::Mutex::new(Vec::new());
/// At most this many are kept: every write fails on a read-only card, and only the newest matter.
const REFUSED_KEPT: usize = 16;

/// The kind of card trouble an error is, if it is one.
fn card_trouble(e: &io::Error) -> Option<crate::save_trouble::Trouble> {
    use crate::save_trouble::Trouble;
    match e.raw_os_error() {
        Some(libc::ENOSPC) | Some(libc::EDQUOT) => Some(Trouble::Full),
        Some(libc::EROFS) | Some(libc::EIO) | Some(libc::EACCES) | Some(libc::EPERM) => Some(Trouble::Unwritable),
        _ => None,
    }
}

fn note_refused(path: &Path, e: &io::Error) {
    let Some(trouble) = card_trouble(e) else { return };
    let mut refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
    refused.push((path.to_path_buf(), trouble));
    let extra = refused.len().saturating_sub(REFUSED_KEPT);
    refused.drain(..extra);
}

/// What is in the file at `path`, for a caller that writes over it and puts it back if a later step fails. `None` only when
/// nothing has the name. What couldn't be put back as it was is an error, never a missing file: a read the card refuses, a
/// folder, a link (one that leads nowhere would read as missing, and the write would replace it).
pub fn read_to_put_back(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
        Ok(m) if !m.is_file() => return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a plain file")),
        Ok(_) => {}
    }
    #[cfg(test)]
    if CANT_READ.with_borrow(|p| p.as_deref() == Some(path)) || refused_this_time(path) {
        return Err(io::Error::from_raw_os_error(libc::EIO));
    }
    fs::read(path).map(Some)
}

#[cfg(test)]
thread_local! {
    static CANT_READ: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Tests: [`read_to_put_back`] of `path` on this thread fails as on a bad spot of the card (EIO), until called with None.
#[cfg(test)]
pub fn card_cant_read(path: Option<&Path>) {
    CANT_READ.set(path.map(Path::to_path_buf));
}

#[cfg(test)]
thread_local! {
    static CANT_READ_ONCE: std::cell::RefCell<Option<(PathBuf, u32)>> = const { std::cell::RefCell::new(None) };
}

/// Tests: only the `nth` read of `path` from now on (1 is the next one) fails on this thread, whether [`read_to_put_back`] or
/// a [`read_json_or_backup`] asks: a card that refuses once and then answers. None: no read fails.
#[cfg(test)]
pub fn card_cant_read_once(at: Option<(&Path, u32)>) {
    CANT_READ_ONCE.set(at.map(|(path, nth)| (path.to_path_buf(), nth)));
}

#[cfg(test)]
fn refused_this_time(path: &Path) -> bool {
    CANT_READ_ONCE.with_borrow_mut(|at| match at {
        Some((p, nth)) if p == path && *nth > 0 => {
            *nth -= 1;
            *nth == 0
        }
        _ => false,
    })
}

/// Whether a write under `dir` was refused by the card since the last call, and how: the card is full
/// (`Trouble::Full`, it wins: freeing space helps) or can't be written to (`Trouble::Unwritable`). Takes those
/// writes, so each is told once; writes elsewhere stay for their own caller.
pub fn take_write_trouble(dir: &Path) -> Option<crate::save_trouble::Trouble> {
    use crate::save_trouble::Trouble;
    let mut refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
    let mut found = None;
    refused.retain(|(path, trouble)| {
        if !path.starts_with(dir) {
            return true;
        }
        if found != Some(Trouble::Full) {
            found = Some(*trouble);
        }
        false
    });
    found
}

/// Tests: every write under `dir` (on any thread, the card writer's too) fails with `errno`, as a full or read-only
/// card would, until [`card_works_again`].
#[cfg(test)]
static FAIL_UNDER: std::sync::Mutex<Vec<(PathBuf, i32)>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
pub fn card_refuses(dir: &Path, errno: i32) {
    FAIL_UNDER.lock().unwrap().push((dir.to_path_buf(), errno));
}

#[cfg(test)]
pub fn card_works_again(dir: &Path) {
    FAIL_UNDER.lock().unwrap().retain(|(d, _)| d != dir);
}

#[cfg(test)]
thread_local! {
    static FULL_AFTER: std::cell::RefCell<Option<(PathBuf, u32)>> = const { std::cell::RefCell::new(None) };
}

/// Tests: the card takes so many more writes of this one file on this thread, then none (ENOSPC), until called with None.
#[cfg(test)]
pub fn card_full_after(at: Option<(&Path, u32)>) {
    FULL_AFTER.set(at.map(|(path, writes)| (path.to_path_buf(), writes)));
}

#[cfg(test)]
fn full_by_now(path: &Path) -> bool {
    FULL_AFTER.with_borrow_mut(|at| match at {
        Some((p, 0)) => p == path,
        Some((p, left)) if p == path => {
            *left -= 1;
            false
        }
        _ => false,
    })
}

/// How a written file's folder gets its rename onto the card.
type SyncFolder = fn(&Path) -> io::Result<()>;

/// [`sync_dir`]: the data is safe by then, so a folder that can't be synced is not an error.
fn sync_dir_any(dir: &Path) -> io::Result<()> {
    sync_dir(dir);
    Ok(())
}

fn write_via_temp(path: &Path, bytes: &[u8], durable: Option<SyncFolder>, bulk: bool) -> io::Result<()> {
    let written = write_via_temp_inner(path, bytes, durable, bulk, |_, _| Ok(()));
    if let Err(e) = &written {
        note_refused(path, e);
    }
    written
}

/// [`write_atomic`] that gives up before the sync and the rename when `go_on` says no (a game took the card since the
/// write began): nothing is published, the temporary copy is removed, and the error is `Interrupted`.
pub fn write_atomic_while(path: &Path, bytes: &[u8], go_on: impl FnOnce() -> bool) -> io::Result<()> {
    let written = write_via_temp_inner(path, bytes, Some(sync_dir_any), false, |_, _| if go_on() { Ok(()) } else { Err(io::Error::new(io::ErrorKind::Interrupted, "held back")) });
    if let Err(e) = written.as_ref() {
        if e.kind() != io::ErrorKind::Interrupted {
            note_refused(path, e);
        }
    }
    written
}

/// Write an image file with its final mode and verify the temporary copy before publishing it.
pub(crate) fn write_verified_atomic(path: &Path, bytes: &[u8], sha256: &str, mode: Option<u32>) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    write_via_temp_inner(path, bytes, Some(sync_dir_any), false, |tmp, file| {
        if let Some(mode) = mode {
            file.set_permissions(fs::Permissions::from_mode(mode))?;
        }
        if crate::store::sha256_file(tmp)? != sha256 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "image file checksum mismatch"));
        }
        Ok(())
    })
}

/// `durable`: the file is synced before its rename, then the folder this way. None: neither.
fn write_via_temp_inner(path: &Path, bytes: &[u8], durable: Option<SyncFolder>, bulk: bool, verify: impl FnOnce(&Path, &File) -> io::Result<()>) -> io::Result<()> {
    #[cfg(test)]
    if let Some(errno) = FAIL_UNDER.lock().unwrap().iter().find(|(d, _)| path.starts_with(d)).map(|(_, e)| *e) {
        return Err(io::Error::from_raw_os_error(errno));
    }
    #[cfg(test)]
    if full_by_now(path) {
        return Err(io::Error::from_raw_os_error(libc::ENOSPC));
    }
    #[cfg(feature = "brick")]
    let _idle = if bulk { Some(crate::update::brick_io::IdleIo::enter()?) } else { None };
    let write = |f: &mut File, data: &[u8]| -> io::Result<()> {
        #[cfg(feature = "brick")]
        if bulk { return crate::update::brick_io::Pacer::new().write(data, f); }
        let _ = bulk;
        f.write_all(data)
    };
    let dir = parent_dir(path);
    if let Some(dir) = dir {
        fs::create_dir_all(dir)?;
    }
    let (tmp, mut f) = create_temp(path)?;
    crash_point("temporary file made");
    let written = (|| {
        #[cfg(test)]
        if FAIL_NEXT.replace(false) {
            return Err(io::Error::other("no space left (test)"));
        }
        #[cfg(test)]
        {
            write(&mut f, &bytes[..bytes.len() / 2])?;
            crash_point("half written");
            write(&mut f, &bytes[bytes.len() / 2..])?;
        }
        #[cfg(not(test))]
        write(&mut f, bytes)?;
        crash_point("written");
        verify(&tmp, &f)?;
        if durable.is_some() {
            f.sync_all()?;
            crash_point("synced");
        }
        drop(f);
        // rename replaces `path` itself, a link there included; it never writes through it.
        fs::rename(&tmp, path)
    })();
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    crash_point("renamed");
    // The rename itself lives in the directory.
    if let (Some(sync), Some(dir)) = (durable, dir) {
        sync(dir)?;
    }
    crash_point("folder synced");
    Ok(())
}

/// Every file system's dirty data on its disk: sync(2), for the card's FAT (no folder fsync) and saves spread over
/// two file systems. The one way pocket-ui calls it (`every_whole_system_flush_goes_through_flush_all`). Tests and
/// mock runs skip it: on a shared build computer it flushes every other job's writes too, and took longer than a
/// test's 20 s helper limit on a build computer (gate flakes, 09.11.). What a test checks never depends on it.
pub fn flush_all() {
    #[cfg(not(test))]
    if std::env::var_os("POCKETUI_MOCK").is_none() {
        // SAFETY: sync takes no arguments and cannot fail.
        unsafe { libc::sync() };
    }
}

/// A rename over a file in `dir` orders the new file's data before the rename: ext4 mounted with `auto_da_alloc` (its
/// default) and ordered or journalled data. Then a replace by rename needs no fsync of its own to never leave an empty
/// file. Read from `/proc/mounts`; anything else (another file system, those options off, no answer) says no.
pub fn rename_orders_data(dir: &Path) -> bool {
    let (Ok(mounts), Ok(dir)) = (fs::read_to_string("/proc/mounts"), fs::canonicalize(dir)) else { return false };
    rename_orders_data_in(&mounts, &dir)
}

/// [`rename_orders_data`] for the mount table `mounts` (the text of `/proc/mounts`).
fn rename_orders_data_in(mounts: &str, dir: &Path) -> bool {
    let entry = mounts
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let (_, at, kind, opts) = (f.next()?, f.next()?, f.next()?, f.next()?);
            // `/proc/mounts` writes a space in a mount point as \040.
            let at = PathBuf::from(at.replace("\\040", " "));
            dir.starts_with(&at).then(|| (at, kind.to_string(), opts.to_string()))
        })
        .max_by_key(|(at, _, _)| at.components().count());
    entry.is_some_and(|(_, kind, opts)| {
        kind == "ext4" && !opts.split(',').any(|o| o == "noauto_da_alloc" || o == "data=writeback")
    })
}

/// A folder's own entries (a rename into it, a new link) on the card. Some file systems refuse to sync a folder; that is
/// not an error.
pub fn sync_dir(dir: &Path) {
    #[cfg(test)]
    if DIR_SYNC_FAILS_ONCE.replace(false) {
        return;
    }
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: syncing a folder on this thread fails with EIO, as on a card with a writeback error.
    static DIR_SYNC_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Tests: the next sync of a folder on this thread gets the error, whether it looks at it or not, and none after it.
    static DIR_SYNC_FAILS_ONCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Tests: see `DIR_SYNC_FAILS_ONCE`.
#[cfg(test)]
pub(crate) fn dir_sync_fails_once() {
    DIR_SYNC_FAILS_ONCE.set(true);
}

/// Tests: see `DIR_SYNC_FAILS`.
#[cfg(test)]
pub(crate) fn dir_syncs_fail(fail: bool) {
    DIR_SYNC_FAILS.set(fail);
}

/// The exit save's proof (`exit_receipt`): the file at `path` holds exactly `expected`, read back from the card, not from
/// what the page cache kept of the write (`POSIX_FADV_DONTNEED` first; a file system that keeps its pages anyway still
/// proves the name, the size and the bytes). The whole file: a bad sector anywhere would make the state unloadable.
/// Err(InvalidData) when they differ, the read's own error otherwise.
pub fn verify_on_card(path: &Path, expected: &[u8]) -> io::Result<()> {
    use std::io::Read;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    use std::os::fd::AsRawFd;
    let mut f = File::open(path)?;
    let differs = |what: &str| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {what} differs from what was written", path.display()));
    if f.metadata()?.len() != expected.len() as u64 {
        return Err(differs("size"));
    }
    // SAFETY: an advisory call on our own open descriptor; failing is harmless (the read then may come from memory).
    #[cfg(any(target_os = "linux", target_os = "android"))]
    unsafe { libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    let mut buf = vec![0u8; 256 << 10];
    let mut at = 0;
    while at < expected.len() {
        let n = (expected.len() - at).min(buf.len());
        f.read_exact(&mut buf[..n])?;
        if buf[..n] != expected[at..at + n] {
            return Err(differs("content"));
        }
        at += n;
    }
    Ok(())
}

/// [`sync_dir`] for a caller that is about to remove the only other copy: a folder sync the file system doesn't do
/// (EINVAL, ENOTSUP, EBADF, EROFS, or a folder it won't open) is fine, a real error (EIO) is returned.
pub fn sync_dir_checked(dir: &Path) -> io::Result<()> {
    #[cfg(test)]
    if DIR_SYNC_FAILS.get() || DIR_SYNC_FAILS_ONCE.replace(false) {
        return Err(io::Error::from_raw_os_error(libc::EIO));
    }
    // A folder that can't even be opened for its sync: fine where the file system won't (a FUSE or vfat oddity), not
    // when the card says EIO or the folder is gone (review of the exit receipt).
    let d = match File::open(dir) {
        Ok(d) => d,
        Err(e) if matches!(e.raw_os_error(), Some(libc::EIO | libc::ENOENT)) => return Err(e),
        Err(_) => return Ok(()),
    };
    match d.sync_all() {
        Err(e) if matches!(e.raw_os_error(), Some(libc::EINVAL | libc::ENOTSUP | libc::EBADF | libc::EROFS)) => Ok(()),
        other => other,
    }
}

/// Everything below `dir` on the card, the folder itself last; links are not followed. For a program folder before a link
/// is switched to it (`update::install_app`): the switch reaches the card's journal within seconds, the programs' bytes only
/// when the kernel writes them back, up to half a minute later. A power cut in between would leave the link pointing at
/// empty programs.
pub fn sync_tree(dir: &Path) -> io::Result<()> {
    sync_tree_with(dir, &mut || {})
}

/// `sync_tree` that calls `each` after every file it made durable (the Updates page counts them; `count_files` is the total).
pub fn sync_tree_with(dir: &Path, each: &mut dyn FnMut()) -> io::Result<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        let kind = e.file_type()?;
        if kind.is_dir() {
            sync_tree_with(&e.path(), each)?;
        } else if kind.is_file() {
            File::open(e.path())?.sync_all()?;
            each();
        }
    }
    File::open(dir)?.sync_all()
}

/// The plain files `sync_tree` would sync below `path` (1 for a file itself, 0 for anything unreadable).
pub fn count_files(path: &Path) -> u64 {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => 1,
        Ok(m) if m.is_dir() => fs::read_dir(path).map_or(0, |entries| entries.flatten().map(|e| count_files(&e.path())).sum()),
        _ => 0,
    }
}

/// [`write_atomic`] for a value as pretty JSON, and the same bytes again as `<name>.bak` (after the file
/// itself, and only if the backup doesn't hold them yet). So there is always a last good copy to fall back
/// to if the file goes bad later (a card that lies about a flush, a tool that truncates it); a bad file is
/// never copied over it because only what was just serialized goes there.
pub fn write_json<T: serde::Serialize + ?Sized>(path: &Path, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    // A write of this file (or any other) handed to the card writer before this one lands first. Without a limit: an older
    // copy must never land after this one, and this write needs the same card anyway.
    wait_for_writes(None);
    write_json_bytes(path, &bytes)
}

/// [`write_json`] for a list that has to be on the card before the next step, its copy too ([`write_atomic_checked`]).
pub fn write_json_checked<T: serde::Serialize + ?Sized>(path: &Path, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    wait_for_writes(None);
    write_atomic_checked(path, &bytes)?;
    write_atomic_checked(&backup_path(path), &bytes)
}

fn write_json_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic(path, bytes)?;
    let bak = backup_path(path);
    if fs::read(&bak).ok().as_deref() != Some(bytes) {
        if let Err(e) = write_atomic(&bak, bytes) {
            eprintln!("fsutil: no backup of {}: {e}", path.display());
        }
    }
    Ok(())
}

/// [`write_json`] on the card writer, a thread of its own: the value is serialized now, the four `fsync`s happen
/// there. For the lists a game's end updates (recent games, play time), which used to hold the first shelf frame
/// after a Quit for as long as the card took (each `fsync` waits for the card's flush; on an SD card that is
/// 10 to 50 ms, docs/LATENCY.md). Writes land in the order they were handed in, a newer one of a file still
/// waiting replaces it, and every [`write_json`] (any file) waits for them first, so nothing written later is ever
/// overtaken by an older copy. [`settle`] waits for them (pocket-ui does before it exits, a backup before it reads).
pub fn write_json_soon<T: serde::Serialize + ?Sized>(path: &Path, value: &T) {
    let bytes = match serde_json::to_vec_pretty(value) {
        Ok(b) => b,
        Err(e) => return eprintln!("fsutil: {} not saved: {e}", path.display()),
    };
    let mut q = lock_queue();
    let _ = q.put(PendingWrite { path: path.to_path_buf(), bytes, done: None });
    if !q.writer {
        q.writer = std::thread::Builder::new().name("card-writer".into()).spawn(card_writer).is_ok();
        if !q.writer {
            // No thread to be had: write here, as before.
            let write = q.waiting.pop_back().expect("just queued");
            drop(q);
            finish_write(write);
            return;
        }
    }
    QUEUE_CHANGED.notify_all();
}

/// A checked queued write either reached the card, or a newer checked value replaced it before it started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteStatus {
    Saved,
    Superseded,
}

type WriteCompletion = Box<dyn FnOnce(io::Result<WriteStatus>) + Send>;

/// Queues a write without waiting for SD I/O; `done` receives its actual I/O result on the card writer. When a
/// newer checked value replaces a waiting one, the old callback receives `Ok(Superseded)` (not a save receipt),
/// possibly on this thread. Only the newest callback stays queued, so key repeat cannot accumulate callbacks.
/// An unchecked replacement retains that callback and reports the final file write. Callbacks must not block.
/// Serialization or worker-start failure returns Err now, without calling `done` or writing on this thread.
pub fn write_json_checked_soon<T: serde::Serialize + ?Sized>(path: &Path, value: &T, done: impl FnOnce(io::Result<WriteStatus>) + Send + 'static) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    let mut q = lock_queue();
    let replaced = q.put(PendingWrite { path: path.to_path_buf(), bytes, done: Some(Box::new(done)) });
    if !q.writer {
        match std::thread::Builder::new().name("card-writer".into()).spawn(card_writer) {
            Ok(_) => q.writer = true,
            Err(e) => {
                let _ = q.waiting.pop_back();
                drop(q);
                superseded(replaced);
                return Err(e);
            }
        }
    }
    QUEUE_CHANGED.notify_all();
    drop(q);
    superseded(replaced);
    Ok(())
}

fn superseded(done: Option<WriteCompletion>) {
    if let Some(done) = done {
        done(Ok(WriteStatus::Superseded));
    }
}

struct PendingWrite {
    path: PathBuf,
    bytes: Vec<u8>,
    done: Option<WriteCompletion>,
}

fn finish_write(write: PendingWrite) {
    let saved = write_json_bytes(&write.path, &write.bytes);
    if let Err(e) = &saved {
        eprintln!("fsutil: {} not saved: {e}", write.path.display());
    }
    if let Some(done) = write.done {
        done(saved.map(|()| WriteStatus::Saved));
    }
}

// Test-only progress probe: scope/reset regressions must reach the writer
// barrier while an older write is held, rather than hoping a thread ran in 100 ms.
#[cfg(test)]
static SETTLING_THREADS: std::sync::Mutex<Vec<std::thread::ThreadId>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
pub(crate) fn waiting_for_writes(thread: std::thread::ThreadId) -> bool {
    SETTLING_THREADS.lock().unwrap().contains(&thread)
}

#[cfg(test)]
struct SettlingThread(std::thread::ThreadId);
#[cfg(test)]
impl SettlingThread {
    fn observe() -> Self {
        let thread = std::thread::current().id();
        SETTLING_THREADS.lock().unwrap().push(thread);
        Self(thread)
    }
}
#[cfg(test)]
impl Drop for SettlingThread {
    fn drop(&mut self) {
        SETTLING_THREADS.lock().unwrap().retain(|t| *t != self.0);
    }
}

/// How long [`settle`] waits for the card writer. A card that stopped answering (pulled, broken) would otherwise hold its
/// caller for good: Android's suspend and a game's end (the system kills an app that doesn't answer), Power off, a
/// backup. A card that is only slow is done well within it: each queued list is a few `fsync`s of 10 to 50 ms.
pub const SETTLE_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Waits until everything handed to [`write_json_soon`] is on the card, at most [`SETTLE_LIMIT`]. Returns at once when
/// nothing is waiting. False: writes were still waiting at the limit (said on stderr); they land when the card answers.
pub fn settle() -> bool {
    #[cfg(test)]
    if let Some(limit) = SETTLE_LIMIT_HERE.get() {
        return settle_within(limit);
    }
    settle_within(SETTLE_LIMIT)
}

#[cfg(test)]
thread_local! {
    /// Tests: [`settle`]'s limit on this thread, for a caller's way when the card doesn't answer.
    static SETTLE_LIMIT_HERE: std::cell::Cell<Option<std::time::Duration>> = const { std::cell::Cell::new(None) };
}

/// Tests: see `SETTLE_LIMIT_HERE`.
#[cfg(test)]
pub(crate) fn settle_limit_on_this_thread(limit: Option<std::time::Duration>) {
    SETTLE_LIMIT_HERE.set(limit);
}

/// [`settle`] with its own limit.
fn settle_within(limit: std::time::Duration) -> bool {
    wait_for_writes(Some(limit))
}

/// Waits for the card writer to have nothing left, at most `limit` (None: for as long as it takes). True when it has.
pub(crate) fn wait_for_writes(limit: Option<std::time::Duration>) -> bool {
    let start = std::time::Instant::now();
    let mut q = lock_queue();
    #[cfg(test)]
    let _observer = (!q.waiting.is_empty() || q.busy).then(SettlingThread::observe);
    while !q.waiting.is_empty() || q.busy {
        let Some(limit) = limit else {
            q = QUEUE_CHANGED.wait(q).unwrap_or_else(|e| e.into_inner());
            continue;
        };
        let left = limit.saturating_sub(start.elapsed());
        if left.is_zero() {
            eprintln!("fsutil: the card writer still has {} write(s) after {} s; going on without them", q.waiting.len() + usize::from(q.busy), limit.as_secs_f32());
            return false;
        }
        q = QUEUE_CHANGED.wait_timeout(q, left).unwrap_or_else(|e| e.into_inner()).0;
    }
    true
}

struct Queue {
    waiting: std::collections::VecDeque<PendingWrite>,
    /// The writer has taken a write and not finished it.
    busy: bool,
    /// The writer thread runs.
    writer: bool,
}

impl Queue {
    fn put(&mut self, write: PendingWrite) -> Option<WriteCompletion> {
        if let Some(old) = self.waiting.iter_mut().find(|old| old.path == write.path) {
            old.bytes = write.bytes;
            return write.done.and_then(|done| old.done.replace(done));
        }
        self.waiting.push_back(write);
        None
    }
}

static QUEUE: std::sync::Mutex<Queue> = std::sync::Mutex::new(Queue { waiting: std::collections::VecDeque::new(), busy: false, writer: false });
static QUEUE_CHANGED: std::sync::Condvar = std::sync::Condvar::new();

fn lock_queue() -> std::sync::MutexGuard<'static, Queue> {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Tests: the card writer takes this much longer over a write of the path (a slow card), once, so a test can see who
/// waits for it.
#[cfg(test)]
static SLOW_WRITES: std::sync::Mutex<Vec<(PathBuf, std::time::Duration)>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
pub fn slow_write_of(path: &Path, extra: std::time::Duration) {
    SLOW_WRITES.lock().unwrap_or_else(|e| e.into_inner()).push((path.to_path_buf(), extra));
}

#[cfg(test)]
fn slow_card(path: &Path) {
    let extra = {
        let mut slow = SLOW_WRITES.lock().unwrap_or_else(|e| e.into_inner());
        slow.iter().position(|(p, _)| p == path).map(|i| slow.remove(i).1)
    };
    if let Some(extra) = extra {
        std::thread::sleep(extra);
    }
}

fn card_writer() {
    let mut q = lock_queue();
    loop {
        match q.waiting.pop_front() {
            Some(write) => {
                q.busy = true;
                drop(q);
                // Latency trace: what the card took for it (the shelf no longer waits for this).
                let path = crate::trace::on().then(|| write.path.clone());
                #[cfg(test)]
                slow_card(&write.path);
                finish_write(write);
                if let Some(path) = path {
                    crate::trace::step(&format!("card writer: {} on the SD card", path.file_name().unwrap_or_default().to_string_lossy()));
                }
                q = lock_queue();
                q.busy = false;
                QUEUE_CHANGED.notify_all();
            }
            None => q = QUEUE_CHANGED.wait(q).unwrap_or_else(|e| e.into_inner()),
        }
    }
}

/// Deletes a file written by [`write_json`] together with its backup. True when both are gone.
pub fn remove_json(path: &Path) -> bool {
    // Deletion must follow earlier queued writes just like write_json does.
    // Otherwise a pending Options change can recreate an override after reset
    // or after moving its settings to the whole console. Without a limit, as `write_json`.
    wait_for_writes(None);
    let remove = |p: &Path| match fs::remove_file(p) {
        Ok(()) => true,
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    };
    remove(&backup_path(path)) && remove(path)
}

/// What one copy of a saved file says.
pub(crate) enum Copy<T> {
    Good(T),
    /// There certainly is no such file.
    Missing,
    /// It was read whole, and it isn't what was saved (0 bytes, cut off, wrong shape).
    Damaged(String),
    /// The card gave no answer, or something that is no file has the name: what was saved isn't known.
    NoAnswer(io::Error),
}

pub(crate) fn read_copy<T: serde::de::DeserializeOwned>(path: &Path) -> Copy<T> {
    #[cfg(test)]
    if refused_this_time(path) || no_answer::asked(path, no_answer::Ask::Read) {
        return match certainly_missing(path) {
            Ok(true) => Copy::Missing,
            _ => Copy::NoAnswer(io::Error::from_raw_os_error(libc::EIO)),
        };
    }
    match fs::read(path) {
        Ok(bytes) if bytes.is_empty() => Copy::Damaged("0 bytes".into()),
        Ok(bytes) => serde_json::from_slice(&bytes).map_or_else(|e| Copy::Damaged(e.to_string()), Copy::Good),
        Err(e) if e.kind() == io::ErrorKind::NotFound => match certainly_missing(path) {
            Ok(true) => Copy::Missing,
            // A link that leads nowhere is there.
            Ok(false) => Copy::NoAnswer(e),
            Err(e) => Copy::NoAnswer(e),
        },
        Err(e) => Copy::NoAnswer(e),
    }
}

/// Whether nothing has the name `path`. An error is no answer: `Path::exists` says "no" to that too.
pub fn certainly_missing(path: &Path) -> io::Result<bool> {
    #[cfg(test)]
    if no_answer::asked(path, no_answer::Ask::Look) {
        return Err(io::Error::from_raw_os_error(libc::EIO));
    }
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e),
    }
}

/// What a [`write_json`] file and its last good copy say together ([`read_kept`]).
#[derive(Clone, Debug, PartialEq)]
pub enum Kept<T> {
    /// The file itself.
    Good(T),
    /// There certainly is no file: never saved, or deleted to reset things (a copy that was left says nothing then).
    Missing,
    /// The file was read and is damaged; this is its last good copy.
    Restored(T),
    /// The file was read and is damaged, and its copy is as well or certainly isn't there.
    Damaged,
    /// The card gave no answer about the file, or about the copy a damaged file needs, so nobody knows what is saved. Its last
    /// good copy, where that can be read, is something to show. It may be an older one: never save it over the file.
    Unclear(Option<T>),
}

/// Reads a [`write_json`] file and says how sure the answer is, for whoever writes it again. What can't be used is said on
/// stderr.
pub fn read_kept<T: serde::de::DeserializeOwned>(path: &Path) -> Kept<T> {
    let (why, unclear) = match read_copy(path) {
        Copy::Good(v) => return Kept::Good(v),
        Copy::Missing => return Kept::Missing,
        Copy::Damaged(why) => (why, false),
        Copy::NoAnswer(e) => (e.to_string(), true),
    };
    eprintln!("fsutil: {} is unreadable ({why}); trying the backup", path.display());
    let bak = backup_path(path);
    let (why, no_copy) = match read_copy(&bak) {
        Copy::Good(v) => {
            eprintln!("fsutil: using the last good copy {}", bak.display());
            return if unclear { Kept::Unclear(Some(v)) } else { Kept::Restored(v) };
        }
        Copy::Missing => (io::Error::from(io::ErrorKind::NotFound).to_string(), false),
        Copy::Damaged(why) => (why, false),
        Copy::NoAnswer(e) => (e.to_string(), true),
    };
    eprintln!("fsutil: no usable backup of {} ({why})", path.display());
    if unclear || no_copy { Kept::Unclear(None) } else { Kept::Damaged }
}

/// The JSON in `path`, to show or use. No file means `None` without a word (first start, or the file was deleted to reset
/// things). A file that is there but can't be used is reported, and then the backup is tried; so is one the card gives no
/// answer about. `None` only when that fails as well. Who writes the file again from what it held asks [`read_to_change`].
pub fn read_json_or_backup<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    match read_kept(path) {
        Kept::Good(v) | Kept::Restored(v) => Some(v),
        Kept::Missing | Kept::Damaged => None,
        Kept::Unclear(shown) => shown,
    }
}

/// What a change to the file at `path` starts from: what is saved, or `None` when nothing is (or nothing of it can be used, and
/// the damaged files are kept beside it, [`keep_damaged`]). An error: the card gives no answer, so a write could replace the
/// only copy with less. Nothing may be written then; the player hears of it as of any refused save ([`take_write_trouble`]).
/// Waits for the card writer first, so a change handed to it is part of the answer.
pub fn read_to_change<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    wait_for_writes(None);
    read_base(path)
}

/// [`read_to_change`] without the wait, for a caller that queues its own write of the file.
pub(crate) fn read_base<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match read_kept(path) {
        Kept::Good(v) => Ok(Some(v)),
        Kept::Missing => Ok(None),
        Kept::Restored(v) => keep_damaged::<T>(path).map(|()| Some(v)),
        Kept::Damaged => keep_damaged::<T>(path).map(|()| None),
        Kept::Unclear(_) => Err(refuse_unread(path)),
    }
}

/// The error of a save that has to wait because the card doesn't say what `path` holds, told like any refused write.
pub(crate) fn refuse_unread(path: &Path) -> io::Error {
    let e = io::Error::from_raw_os_error(libc::EIO);
    eprintln!("fsutil: {} can't be read now, so nothing is written over it", path.display());
    note_refused(path, &e);
    e
}

/// [`note_refused`] for a save that was given up before its write, whatever the error is.
fn note_unsaved(path: &Path, e: &io::Error) {
    if card_trouble(e).is_some() {
        note_refused(path, e);
    } else {
        note_refused(path, &io::Error::from_raw_os_error(libc::EIO));
    }
}

/// How many damaged copies of one file are kept beside it.
const DAMAGED_MAX: u32 = 99;

/// Before a save replaces a damaged file: copies the file and its last good copy, whichever is damaged as a `T`, to
/// `<name>.damaged` (`-2`, `-3` ...), never over one that is there, and the same content only once. The originals stay, so a
/// power cut before the save leaves things as they were. An error: one can't be kept, so the save has to wait.
pub fn keep_damaged<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<()> {
    let kept = [path.to_path_buf(), backup_path(path)].iter().try_for_each(|copy| match read_copy::<T>(copy) {
        Copy::Good(_) | Copy::Missing => Ok(()),
        Copy::Damaged(_) => keep_beside(copy),
        Copy::NoAnswer(e) => Err(e),
    });
    if let Err(e) = &kept {
        eprintln!("fsutil: {} is damaged and can't be kept, so it isn't replaced: {e}", path.display());
        note_unsaved(path, e);
    }
    kept
}

fn keep_beside(damaged: &Path) -> io::Result<()> {
    let bytes = fs::read(damaged)?;
    if bytes.is_empty() {
        return Ok(());
    }
    for n in 1..=DAMAGED_MAX {
        let to = with_suffix(damaged, &if n == 1 { ".damaged".to_string() } else { format!(".damaged-{n}") });
        let mut new = match fs::OpenOptions::new().write(true).create_new(true).open(&to) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if fs::read(&to).is_ok_and(|b| b == bytes) {
                    return Ok(());
                }
                continue;
            }
            Err(e) => return Err(e),
        };
        if let Err(e) = new.write_all(&bytes).and_then(|()| new.sync_all()) {
            // Made by us just now, and not the whole copy.
            let _ = fs::remove_file(&to);
            return Err(e);
        }
        eprintln!("fsutil: {} is damaged; kept as {}", damaged.display(), to.display());
        return Ok(());
    }
    Err(io::Error::other(format!("{}: too many damaged copies beside it", damaged.display())))
}

/// Tests: a card that gives no answer about some files, on any thread, until the guard is dropped.
#[cfg(test)]
pub(crate) mod no_answer {
    use super::*;

    #[derive(Clone, Copy, PartialEq)]
    pub(crate) enum Ask {
        /// What is in the file.
        Read,
        /// Whether there is one.
        Look,
    }

    static NOW: std::sync::Mutex<Vec<(PathBuf, bool)>> = std::sync::Mutex::new(Vec::new());

    pub(crate) struct Fault(Vec<PathBuf>);

    impl Drop for Fault {
        fn drop(&mut self) {
            NOW.lock().unwrap().retain(|(p, _)| !self.0.contains(p));
        }
    }

    fn set(files: &[PathBuf], looks: bool) -> Fault {
        NOW.lock().unwrap().extend(files.iter().map(|f| (f.clone(), looks)));
        Fault(files.to_vec())
    }

    /// Reading these fails with EIO.
    pub(crate) fn reads(files: &[PathBuf]) -> Fault {
        set(files, false)
    }

    /// Reading these and looking for them fails with EIO.
    pub(crate) fn reads_and_looks(files: &[PathBuf]) -> Fault {
        set(files, true)
    }

    pub(super) fn asked(path: &Path, what: Ask) -> bool {
        NOW.lock().unwrap().iter().any(|(p, looks)| p == path && (what == Ask::Read || *looks))
    }
}

/// Whether something that is no file has the name of a [`write_json`] file and none was ever saved there: that writes a
/// plain file, and a copy beside it. For settings.json: a folder without a copy is what kept a first start from ending, not
/// the damaged settings of a Pocket in use.
pub fn never_saved(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| !m.is_file()) && fs::symlink_metadata(backup_path(path)).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

/// How old a temporary file of a writer that still runs (or of a process that now has its pid) must be before
/// [`reap_temp_files`] takes it: the slowest atomic write (a 40 MB state on a slow card) takes seconds.
pub const TEMP_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// The pid in a temporary file name of [`create_temp`]'s: `<name>.<pid>-<n>.tmp` with a name before it, nothing else.
pub fn temp_owner(file_name: &str) -> Option<i32> {
    let rest = file_name.strip_suffix(".tmp")?;
    let (head, n) = rest.rsplit_once('-')?;
    let (name, pid) = head.rsplit_once('.')?;
    let digits = |s: &str| !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit());
    (!name.is_empty() && digits(pid) && digits(n)).then(|| pid.parse().ok()).flatten()
}

/// Whether process `pid` exists (`kill(pid, 0)`: it does when that works or is refused for lack of rights).
fn process_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    // SAFETY: signal 0 only asks whether the process exists.
    let alive = unsafe { libc::kill(pid, 0) } == 0;
    alive || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Removes the temporary files of [`write_atomic`] / [`replace_file`] below `dir` (to `depth` folders down) whose
/// writer is gone: an exit or a kill between creating one and renaming it leaves it for ever
/// (once sixteen `battery-history.bin.<pid>-0.tmp` on the device). Only names of exactly that shape go, and only when
/// their process doesn't hold them open and either is no longer running or the file is older than `max_age` (a pid
/// used again by another process). A live writer's file is never touched. Links are not followed. Returns the
/// files removed.
pub fn reap_temp_files(dir: &Path, depth: usize, max_age: std::time::Duration) -> Vec<PathBuf> {
    let mut gone = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else { return gone };
    for e in entries.flatten() {
        let Ok(kind) = e.file_type() else { continue };
        let path = e.path();
        if kind.is_dir() {
            if depth > 0 {
                gone.extend(reap_temp_files(&path, depth - 1, max_age));
            }
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        let Some(pid) = e.file_name().to_str().and_then(temp_owner) else { continue };
        if held_open_by(pid, &path) {
            continue;
        }
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age >= max_age);
        if (!process_alive(pid) || old) && fs::remove_file(&path).is_ok() {
            gone.push(path);
        }
    }
    gone
}

/// [`reap_temp_files`] on the data folder (five folders down: `states-v2/<system>/...`), on a thread of its own a
/// minute after the start, so nothing of it meets the first frames or a game's start. One log line when it took any.
pub fn reap_temp_files_soon(data_dir: PathBuf) {
    let _ = std::thread::Builder::new().name("temp-reaper".into()).spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(60));
        let gone = reap_temp_files(&data_dir, 5, TEMP_MAX_AGE);
        if !gone.is_empty() {
            let names: Vec<String> = gone.iter().take(4).map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
            println!("fsutil: removed {} temporary file(s) of interrupted writes ({}{})", gone.len(), names.join(", "), if gone.len() > 4 { ", ..." } else { "" });
        }
    });
}

/// What tells one version of a file from another: which file it is (device, inode), when it was last changed and how
/// long it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    dev: u64,
    ino: u64,
    mtime: i64,
    mtime_ns: i64,
    len: u64,
}

/// The [`Stamp`] of `path` now; None when there is no such file.
pub fn stamp(path: &Path) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let m = fs::metadata(path).ok()?;
    Some(Stamp {
        dev: m.dev(),
        ino: m.ino(),
        mtime: m.mtime(),
        mtime_ns: m.mtime_nsec(),
        len: m.len(),
    })
}

/// Whether process `pid` has `path` open (Linux, `/proc/<pid>/fd`); false where that can't be read.
pub fn held_open_by(pid: i32, path: &Path) -> bool {
    let Ok(target) = fs::canonicalize(path) else { return false };
    fs::read_dir(format!("/proc/{pid}/fd"))
        .into_iter()
        .flatten()
        .flatten()
        .any(|fd| fs::read_link(fd.path()).is_ok_and(|l| l == target))
}

/// Waits (up to `within`) for a write that was asked for to be complete: `path` is another file than `before` (its
/// [`Stamp`] taken just before the writer was asked) or has changed since, it isn't empty, it looks the same twice
/// `poll` apart, and the process `writer` (when known) no longer has it open. A file that was merely written a moment
/// before the request, or one still being written with a pause in between, is no confirmation.
pub fn wait_new_version(path: &Path, before: Option<Stamp>, within: std::time::Duration, poll: std::time::Duration, writer: Option<i32>) -> bool {
    let end = std::time::Instant::now() + within;
    let mut last = None;
    loop {
        let now = stamp(path).filter(|s| Some(*s) != before && s.len > 0);
        if now.is_some() && now == last && !writer.is_some_and(|pid| held_open_by(pid, path)) {
            return true;
        }
        last = now;
        if std::time::Instant::now() + poll > end {
            return false;
        }
        std::thread::sleep(poll);
    }
}

/// Verified `(st_dev, st_ino)` directory identity recorded during scan and re-checked before apply.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DirId {
    pub dev: u64,
    pub ino: u64,
}

/// SHA-256 of `bytes`, in lower-case hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// An exclusive `flock(2)` on an open file, let go when this is dropped (or the process ends). It derefs to the file.
///
/// The lock belongs to the open file description, not to one descriptor: a helper another thread is just starting holds a
/// copy between its `fork` and its `exec` (close-on-exec only acts at the `exec`), and closing the file here would leave
/// the lock taken until then. The next non-blocking try would find it busy though its owner is done. So the drop unlocks
/// first, and every `flock` that ends with a value goes through here.
#[cfg(unix)]
#[derive(Debug)]
pub struct FlockGuard(File);

#[cfg(unix)]
impl FlockGuard {
    /// The lock on `file`, waiting for whoever holds it.
    pub fn wait(file: File) -> io::Result<FlockGuard> {
        while !flock_once(&file, libc::LOCK_EX)? {}
        Ok(FlockGuard(file))
    }

    /// The lock on `file` if nobody holds it now; `Ok(None)` when it is busy.
    pub fn try_lock(file: File) -> io::Result<Option<FlockGuard>> {
        Ok(flock_once(&file, libc::LOCK_EX | libc::LOCK_NB)?.then(|| FlockGuard(file)))
    }

    /// The lock on `file`, asked for again every `every` until `give_up` says so (`Ok(None)`).
    pub fn poll(file: File, every: std::time::Duration, mut give_up: impl FnMut() -> bool) -> io::Result<Option<FlockGuard>> {
        FlockGuard::poll_for(file, libc::LOCK_EX, every, &mut give_up)
    }

    /// [`FlockGuard::poll`] for a lock that many may have at once, and nobody with it alone.
    pub fn poll_shared(file: File, every: std::time::Duration, mut give_up: impl FnMut() -> bool) -> io::Result<Option<FlockGuard>> {
        FlockGuard::poll_for(file, libc::LOCK_SH, every, &mut give_up)
    }

    fn poll_for(file: File, op: libc::c_int, every: std::time::Duration, give_up: &mut dyn FnMut() -> bool) -> io::Result<Option<FlockGuard>> {
        while !flock_once(&file, op | libc::LOCK_NB)? {
            if give_up() {
                return Ok(None);
            }
            std::thread::sleep(every);
        }
        Ok(Some(FlockGuard(file)))
    }
}

/// One `flock(2)` call, again after a signal: true with the lock, false when it is busy (`LOCK_NB`).
#[cfg(unix)]
fn flock_once(file: &File, op: libc::c_int) -> io::Result<bool> {
    use std::os::fd::AsRawFd;
    loop {
        // SAFETY: flock on a descriptor `file` keeps open.
        if unsafe { libc::flock(file.as_raw_fd(), op) } == 0 {
            return Ok(true);
        }
        let e = io::Error::last_os_error();
        match e.kind() {
            io::ErrorKind::Interrupted => {}
            io::ErrorKind::WouldBlock => return Ok(false),
            _ => return Err(e),
        }
    }
}

#[cfg(unix)]
impl Drop for FlockGuard {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        // SAFETY: the descriptor is open until the file itself drops, after this body.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

#[cfg(unix)]
impl std::ops::Deref for FlockGuard {
    type Target = File;
    fn deref(&self) -> &File {
        &self.0
    }
}

#[cfg(unix)]
impl std::ops::DerefMut for FlockGuard {
    fn deref_mut(&mut self) -> &mut File {
        &mut self.0
    }
}

/// Handle-relative filesystem operations (`*at` syscalls) bound to verified directory descriptors.
///
/// Every traversal resolves one normal component at a time with `O_NOFOLLOW`, so symlinks in any
/// ancestor cannot redirect reads, directory creation, temporary files, publication, or cleanup
/// outside an authorized root.
#[cfg(unix)]
pub mod dirfd {
    pub use super::DirId;

    use std::ffi::{CStr, CString, OsStr, OsString};
    use std::fs::File;
    use std::io::{self, Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::path::{Component, Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    const MSDOS_SUPER_MAGIC: u64 = 0x4d44;
    const EXFAT_SUPER_MAGIC: u64 = 0x2011_bab0;
    pub const FAT32_MAX_FILE_BYTES: u64 = u32::MAX as u64;

    #[cfg(test)]
    thread_local! {
        static FORCE_HARDLINK_UNLINK_FAIL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static FORCE_DIR_FSYNC_UNSUPPORTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static FORCE_SYNCFS_FAIL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static NO_NOREPLACE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static FAIL_STAT_OF: std::cell::RefCell<Option<OsString>> = const { std::cell::RefCell::new(None) };
    }

    /// Tests: the entry of this name can't be looked at on this thread (EIO), as on a damaged card.
    #[cfg(test)]
    pub(crate) fn stat_fails_for(name: Option<&str>) {
        FAIL_STAT_OF.with(|f| *f.borrow_mut() = name.map(OsString::from));
    }

    /// Where this thread's errno is.
    fn errno_ptr() -> *mut libc::c_int {
        // SAFETY: no preconditions; the pointer is valid as long as the thread is.
        #[cfg(target_os = "android")]
        return unsafe { libc::__errno() };
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        return unsafe { libc::__error() };
        #[cfg(not(any(target_os = "android", target_os = "macos", target_os = "ios")))]
        return unsafe { libc::__errno_location() };
    }

    #[cfg(test)]
    pub(crate) fn set_force_hardlink_unlink_fail(on: bool) {
        FORCE_HARDLINK_UNLINK_FAIL.set(on);
    }

    #[cfg(test)]
    pub(crate) fn set_force_dir_fsync_unsupported(on: bool) {
        FORCE_DIR_FSYNC_UNSUPPORTED.set(on);
    }

    /// Test seam: the kernel knows no `RENAME_NOREPLACE`.
    #[cfg(test)]
    pub(crate) fn set_no_noreplace(on: bool) {
        NO_NOREPLACE.set(on);
    }

    #[cfg(test)]
    pub(crate) fn set_force_syncfs_fail(on: bool) {
        FORCE_SYNCFS_FAIL.set(on);
    }

    /// Exact metadata identity of an open regular file descriptor.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub struct FileId {
        pub dev: u64,
        pub ino: u64,
        pub size: u64,
        pub mtime_sec: i64,
        pub mtime_nsec: i64,
        pub ctime_sec: i64,
        pub ctime_nsec: i64,
    }

    impl FileId {
        pub fn from_stat(st: &libc::stat) -> Self {
            Self {
                dev: st.st_dev as u64,
                ino: st.st_ino as u64,
                size: (st.st_size as i64).max(0) as u64,
                mtime_sec: st.st_mtime as i64,
                mtime_nsec: st.st_mtime_nsec as i64,
                ctime_sec: st.st_ctime as i64,
                ctime_nsec: st.st_ctime_nsec as i64,
            }
        }

        pub fn from_file(f: &File) -> io::Result<Self> {
            let st = fstat_raw(f.as_raw_fd())?;
            Ok(Self::from_stat(&st))
        }

        pub fn same_inode(&self, other: &Self) -> bool {
            self.dev == other.dev && self.ino == other.ino
        }
    }

    /// Parsed row from `/proc/self/mountinfo`.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct MountEntry {
        pub mount_id: u64,
        pub major_minor: (u32, u32),
        pub mount_root: PathBuf,
        pub mount_point: PathBuf,
        pub fstype: String,
        pub mount_source: String,
    }

    fn unescape_mount_field(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'\\' && i + 3 < bytes.len() {
                if let Ok(oct) = std::str::from_utf8(&bytes[i + 1..i + 4]) {
                    if let Ok(val) = u8::from_str_radix(oct, 8) {
                        out.push(val as char);
                        i += 4;
                        continue;
                    }
                }
            }
            out.push(bytes[i] as char);
            i += 1;
        }
        out
    }

    pub fn parse_mountinfo_line(line: &str) -> Option<MountEntry> {
        let (left, right) = line.split_once(" - ")?;
        let mut l = left.split(' ');
        let mount_id: u64 = l.next()?.parse().ok()?;
        let _parent_id = l.next()?;
        let (maj, min) = l.next()?.split_once(':')?;
        let major_minor = (maj.parse().ok()?, min.parse().ok()?);
        let mount_root = PathBuf::from(unescape_mount_field(l.next()?));
        let mount_point = PathBuf::from(unescape_mount_field(l.next()?));
        let mut r = right.split(' ');
        let fstype = unescape_mount_field(r.next()?);
        let mount_source = unescape_mount_field(r.next()?);
        Some(MountEntry { mount_id, major_minor, mount_root, mount_point, fstype, mount_source })
    }

    fn fd_mount_id(fd: libc::c_int) -> Option<u64> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let text = std::fs::read_to_string(format!("/proc/self/fdinfo/{fd}")).ok()?;
            for line in text.lines() {
                if let Some(rest) = line.strip_prefix("mnt_id:") {
                    return rest.trim().parse().ok();
                }
            }
            None
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            let _ = fd;
            None
        }
    }

    fn fd_canonical_path(fd: libc::c_int) -> Option<PathBuf> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            std::fs::read_link(format!("/proc/self/fd/{fd}")).ok()
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            let _ = fd;
            None
        }
    }

    fn mountinfo_entry(mnt_id: u64) -> Option<MountEntry> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let text = std::fs::read_to_string("/proc/self/mountinfo").ok()?;
            text.lines().filter_map(parse_mountinfo_line).find(|e| e.mount_id == mnt_id)
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            let _ = mnt_id;
            None
        }
    }

    /// Identity of an authorized root directory handle, including mount and subtree metadata.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct MountIdentity {
        pub dev: u64,
        pub ino: u64,
        pub mnt_id: Option<u64>,
        pub major_minor: Option<(u32, u32)>,
        pub mount_root: Option<PathBuf>,
        pub mount_point: Option<PathBuf>,
        pub mount_source: Option<String>,
        pub fstype: Option<String>,
        pub canonical_path: Option<PathBuf>,
        pub fs_rel_path: Option<PathBuf>,
    }

    impl MountIdentity {
        pub fn from_dir_fd(dir: &DirFd) -> io::Result<Self> {
            let st = dir.stat()?;
            let mnt_id = fd_mount_id(dir.as_raw_fd());
            let entry = mnt_id.and_then(mountinfo_entry);
            let canonical_path = fd_canonical_path(dir.as_raw_fd());
            let (major_minor, mount_root, mount_point, mount_source, fstype) = match entry {
                Some(e) => (Some(e.major_minor), Some(e.mount_root), Some(e.mount_point), Some(e.mount_source), Some(e.fstype)),
                None => (None, None, None, None, None),
            };
            let fs_rel_path = match (&canonical_path, &mount_point, &mount_root) {
                (Some(canon), Some(mp), Some(mr)) => canon.strip_prefix(mp).ok().map(|rel| {
                    if rel.as_os_str().is_empty() {
                        mr.clone()
                    } else {
                        mr.join(rel)
                    }
                }),
                _ => None,
            };
            Ok(Self {
                dev: st.st_dev as u64,
                ino: st.st_ino as u64,
                mnt_id,
                major_minor,
                mount_root,
                mount_point,
                mount_source,
                fstype,
                canonical_path,
                fs_rel_path,
            })
        }

        /// Whether two snapshots refer to the exact same mounted directory instance (used to detect
        /// card swaps, remounts, or symlink replacements between plan and apply).
        pub fn same_root(&self, other: &Self) -> bool {
            self.dev == other.dev
                && self.ino == other.ino
                && self.mnt_id == other.mnt_id
                && self.major_minor == other.major_minor
                && self.mount_root == other.mount_root
                && self.mount_source == other.mount_source
        }

        /// Whether two identities refer to the same underlying filesystem backing store.
        fn same_backing(&self, other: &Self) -> bool {
            match (self.major_minor, other.major_minor) {
                (Some(a), Some(b)) if a == b && a.0 != 0 => true,
                (Some(a), Some(b)) if a == b => {
                    self.dev == other.dev && self.mount_source == other.mount_source && self.fstype == other.fstype
                }
                _ => {
                    self.mount_source.as_deref().is_some_and(|s| s.starts_with("/dev/"))
                        && self.mount_source == other.mount_source
                }
            }
        }

        /// Whether two handles point to the exact same directory (including bind mounts and
        /// canonical symlink aliases).
        pub fn same_dir(&self, other: &Self) -> bool {
            if self.ino != 0 && self.dev == other.dev && self.ino == other.ino {
                return true;
            }
            if let (Some(a), Some(b)) = (&self.canonical_path, &other.canonical_path) {
                if a == b {
                    return true;
                }
            }
            if self.same_backing(other) {
                if let (Some(a), Some(b)) = (&self.fs_rel_path, &other.fs_rel_path) {
                    return a == b;
                }
            }
            false
        }

        /// Whether `self` is the same directory as `other` or an ancestor of `other` (including
        /// bind mounts and canonical aliases).
        pub fn contains(&self, other: &Self) -> bool {
            if self.same_dir(other) {
                return true;
            }
            if let (Some(a), Some(b)) = (&self.canonical_path, &other.canonical_path) {
                if b.starts_with(a) {
                    return true;
                }
            }
            if self.same_backing(other) {
                if let (Some(a), Some(b)) = (&self.fs_rel_path, &other.fs_rel_path) {
                    return b.starts_with(a);
                }
            }
            false
        }

        /// Whether `self` is a strict ancestor of `other` (contains `other`, not the same directory).
        pub fn strictly_contains(&self, other: &Self) -> bool {
            !self.same_dir(other) && self.contains(other)
        }

        /// Whether two roots refer to the same directory or overlapping subtrees (including bind
        /// mounts, canonical aliases, and the same block partition mounted in two places).
        pub fn overlaps(&self, other: &Self) -> bool {
            if self.contains(other) || other.contains(self) {
                return true;
            }
            // Same physical block device with unknown subtree paths: refuse conservatively.
            if self.same_backing(other)
                && (self.fs_rel_path.is_none() || other.fs_rel_path.is_none())
                && self.major_minor.is_some_and(|(maj, _)| maj != 0)
            {
                return true;
            }
            false
        }
    }

    /// Live space and limits of the filesystem holding an open directory handle.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct FsSpace {
        pub free_bytes: u64,
        pub total_bytes: u64,
        pub block_size: u64,
        pub max_file_size: Option<u64>,
        pub case_insensitive: bool,
    }

    impl FsSpace {
        pub fn round_up(&self, bytes: u64) -> u64 {
            round_to_cluster(bytes, self.block_size)
        }
    }

    pub fn round_to_cluster(bytes: u64, block_size: u64) -> u64 {
        if bytes == 0 {
            return 0;
        }
        let unit = block_size.max(1);
        bytes.div_ceil(unit).saturating_mul(unit)
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum EntryKind {
        File,
        Dir,
        Symlink,
        Other,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct DirEntryInfo {
        pub name: OsString,
        pub kind: EntryKind,
        pub size: u64,
        pub dev: u64,
        pub ino: u64,
    }

    #[derive(Debug)]
    pub enum PublishNoReplace {
        Published,
        AlreadyExists,
        /// Target is live under its final name (hardlink fallback succeeded), but removing the
        /// temporary name failed.
        PublishedTempLeftBehind(io::Error),
    }

    /// Advisory exclusive lock on a file inside a verified directory.
    pub use super::FlockGuard as FileLock;

    /// Open directory descriptor used to anchor every descendant operation safely.
    pub struct DirFd {
        fd: OwnedFd,
    }

    impl AsRawFd for DirFd {
        fn as_raw_fd(&self) -> libc::c_int {
            self.fd.as_raw_fd()
        }
    }

    fn fstat_raw(fd: libc::c_int) -> io::Result<libc::stat> {
        // SAFETY: zeroed stat struct populated by fstat on a valid descriptor.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd, &mut st) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(st)
    }

    fn c_single_component(name: &OsStr) -> io::Result<CString> {
        let bytes = name.as_bytes();
        if bytes.is_empty() || bytes == b"." || bytes == b".." || bytes.contains(&b'/') || bytes.contains(&0) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid directory entry name"));
        }
        CString::new(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid directory entry name"))
    }

    /// Verifies that `rel` is a non-empty relative path made solely of normal components.
    pub fn is_plain_relative(rel: &Path) -> bool {
        let mut any = false;
        for c in rel.components() {
            match c {
                Component::Normal(s) if !s.as_bytes().is_empty() && !s.as_bytes().contains(&0) => any = true,
                _ => return false,
            }
        }
        any
    }

    /// Advises the kernel to drop cached pages of `f` before read-back verification.
    pub fn drop_page_cache(f: &File) {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        unsafe {
            libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED);
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let _ = f;
    }

    impl DirFd {
        /// Opens an explicitly configured target root (allowing configured mount points / root aliases).
        pub fn open_root_allow_mount(path: &Path) -> io::Result<Self> {
            let c = CString::new(path.as_os_str().as_bytes())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid path"))?;
            // SAFETY: NUL-terminated path passed to open(2); result is checked for < 0.
            let raw = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
            if raw < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: raw is a fresh, open descriptor owned exclusively by this DirFd.
            Ok(Self { fd: unsafe { OwnedFd::from_raw_fd(raw) } })
        }

        /// Opens a directory root without following a symlink at its final component.
        pub fn open_root_no_follow(path: &Path) -> io::Result<Self> {
            let c = CString::new(path.as_os_str().as_bytes())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid path"))?;
            // SAFETY: NUL-terminated path passed to open(2); result is checked for < 0.
            let raw = unsafe {
                libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            };
            if raw < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: raw is a fresh, open descriptor owned exclusively by this DirFd.
            Ok(Self { fd: unsafe { OwnedFd::from_raw_fd(raw) } })
        }

        /// Opens an absolute directory path by walking every component from `/` with `O_NOFOLLOW`.
        /// Unlike `open_root_no_follow`, this rejects symlinks in every intermediate component as
        /// well as the final component.
        pub fn open_path_no_follow(path: &Path) -> io::Result<Self> {
            if !path.is_absolute() {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "path must be absolute"));
            }
            let mut cur = Self::open_root_allow_mount(Path::new("/"))?;
            for comp in path.components() {
                match comp {
                    Component::RootDir => {}
                    Component::Normal(name) => cur = cur.open_subdir(name)?,
                    _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, "non-normal path component")),
                }
            }
            Ok(cur)
        }

        /// Returns this open directory descriptor's `(st_dev, st_ino)` identity.
        pub fn dir_id(&self) -> io::Result<DirId> {
            let st = self.stat()?;
            Ok(DirId {
                dev: st.st_dev as u64,
                ino: st.st_ino as u64,
            })
        }

        /// Opens `root` (allowing configured mount aliases) and verifies its `(dev, ino)` identity.
        pub fn open_verified_root(root: &Path, expected: DirId) -> io::Result<Self> {
            let fd = Self::open_root_allow_mount(root)?;
            if fd.dir_id()? != expected {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "root directory identity changed",
                ));
            }
            Ok(fd)
        }

        /// Opens `root` without following a symlink at its final component and verifies `(dev, ino)`.
        pub fn open_verified_root_no_follow(root: &Path, expected: DirId) -> io::Result<Self> {
            let fd = Self::open_root_no_follow(root)?;
            if fd.dir_id()? != expected {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "root directory identity changed",
                ));
            }
            Ok(fd)
        }

        /// Opens `root` (re-checking `expected_root`), walks `rel` component-by-component with
        /// `O_NOFOLLOW`, and verifies that the final directory identity still matches `expected_dir`.
        pub fn open_verified_subdir(
            root: &Path,
            expected_root: DirId,
            rel: &Path,
            expected_dir: DirId,
            root_no_follow: bool,
        ) -> io::Result<Self> {
            let root_fd = if root_no_follow {
                Self::open_verified_root_no_follow(root, expected_root)?
            } else {
                Self::open_verified_root(root, expected_root)?
            };
            let dir_fd = if rel.as_os_str().is_empty() {
                root_fd
            } else {
                root_fd.open_rel_dir(rel)?
            };
            if dir_fd.dir_id()? != expected_dir {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "subdirectory identity changed",
                ));
            }
            Ok(dir_fd)
        }

        /// Opens or creates a destination directory anchored at verified `root`, walking every
        /// component of `rel` with `O_NOFOLLOW` and verifying `expected_dir` (or `existing_ancestor`
        /// when the leaf directory did not exist yet at scan time).
        pub fn open_or_ensure_verified_dst(
            root: &Path,
            expected_root: DirId,
            rel: &Path,
            expected_dir: Option<DirId>,
            existing_ancestor: Option<&(PathBuf, DirId)>,
        ) -> io::Result<(Self, Vec<Self>)> {
            let root_fd = Self::open_verified_root(root, expected_root)?;
            if let Some(exp) = expected_dir {
                let dir_fd = if rel.as_os_str().is_empty() {
                    root_fd
                } else {
                    root_fd.open_rel_dir(rel)?
                };
                if dir_fd.dir_id()? != exp {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "destination directory identity changed",
                    ));
                }
                Ok((dir_fd, Vec::new()))
            } else if rel.as_os_str().is_empty() {
                Ok((root_fd, Vec::new()))
            } else if let Some((anc_rel, anc_id)) = existing_ancestor {
                let anc_fd = if anc_rel.as_os_str().is_empty() {
                    root_fd
                } else {
                    root_fd.open_rel_dir(anc_rel)?
                };
                if anc_fd.dir_id()? != *anc_id {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "destination ancestor identity changed",
                    ));
                }
                let tail = rel.strip_prefix(anc_rel).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "ancestor prefix mismatch")
                })?;
                if tail.as_os_str().is_empty() {
                    Ok((anc_fd, Vec::new()))
                } else {
                    anc_fd.ensure_rel_dir(tail)
                }
            } else {
                root_fd.ensure_rel_dir(rel)
            }
        }

        /// Opens an independent descriptor pointing to the same directory (fresh readdir cursor).
        pub fn try_clone(&self) -> io::Result<Self> {
            let dot = c".";
            // SAFETY: self.fd is an open directory fd; "." opens an independent handle to it.
            let raw = unsafe {
                libc::openat(self.as_raw_fd(), dot.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC)
            };
            if raw < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: raw is a fresh, open descriptor owned exclusively by this DirFd.
            Ok(Self { fd: unsafe { OwnedFd::from_raw_fd(raw) } })
        }

        pub fn stat(&self) -> io::Result<libc::stat> {
            fstat_raw(self.as_raw_fd())
        }

        pub fn identity(&self) -> io::Result<MountIdentity> {
            MountIdentity::from_dir_fd(self)
        }

        pub fn fs_space(&self) -> io::Result<FsSpace> {
            // SAFETY: zeroed statvfs populated by fstatvfs on a valid open directory fd.
            let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
            if unsafe { libc::fstatvfs(self.as_raw_fd(), &mut st) } != 0 {
                return Err(io::Error::last_os_error());
            }
            let frsize = (st.f_frsize as u64).max(1);
            let free_bytes = (st.f_bavail as u64).saturating_mul(frsize);
            let total_bytes = (st.f_blocks as u64).saturating_mul(frsize);
            let mut block_size = (st.f_bsize as u64).max(frsize).max(4096);
            let mut max_file_size = None;
            let mut case_insensitive = false;
            #[cfg(any(target_os = "linux", target_os = "android"))]
            {
                // SAFETY: zeroed statfs populated by fstatfs on a valid open directory fd.
                let mut sfs: libc::statfs = unsafe { std::mem::zeroed() };
                if unsafe { libc::fstatfs(self.as_raw_fd(), &mut sfs) } == 0 {
                    let ftype = sfs.f_type as u64;
                    block_size = block_size.max(sfs.f_bsize.max(0) as u64);
                    if ftype == MSDOS_SUPER_MAGIC {
                        max_file_size = Some(FAT32_MAX_FILE_BYTES);
                        case_insensitive = true;
                    } else if ftype == EXFAT_SUPER_MAGIC {
                        case_insensitive = true;
                    }
                }
            }
            Ok(FsSpace { free_bytes, total_bytes, block_size, max_file_size, case_insensitive })
        }

        /// Opens a direct child directory without following symlinks.
        pub fn open_subdir(&self, name: &OsStr) -> io::Result<Self> {
            let c = c_single_component(name)?;
            // SAFETY: self.fd is an open directory fd; c is a validated single component.
            let raw = unsafe {
                libc::openat(
                    self.as_raw_fd(),
                    c.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if raw < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: raw is a fresh, open descriptor owned exclusively by this DirFd.
            Ok(Self { fd: unsafe { OwnedFd::from_raw_fd(raw) } })
        }

        /// Walks `rel` (empty or solely normal components) strictly without following symlinks.
        pub fn open_rel_dir(&self, rel: &Path) -> io::Result<Self> {
            let mut cur = self.try_clone()?;
            for comp in rel.components() {
                match comp {
                    Component::Normal(name) => cur = cur.open_subdir(name)?,
                    _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, "non-normal relative path")),
                }
            }
            Ok(cur)
        }

        /// Ensures `rel` exists beneath `self` using `mkdirat` + `openat(O_NOFOLLOW)` per component.
        /// Returns `(target_dir, dirs_to_sync)` where `dirs_to_sync` contains every parent where a
        /// new child was created plus each newly created directory, ordered parent-to-child.
        pub fn ensure_rel_dir(&self, rel: &Path) -> io::Result<(Self, Vec<Self>)> {
            let mut cur = self.try_clone()?;
            let mut created: Vec<Self> = Vec::new();
            for comp in rel.components() {
                let Component::Normal(name) = comp else {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, "non-normal relative path"));
                };
                match cur.open_subdir(name) {
                    Ok(child) => cur = child,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        let c = c_single_component(name)?;
                        // SAFETY: cur is an open directory fd; c is a validated single component.
                        let rc = unsafe { libc::mkdirat(cur.as_raw_fd(), c.as_ptr(), 0o755) };
                        let made_here = if rc == 0 {
                            true
                        } else {
                            let me = io::Error::last_os_error();
                            if me.kind() != io::ErrorKind::AlreadyExists {
                                return Err(me);
                            }
                            false
                        };
                        let child = cur.open_subdir(name)?;
                        if made_here {
                            created.push(cur);
                            created.push(child.try_clone()?);
                        }
                        cur = child;
                    }
                    Err(e) => return Err(e),
                }
            }
            Ok((cur, created))
        }

        /// `fstatat(..., AT_SYMLINK_NOFOLLOW)` for a single normal entry name in `self`.
        pub fn stat_entry(&self, name: &OsStr) -> io::Result<libc::stat> {
            let c = c_single_component(name)?;
            // SAFETY: self.fd is an open directory fd; st is zeroed before fstatat.
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            if unsafe { libc::fstatat(self.as_raw_fd(), c.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(st)
        }

        /// Opens a direct regular file child without following symlinks and validates `S_ISREG` on
        /// the open descriptor.
        pub fn open_file_read(&self, name: &OsStr) -> io::Result<(File, FileId)> {
            let c = c_single_component(name)?;
            // SAFETY: self.fd is an open directory fd; O_NONBLOCK prevents blocking on a FIFO.
            let raw = unsafe {
                libc::openat(
                    self.as_raw_fd(),
                    c.as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
                )
            };
            if raw < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: raw is a fresh open descriptor owned by File.
            let file = unsafe { File::from_raw_fd(raw) };
            let st = fstat_raw(file.as_raw_fd())?;
            if (st.st_mode as libc::mode_t & libc::S_IFMT) != libc::S_IFREG {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"));
            }
            Ok((file, FileId::from_stat(&st)))
        }

        /// Walks `rel` without following symlinks and opens the final regular file for reading.
        pub fn open_rel_file_read(&self, rel: &Path) -> io::Result<(File, FileId)> {
            if !is_plain_relative(rel) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "non-normal relative path"));
            }
            let name = rel.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing file name"))?;
            let parent = rel.parent().unwrap_or_else(|| Path::new(""));
            let dir = self.open_rel_dir(parent)?;
            dir.open_file_read(name)
        }

        /// Reads a direct regular file child up to `max_bytes`, failing if non-regular or larger.
        pub fn read_file_bounded(&self, name: &OsStr, max_bytes: u64) -> io::Result<Vec<u8>> {
            let (file, id) = self.open_file_read(name)?;
            if id.size > max_bytes {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "file exceeds maximum size"));
            }
            let mut out = Vec::with_capacity(id.size as usize);
            file.take(max_bytes + 1).read_to_end(&mut out)?;
            if out.len() as u64 > max_bytes {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "file grew past maximum size"));
            }
            Ok(out)
        }

        /// Walks `rel` without following symlinks and reads the final regular file up to `max_bytes`.
        pub fn read_rel_file_bounded(&self, rel: &Path, max_bytes: u64) -> io::Result<(Vec<u8>, FileId)> {
            let (file, id) = self.open_rel_file_read(rel)?;
            if id.size > max_bytes {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "file exceeds maximum size"));
            }
            let mut out = Vec::with_capacity(id.size as usize);
            file.take(max_bytes + 1).read_to_end(&mut out)?;
            if out.len() as u64 > max_bytes {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "file grew past maximum size"));
            }
            Ok((out, id))
        }

        /// Creates a new exclusive temporary file directly inside `self` without following links.
        pub fn create_temp_file(&self, prefix: &str, mode: u32) -> io::Result<(String, File, FileId)> {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let mut last = io::Error::from(io::ErrorKind::AlreadyExists);
            for _ in 0..32 {
                let n = SEQ.fetch_add(1, Ordering::Relaxed);
                let name = format!("{prefix}-{}-{n}.tmp", std::process::id());
                let c = c_single_component(OsStr::new(&name))?;
                // SAFETY: self.fd is an open directory fd; exclusive creation without following symlinks.
                let raw = unsafe {
                    libc::openat(
                        self.as_raw_fd(),
                        c.as_ptr(),
                        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                        mode as libc::c_uint,
                    )
                };
                if raw >= 0 {
                    // SAFETY: raw is a fresh open descriptor owned by File.
                    let file = unsafe { File::from_raw_fd(raw) };
                    let id = FileId::from_file(&file)?;
                    return Ok((name, file, id));
                }
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::AlreadyExists {
                    last = e;
                    continue;
                }
                return Err(e);
            }
            Err(last)
        }

        /// Creates a new exclusive temporary directory directly inside `self` and returns its handle.
        pub fn create_temp_dir(&self, prefix: &str) -> io::Result<(String, Self)> {
            static DIR_SEQ: AtomicU64 = AtomicU64::new(0);
            let mut last = io::Error::from(io::ErrorKind::AlreadyExists);
            for _ in 0..32 {
                let n = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
                let name = format!("{prefix}-{}-{n}.tmp", std::process::id());
                let c = c_single_component(OsStr::new(&name))?;
                // SAFETY: self.fd is an open directory fd; c is a validated single name.
                if unsafe { libc::mkdirat(self.as_raw_fd(), c.as_ptr(), 0o755) } == 0 {
                    let dir = self.open_subdir(OsStr::new(&name))?;
                    return Ok((name, dir));
                }
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::AlreadyExists {
                    last = e;
                    continue;
                }
                return Err(e);
            }
            Err(last)
        }

        /// Atomically publishes `from` to `to` within `self` without ever replacing an existing entry.
        pub fn rename_no_replace_within(&self, from: &OsStr, to: &OsStr) -> io::Result<PublishNoReplace> {
            let cf = c_single_component(from)?;
            let ct = c_single_component(to)?;
            #[cfg(test)]
            let force_fallback = FORCE_HARDLINK_UNLINK_FAIL.with(|f| f.replace(false));
            #[cfg(not(test))]
            let force_fallback = false;

            #[cfg(any(target_os = "linux", target_os = "android"))]
            if !force_fallback {
                const RENAME_NOREPLACE: libc::c_uint = 1;
                // SAFETY: self.fd is an open directory fd; cf and ct are NUL-terminated entry names.
                if unsafe {
                    libc::syscall(
                        libc::SYS_renameat2,
                        self.as_raw_fd(),
                        cf.as_ptr(),
                        self.as_raw_fd(),
                        ct.as_ptr(),
                        RENAME_NOREPLACE,
                    )
                } == 0
                {
                    return Ok(PublishNoReplace::Published);
                }
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::AlreadyExists {
                    return Ok(PublishNoReplace::AlreadyExists);
                }
                if !matches!(e.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)) {
                    return Err(e);
                }
            }

            // Hardlink fallback applies only to regular files (never directories).
            let st = self.stat_entry(from)?;
            if (st.st_mode as libc::mode_t & libc::S_IFMT) != libc::S_IFREG {
                return Err(io::Error::new(io::ErrorKind::Unsupported, "atomic directory publish unsupported"));
            }
            // SAFETY: self.fd is an open directory fd; cf and ct are single names.
            if unsafe { libc::linkat(self.as_raw_fd(), cf.as_ptr(), self.as_raw_fd(), ct.as_ptr(), 0) } != 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::AlreadyExists {
                    return Ok(PublishNoReplace::AlreadyExists);
                }
                return Err(io::Error::new(io::ErrorKind::Unsupported, e));
            }
            #[cfg(test)]
            if force_fallback {
                return Ok(PublishNoReplace::PublishedTempLeftBehind(io::Error::from_raw_os_error(libc::EIO)));
            }
            match self.unlink_file(from) {
                Ok(()) => Ok(PublishNoReplace::Published),
                Err(e) => Ok(PublishNoReplace::PublishedTempLeftBehind(e)),
            }
        }

        /// Moves the folder `from` of `self` into `into` as `to`. False: that name is taken, and nothing was changed. The caller
        /// holds the lock all writers of these folders take, and syncs the moved folder and both parents.
        ///
        /// A file system without `RENAME_NOREPLACE` gets a plain rename. For a folder that is safe: it can't take the place of a
        /// file or of a folder with something in it, at most of an empty folder.
        pub fn publish_dir_within(&self, from: &OsStr, into: &DirFd, to: &OsStr) -> io::Result<bool> {
            let (cf, ct) = (c_single_component(from)?, c_single_component(to)?);
            if (self.stat_entry(from)?.st_mode as libc::mode_t & libc::S_IFMT) != libc::S_IFDIR {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a folder"));
            }
            let done = |rc: libc::c_long| if rc == 0 { Ok(()) } else { Err(io::Error::last_os_error()) };
            let plain = || {
                // SAFETY: two open directory fds and two NUL-terminated entry names.
                done(unsafe { libc::renameat(self.as_raw_fd(), cf.as_ptr(), into.as_raw_fd(), ct.as_ptr()) }.into())
            };
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let moved = {
                const RENAME_NOREPLACE: libc::c_uint = 1;
                // SAFETY: as above.
                let first = || done(unsafe {
                    libc::syscall(libc::SYS_renameat2, self.as_raw_fd(), cf.as_ptr(), into.as_raw_fd(), ct.as_ptr(), RENAME_NOREPLACE) as libc::c_long
                });
                #[cfg(test)]
                let first = || if NO_NOREPLACE.get() { Err(io::Error::from_raw_os_error(libc::EINVAL)) } else { first() };
                match first() {
                    Err(e) if matches!(e.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)) => plain(),
                    other => other,
                }
            };
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            let moved = plain();
            match moved {
                Ok(()) => Ok(true),
                Err(e) if matches!(e.raw_os_error(), Some(libc::EEXIST | libc::ENOTEMPTY | libc::ENOTDIR)) => Ok(false),
                Err(e) => Err(e),
            }
        }

        /// Replaces `to` with `from` within `self` atomically (used for internal receipts/journals).
        pub fn rename_replace_within(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
            let cf = c_single_component(from)?;
            let ct = c_single_component(to)?;
            // SAFETY: self.fd is an open directory fd; cf and ct are single names.
            if unsafe { libc::renameat(self.as_raw_fd(), cf.as_ptr(), self.as_raw_fd(), ct.as_ptr()) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        pub fn unlink_file(&self, name: &OsStr) -> io::Result<()> {
            let c = c_single_component(name)?;
            // SAFETY: self.fd is an open directory fd; c is a single entry name.
            if unsafe { libc::unlinkat(self.as_raw_fd(), c.as_ptr(), 0) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        pub fn unlink_dir(&self, name: &OsStr) -> io::Result<()> {
            let c = c_single_component(name)?;
            // SAFETY: self.fd is an open directory fd; c is a single entry name.
            if unsafe { libc::unlinkat(self.as_raw_fd(), c.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        /// Recursively removes a staging directory entry inside `self` without ever following symlinks.
        pub fn remove_tree_entry(&self, name: &OsStr) -> io::Result<()> {
            let st = match self.stat_entry(name) {
                Ok(st) => st,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(e),
            };
            if (st.st_mode as libc::mode_t & libc::S_IFMT) != libc::S_IFDIR {
                return self.unlink_file(name);
            }
            let sub = self.open_subdir(name)?;
            for entry in sub.read_entries()? {
                if entry.kind == EntryKind::Dir {
                    sub.remove_tree_entry(&entry.name)?;
                } else {
                    let _ = sub.unlink_file(&entry.name);
                }
            }
            drop(sub);
            self.unlink_dir(name)
        }

        /// Writes `bytes` atomically to `name` inside `self` with exact creation mode `mode`,
        /// optional read-back verification, and checked directory sync.
        pub fn write_atomic_checked(
            &self,
            name: &OsStr,
            bytes: &[u8],
            mode: u32,
            no_replace: bool,
            verify_readback: bool,
            created_ancestors: &[DirFd],
        ) -> io::Result<bool> {
            let (tmp, mut f, tmp_id) = self.create_temp_file(".pocket-sync", mode)?;
            let staged = (|| -> io::Result<()> {
                f.write_all(bytes)?;
                f.sync_all()?;
                drop(f);
                if verify_readback {
                    let (mut rf, rid) = self.open_file_read(OsStr::new(&tmp))?;
                    if rid.dev != tmp_id.dev || rid.ino != tmp_id.ino || rid.size != bytes.len() as u64 {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "staged file identity mismatch"));
                    }
                    drop_page_cache(&rf);
                    let mut back = Vec::with_capacity(bytes.len());
                    rf.read_to_end(&mut back)?;
                    if back != bytes {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "staged file read-back mismatch"));
                    }
                }
                Ok(())
            })();
            if let Err(e) = staged {
                let _ = self.unlink_file(OsStr::new(&tmp));
                return Err(e);
            }
            if no_replace {
                match self.rename_no_replace_within(OsStr::new(&tmp), name) {
                    Ok(PublishNoReplace::Published) => {
                        sync_dirs_checked(self, created_ancestors)?;
                        Ok(true)
                    }
                    Ok(PublishNoReplace::AlreadyExists) => {
                        let _ = self.unlink_file(OsStr::new(&tmp));
                        Ok(false)
                    }
                    Ok(PublishNoReplace::PublishedTempLeftBehind(e)) => {
                        let _ = sync_dirs_checked(self, created_ancestors);
                        Err(e)
                    }
                    Err(e) => {
                        let _ = self.unlink_file(OsStr::new(&tmp));
                        Err(e)
                    }
                }
            } else {
                if let Err(e) = self.rename_replace_within(OsStr::new(&tmp), name) {
                    let _ = self.unlink_file(OsStr::new(&tmp));
                    return Err(e);
                }
                sync_dirs_checked(self, created_ancestors)?;
                Ok(true)
            }
        }

        /// Lists direct entries in `self` with `AT_SYMLINK_NOFOLLOW`, sorted by name. An entry that can't be looked at is left
        /// out; [`DirFd::read_all_entries`] is for a folder that only counts whole.
        pub fn read_entries(&self) -> io::Result<Vec<DirEntryInfo>> {
            self.list_entries().map(|(entries, _)| entries)
        }

        /// [`DirFd::read_entries`], or the error when the folder can't be read to its end or an entry can't be looked at.
        pub fn read_all_entries(&self) -> io::Result<Vec<DirEntryInfo>> {
            match self.list_entries()? {
                (entries, None) => Ok(entries),
                (_, Some(e)) => Err(e),
            }
        }

        /// The entries, and the first error met on the way.
        fn list_entries(&self) -> io::Result<(Vec<DirEntryInfo>, Option<io::Error>)> {
            let dup = self.try_clone()?;
            let raw = std::os::fd::IntoRawFd::into_raw_fd(dup.fd);
            // SAFETY: raw is an owned directory fd; fdopendir takes ownership on success.
            let dirp = unsafe { libc::fdopendir(raw) };
            if dirp.is_null() {
                let err = io::Error::last_os_error();
                // SAFETY: fdopendir failed, so raw is still owned here and must be closed.
                unsafe { libc::close(raw) };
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
            let mut out = Vec::new();
            let mut failed = None;
            loop {
                // At the end and on an error alike readdir returns NULL; only an error sets errno.
                // SAFETY: errno is this thread's own.
                unsafe { *errno_ptr() = 0 };
                // SAFETY: valid DIR* held by DirGuard; readdir returns next entry or NULL.
                let ent = unsafe { libc::readdir(dirp) };
                if ent.is_null() {
                    let e = io::Error::last_os_error();
                    if e.raw_os_error() != Some(0) {
                        failed.get_or_insert(e);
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
                let looked_at = self.stat_entry(&name);
                #[cfg(test)]
                let looked_at = if FAIL_STAT_OF.with(|f| f.borrow().as_deref() == Some(name.as_os_str())) {
                    Err(io::Error::from_raw_os_error(libc::EIO))
                } else {
                    looked_at
                };
                let st = match looked_at {
                    Ok(st) => st,
                    Err(e) => {
                        failed.get_or_insert(e);
                        continue;
                    }
                };
                let kind = match st.st_mode as libc::mode_t & libc::S_IFMT {
                    libc::S_IFREG => EntryKind::File,
                    libc::S_IFDIR => EntryKind::Dir,
                    libc::S_IFLNK => EntryKind::Symlink,
                    _ => EntryKind::Other,
                };
                out.push(DirEntryInfo {
                    name,
                    kind,
                    size: (st.st_size as i64).max(0) as u64,
                    dev: st.st_dev as u64,
                    ino: st.st_ino as u64,
                });
            }
            out.sort_by(|a, b| a.name.cmp(&b.name));
            Ok((out, failed))
        }

        /// Checks whether an entry matching `name` exists (exact first, then case-insensitive for
        /// FAT/exFAT collision semantics). Propagates non-ENOENT errors so unclear states are never
        /// treated as absent.
        pub fn find_entry_ci(&self, name: &OsStr) -> io::Result<Option<DirEntryInfo>> {
            match self.stat_entry(name) {
                Ok(st) => {
                    let kind = match st.st_mode as libc::mode_t & libc::S_IFMT {
                        libc::S_IFREG => EntryKind::File,
                        libc::S_IFDIR => EntryKind::Dir,
                        libc::S_IFLNK => EntryKind::Symlink,
                        _ => EntryKind::Other,
                    };
                    return Ok(Some(DirEntryInfo {
                        name: name.to_os_string(),
                        kind,
                        size: (st.st_size as i64).max(0) as u64,
                        dev: st.st_dev as u64,
                        ino: st.st_ino as u64,
                    }));
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            let Some(wanted) = name.to_str() else { return Ok(None) };
            let entries = self.read_entries()?;
            Ok(entries
                .into_iter()
                .find(|e| e.name.to_str().is_some_and(|n| n.eq_ignore_ascii_case(wanted))))
        }

        /// Acquires a blocking exclusive advisory lock on `lock_name` inside `self`.
        pub fn flock_exclusive(&self, lock_name: &OsStr) -> io::Result<FileLock> {
            self.flock_exclusive_inner(lock_name, false)
        }

        /// Tries to acquire a non-blocking exclusive advisory lock on `lock_name` inside `self`.
        pub fn try_flock_exclusive(&self, lock_name: &OsStr) -> io::Result<FileLock> {
            self.flock_exclusive_inner(lock_name, true)
        }

        fn flock_exclusive_inner(&self, lock_name: &OsStr, nonblocking: bool) -> io::Result<FileLock> {
            let c = c_single_component(lock_name)?;
            // SAFETY: self.fd is an open directory fd; lock file opened without following links.
            let raw = unsafe {
                libc::openat(
                    self.as_raw_fd(),
                    c.as_ptr(),
                    libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    0o600 as libc::c_uint,
                )
            };
            if raw < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: raw is a fresh open descriptor owned by File.
            let file = unsafe { File::from_raw_fd(raw) };
            if !nonblocking {
                return FileLock::wait(file);
            }
            FileLock::try_lock(file)?.ok_or_else(|| io::Error::new(io::ErrorKind::WouldBlock, "held by another writer"))
        }

        /// Flushes directory metadata to storage, using checked `syncfs(2)` when the filesystem does
        /// not support directory `fsync(2)`. Never silently drops I/O errors.
        pub fn sync_checked(&self) -> io::Result<()> {
            #[cfg(test)]
            if super::DIR_SYNC_FAILS.get() {
                return Err(io::Error::from_raw_os_error(libc::EIO));
            }
            #[cfg(test)]
            let force_unsup = FORCE_DIR_FSYNC_UNSUPPORTED.get();
            #[cfg(not(test))]
            let force_unsup = false;

            let fsync_res = if force_unsup {
                Err(io::Error::from_raw_os_error(libc::EINVAL))
            } else if unsafe { libc::fsync(self.as_raw_fd()) } == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            };
            match fsync_res {
                Ok(()) => Ok(()),
                Err(e) if matches!(e.raw_os_error(), Some(libc::EINVAL | libc::ENOTSUP | libc::EBADF | libc::EROFS)) => {
                    #[cfg(test)]
                    if FORCE_SYNCFS_FAIL.get() {
                        return Err(io::Error::from_raw_os_error(libc::EIO));
                    }
                    #[cfg(any(target_os = "linux", target_os = "android"))]
                    {
                        if crate::syscalls::syncfs(self.as_raw_fd()) != 0 {
                            return Err(io::Error::last_os_error());
                        }
                        Ok(())
                    }
                    #[cfg(not(any(target_os = "linux", target_os = "android")))]
                    {
                        Ok(())
                    }
                }
                Err(e) => Err(e),
            }
        }
    }

    /// Verified destination anchor resolved at scan time.
    pub struct AnchoredDst {
        pub root: PathBuf,
        pub root_id: DirId,
        pub rel: PathBuf,
        pub dir_id: Option<DirId>,
        pub dir_fd: Option<DirFd>,
        /// When `dir_id` is `None` (target dir does not exist yet, e.g. `PSP/SAVEDATA`), the
        /// deepest existing ancestor beneath `root` and its verified `(dev, ino)` identity.
        pub existing_ancestor: Option<(PathBuf, DirId)>,
    }

    /// Opens and deduplicates a list of known root directories for anchored destination walks.
    pub fn open_verified_roots(roots: &[PathBuf]) -> Vec<(PathBuf, DirFd, DirId)> {
        let mut out: Vec<(PathBuf, DirFd, DirId)> = Vec::new();
        for p in roots {
            if p.as_os_str().is_empty() || out.iter().any(|(existing, _, _)| existing == p) {
                continue;
            }
            if let Ok(fd) = DirFd::open_root_allow_mount(p) {
                if let Ok(id) = fd.dir_id() {
                    out.push((p.clone(), fd, id));
                }
            }
        }
        out
    }

    fn anchor_under_root(root: &Path, root_fd: &DirFd, root_id: DirId, rel: &Path) -> io::Result<AnchoredDst> {
        if rel.as_os_str().is_empty() {
            let d = root_fd.try_clone()?;
            return Ok(AnchoredDst {
                root: root.to_path_buf(),
                root_id,
                rel: PathBuf::new(),
                dir_id: Some(root_id),
                dir_fd: Some(d),
                existing_ancestor: None,
            });
        }
        if !is_plain_relative(rel) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "non-plain relative destination"));
        }
        let mut cur = root_fd.try_clone()?;
        let mut cur_rel = PathBuf::new();
        for comp in rel.components() {
            let Component::Normal(name) = comp else {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "non-normal path component"));
            };
            match cur.open_subdir(name) {
                Ok(next) => {
                    cur_rel.push(name);
                    cur = next;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    let anc_id = cur.dir_id()?;
                    return Ok(AnchoredDst {
                        root: root.to_path_buf(),
                        root_id,
                        rel: rel.to_path_buf(),
                        dir_id: None,
                        dir_fd: None,
                        existing_ancestor: Some((cur_rel, anc_id)),
                    });
                }
                Err(e) => return Err(e),
            }
        }
        let did = cur.dir_id()?;
        Ok(AnchoredDst {
            root: root.to_path_buf(),
            root_id,
            rel: rel.to_path_buf(),
            dir_id: Some(did),
            dir_fd: Some(cur),
            existing_ancestor: None,
        })
    }

    /// Anchors `dst_dir` at the longest matching verified root in `known_roots`, walking every
    /// component beneath it with `O_NOFOLLOW`. When `dst_dir` lies outside all known roots,
    /// anchors at `/` so every path component from `/` down to `dst_dir` is walked with
    /// `O_NOFOLLOW` during both scan and apply (never promoting `dst_dir` itself into an
    /// unchecked root).
    pub fn anchor_dst_dir(dst_dir: &Path, known_roots: &[(PathBuf, DirFd, DirId)]) -> Option<AnchoredDst> {
        let best = known_roots
            .iter()
            .filter_map(|(root, fd, id)| {
                let rel = dst_dir.strip_prefix(root).ok()?;
                if rel.as_os_str().is_empty() || is_plain_relative(rel) {
                    Some((root.components().count(), root, fd, *id, rel))
                } else {
                    None
                }
            })
            .max_by_key(|(depth, _, _, _, _)| *depth);

        if let Some((_, root, fd, id, rel)) = best {
            return anchor_under_root(root, fd, id, rel).ok();
        }

        if !dst_dir.is_absolute() {
            return None;
        }
        let rel = dst_dir.strip_prefix(Path::new("/")).ok()?;
        if !is_plain_relative(rel) {
            return None;
        }
        let slash_fd = DirFd::open_root_allow_mount(Path::new("/")).ok()?;
        let slash_id = slash_fd.dir_id().ok()?;
        anchor_under_root(Path::new("/"), &slash_fd, slash_id, rel).ok()
    }

    /// Syncs `target_dir` and all newly created ancestor directories (child-to-parent), returning any
    /// I/O error instead of swallowing it.
    pub fn sync_dirs_checked(target_dir: &DirFd, created_ancestors: &[DirFd]) -> io::Result<()> {
        target_dir.sync_checked()?;
        let mut seen = std::collections::HashSet::new();
        if let Ok(st) = target_dir.stat() {
            seen.insert((st.st_dev as u64, st.st_ino as u64));
        }
        for dir in created_ancestors.iter().rev() {
            if let Ok(st) = dir.stat() {
                if !seen.insert((st.st_dev as u64, st.st_ino as u64)) {
                    continue;
                }
            }
            dir.sync_checked()?;
        }
        Ok(())
    }

    /// Creates or opens `path` anchored cleanly via `DirFd` without following symlinks below `root`.
    pub fn open_or_create_root(path: &Path) -> io::Result<(DirFd, Vec<DirFd>)> {
        if let Ok(fd) = DirFd::open_root_allow_mount(path) {
            return Ok((fd, Vec::new()));
        }
        let mut cur = path;
        let mut tail: Vec<OsString> = Vec::new();
        while let Some(parent) = cur.parent() {
            let Some(name) = cur.file_name() else {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid directory path"));
            };
            tail.push(name.to_os_string());
            if let Ok(fd) = DirFd::open_root_allow_mount(parent) {
                tail.reverse();
                let mut rel = PathBuf::new();
                for part in tail {
                    rel.push(part);
                }
                return fd.ensure_rel_dir(&rel);
            }
            cur = parent;
        }
        Err(io::Error::new(io::ErrorKind::NotFound, "no existing ancestor directory"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One file as it is on the card, without its copy.
    fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
        serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }

    /// A rename over an Xbox state is trusted without an fsync only on ext4 with its ordering on: the deepest mount that
    /// holds the folder decides, and a FAT card, `noauto_da_alloc` or `data=writeback` need the fsync.
    #[test]
    fn only_ordered_ext4_lets_a_rename_stand_without_an_fsync() {
        let mounts = "/dev/mmcblk0p2 /storage ext4 rw,noatime,data=ordered 0 0\n\
                      /dev/mmcblk1p1 /storage/games-external\\040card vfat rw,relatime 0 0\n\
                      /dev/sda1 /media/fast ext4 rw,noauto_da_alloc 0 0\n\
                      /dev/sdb1 /media/wb ext4 rw,data=writeback 0 0\n\
                      tmpfs /tmp tmpfs rw 0 0\n";
        assert!(rename_orders_data_in(mounts, Path::new("/storage/roms/savestates/xbox")));
        assert!(!rename_orders_data_in(mounts, Path::new("/storage/games-external card/savestates/xbox")), "the card's FAT");
        assert!(!rename_orders_data_in(mounts, Path::new("/media/fast/x")));
        assert!(!rename_orders_data_in(mounts, Path::new("/media/wb/x")));
        assert!(!rename_orders_data_in(mounts, Path::new("/tmp/x")));
        assert!(!rename_orders_data_in("", Path::new("/storage")));
    }

    /// The exit save's read-back (`exit_receipt`): a file cut short, one with a byte changed in the whole-file range, and a
    /// big one changed inside a sample all fail; what was written passes. A missing file is the read's own error.
    #[test]
    fn the_read_back_finds_a_file_that_differs_from_what_was_written() {
        let d = crate::testutil::TestDir::new("fsutil-verify");
        std::fs::create_dir_all(&*d).unwrap();
        let small = d.join("Game.srm");
        let bytes: Vec<u8> = (0..8192u32).map(|i| (i * 7) as u8).collect();
        write_atomic(&small, &bytes).unwrap();
        verify_on_card(&small, &bytes).unwrap();
        fs::write(&small, &bytes[..4096]).unwrap();
        assert_eq!(verify_on_card(&small, &bytes).unwrap_err().kind(), io::ErrorKind::InvalidData, "cut short");
        let mut changed = bytes.clone();
        changed[5000] ^= 0xff;
        fs::write(&small, &changed).unwrap();
        assert_eq!(verify_on_card(&small, &bytes).unwrap_err().kind(), io::ErrorKind::InvalidData, "a byte changed");
        // The whole file: a change anywhere in a 4 MB state is found (one at 128 KB fell between samples).
        let state = d.join("Game.pstate.auto.z");
        let bytes: Vec<u8> = (0..4u32 << 20).map(|i| (i % 251) as u8).collect();
        write_atomic(&state, &bytes).unwrap();
        verify_on_card(&state, &bytes).unwrap();
        for at in [128usize << 10, bytes.len() - 10] {
            let mut changed = bytes.clone();
            changed[at] ^= 0xff;
            fs::write(&state, &changed).unwrap();
            assert_eq!(verify_on_card(&state, &bytes).unwrap_err().kind(), io::ErrorKind::InvalidData, "a byte at {at} changed");
        }
        assert_eq!(verify_on_card(&d.join("gone"), &bytes).unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    /// A move between two file systems (a Dolphin or Azahar state from STORAGE to the games card, `standalone`) that fails
    /// half way, a full card: the file already at the destination (the slot's earlier state) stays whole, the one moved
    /// stays where it was, and nothing else is left. Before, the copy went straight into the destination, cut it short,
    /// and the caller then removed the source too; no test crossed file systems.
    #[test]
    fn a_move_across_file_systems_that_fails_keeps_both_files() {
        let d = crate::testutil::TestDir::new("fsutil-move-across");
        std::fs::create_dir_all(&*d).unwrap();
        let (from, to) = (d.join("new.state"), d.join("slot.state"));
        fs::write(&from, vec![b'N'; 4096]).unwrap();
        fs::write(&to, b"the earlier state").unwrap();
        moves_cross_devices(true, Some(1000));
        let moved = move_file(&from, &to);
        moves_cross_devices(false, None);
        assert!(moved.is_err());
        assert_eq!(fs::read(&to).unwrap(), b"the earlier state");
        assert_eq!(fs::read(&from).unwrap(), vec![b'N'; 4096]);
        let mut left: Vec<_> = fs::read_dir(&*d).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["new.state", "slot.state"], "no temporary file left");
        // The same move that works: the destination is replaced whole and the source is gone.
        moves_cross_devices(true, None);
        let moved = move_file(&from, &to);
        moves_cross_devices(false, None);
        moved.unwrap();
        assert_eq!(fs::read(&to).unwrap(), vec![b'N'; 4096]);
        assert!(!from.exists());
        assert_eq!(fs::read_dir(&*d).unwrap().count(), 1);
        // The folder sync after the rename fails for real (EIO): the source stays, the only copy known to be on the card.
        fs::write(&from, b"newer state").unwrap();
        moves_cross_devices(true, None);
        dir_syncs_fail(true);
        let moved = move_file(&from, &to);
        dir_syncs_fail(false);
        moves_cross_devices(false, None);
        assert_eq!(moved.unwrap_err().raw_os_error(), Some(libc::EIO));
        assert_eq!(fs::read(&from).unwrap(), b"newer state", "the source is kept");
    }
    use crate::testutil::TestDir;
    use std::time::Duration;

    /// A program another thread is starting holds a copy of every open file until its `exec`. A lock let go of is free at
    /// once all the same, whichever way it was taken.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_lock_is_free_once_its_guard_is_gone_though_a_starting_program_holds_the_file() {
        let d = TestDir::new("flock-guard");
        let path = d.join("lock");
        let open = || fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path).unwrap();
        let dir = dirfd::DirFd::open_root_no_follow(&d).unwrap();
        let name = std::ffi::OsStr::new("lock");
        let ways: [(&str, &dyn Fn() -> FlockGuard); 5] = [
            ("wait", &|| FlockGuard::wait(open()).unwrap()),
            ("try_lock", &|| FlockGuard::try_lock(open()).unwrap().expect("free")),
            ("poll", &|| FlockGuard::poll(open(), Duration::from_millis(1), || true).unwrap().expect("free")),
            ("in a folder", &|| dir.try_flock_exclusive(name).unwrap()),
            ("in a folder, waiting", &|| dir.flock_exclusive(name).unwrap()),
        ];
        for (way, take) in ways {
            let guard = take();
            let inherited = guard.try_clone().unwrap();
            assert!(FlockGuard::try_lock(open()).unwrap().is_none(), "{way}: held");
            assert_eq!(dir.try_flock_exclusive(name).unwrap_err().kind(), io::ErrorKind::WouldBlock, "{way}: held");
            let mut asked = 0;
            let given_up = FlockGuard::poll(open(), Duration::from_millis(1), || { asked += 1; asked == 3 }).unwrap();
            assert!(given_up.is_none() && asked == 3, "{way}: asked again until told to stop");
            drop(guard);
            assert!(FlockGuard::try_lock(open()).unwrap().is_some(), "{way}: free again");
            drop(inherited);
        }
    }

    #[test]
    fn r36s_test7_a_flash_write_restores_the_read_only_mount_even_on_failure() {
        for last_error in [None, Some(libc::ENOSPC)] {
            let calls = std::cell::RefCell::new(Vec::new());
            let mut first = true;
            let result = retry_flash_write(
                || {
                    calls.borrow_mut().push("write".to_string());
                    if std::mem::take(&mut first) { return Err(io::Error::from_raw_os_error(libc::EROFS)); }
                    last_error.map_or(Ok(17), |code| Err(io::Error::from_raw_os_error(code)))
                },
                |mode| { calls.borrow_mut().push(mode.to_string()); Ok(()) },
            );
            assert_eq!(result.as_ref().err().and_then(io::Error::raw_os_error), last_error);
            assert_eq!(*calls.borrow(), ["write", "rw", "write", "ro"]);
        }
        let result = retry_flash_write(|| Ok(17), |_| panic!("an already writable partition needs no remount"));
        assert_eq!(result.unwrap(), 17);
    }

    /// A card that stops answering doesn't hold `settle` for good (Android's suspend and a game's end wait in it): it gives
    /// up at its limit and says so, and the write still lands once the card answers. Before, it waited without end
    /// (save safety 0.9, small items).
    #[test]
    fn settle_gives_up_at_its_limit_when_the_card_does_not_answer() {
        let d = TestDir::new("settle-limit");
        let path = d.join("recents.json");
        slow_write_of(&path, std::time::Duration::from_millis(1500));
        write_json_soon(&path, &[1]);
        let t = std::time::Instant::now();
        assert!(!settle_within(std::time::Duration::from_millis(200)), "the write is still on its way");
        assert!(t.elapsed() < std::time::Duration::from_millis(1200), "{:?}", t.elapsed());
        assert!(settle_within(std::time::Duration::from_secs(20)), "settled once the card answered");
        assert_eq!(fs::read_to_string(&path).unwrap().split_whitespace().collect::<String>(), "[1]");
        assert!(SETTLE_LIMIT >= std::time::Duration::from_secs(10), "a slow card is not given up on");
    }

    #[test]
    fn a_write_the_card_refuses_is_told_once_and_by_its_kind() {
        use crate::save_trouble::Trouble;
        let d = TestDir::new("card-refuses");
        let (data, other) = (d.join("data"), d.join("other"));
        card_refuses(&data, libc::EROFS);
        assert!(write_json(&data.join("settings.json"), &1).is_err());
        assert_eq!(take_write_trouble(&data), Some(Trouble::Unwritable), "a read-only card is said, not only logged");
        assert_eq!(take_write_trouble(&data), None, "once: the next look finds nothing new");
        // On the card writer (Recently played after a game) as well: a thread of its own.
        write_json_soon(&data.join("recents.json"), &[1, 2]);
        settle();
        assert_eq!(take_write_trouble(&data), Some(Trouble::Unwritable));
        card_works_again(&data);
        // A full card wins over a failing one in the same look: freeing space is what helps.
        card_refuses(&data, libc::EIO);
        let _ = write_atomic(&data.join("a"), b"1");
        card_works_again(&data);
        card_refuses(&data, libc::ENOSPC);
        let _ = write_atomic(&data.join("b"), b"1");
        assert_eq!(take_write_trouble(&data), Some(Trouble::Full));
        card_works_again(&data);
        // Another folder's refusal is not this one's, and not every error is the card's.
        card_refuses(&other, libc::ENOSPC);
        let _ = write_atomic(&other.join("c"), b"1");
        card_works_again(&other);
        assert_eq!(take_write_trouble(&data), None);
        assert_eq!(take_write_trouble(&other), Some(Trouble::Full));
        card_refuses(&data, libc::ENOENT);
        let _ = write_atomic(&data.join("d"), b"1");
        card_works_again(&data);
        assert_eq!(take_write_trouble(&data), None, "a folder that was just removed says nothing about the card");
        assert!(write_json(&data.join("settings.json"), &2).is_ok());
        assert_eq!(take_write_trouble(&data), None);
    }

    /// The whole class: every list and setting pocket-ui keeps in its data folder, through each way it saves (now, on
    /// the card writer), reaches `take_write_trouble` when the card refuses it. Each used to be `let _ =` or a log line.
    #[cfg(not(target_os = "android"))]
    #[test]
    fn every_kept_list_and_setting_tells_a_refusing_card() {
        use crate::save_trouble::Trouble;
        let d = TestDir::new("card-refuses-all");
        let data = d.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let savers: Vec<(&str, Box<dyn Fn()>)> = vec![
            ("settings", Box::new(|| { crate::settings::Settings::default().save(&data); })),
            ("favourites", Box::new(|| {
                let mut f = crate::favorites::Favorites::load(&data);
                assert!(f.toggle("gba", "Game", &data.join("Game.gba")).is_err());
            })),
            ("recently played", Box::new(|| crate::recents::Recents::load(&data).save())),
            ("recently played after a game", Box::new(|| {
                crate::recents::Recents::load(&data).save_soon();
                settle();
            })),
            ("screen look", Box::new(|| crate::display::Look::default().save(&data))),
        ];
        for (name, save) in &savers {
            for (errno, kind) in [(libc::ENOSPC, Trouble::Full), (libc::EROFS, Trouble::Unwritable)] {
                card_refuses(&data, errno);
                save();
                card_works_again(&data);
                assert_eq!(take_write_trouble(&data), Some(kind), "{name}: a refused save is lost silently at the next start");
            }
        }
    }

    #[test]
    fn copy_if_absent_never_replaces_and_leaves_no_temp_file() {
        let d = TestDir::new("copy-absent");
        let (from, to) = (d.join("from"), d.join("a/b/to"));
        std::fs::write(&from, "new").unwrap();
        assert!(copy_if_absent(&from, &to).unwrap());
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "new");
        std::fs::write(&to, "mine").unwrap();
        assert!(!copy_if_absent(&from, &to).unwrap());
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "mine");
        assert!(copy_if_absent(&d.join("missing"), &d.join("a/other")).is_err());
        let names: Vec<_> = std::fs::read_dir(d.join("a")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names.len(), 1, "no temporary file after a failed copy: {names:?}");
    }

    #[test]
    fn checked_writes_report_durable_success_and_io_failure_from_the_writer() {
        let d = dir("checked-soon");
        let path = d.join("library.json");
        let caller = std::thread::current().id();
        let (tx, rx) = std::sync::mpsc::channel();
        write_json_checked_soon(&path, &vec![7], move |result| {
            let _ = tx.send((std::thread::current().id(), result));
        }).unwrap();
        let (writer, result) = rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).unwrap();
        assert_ne!(writer, caller, "the checked API never writes on its caller's thread");
        assert_eq!(result.unwrap(), WriteStatus::Saved);
        assert_eq!(fs::read(&path).unwrap(), fs::read(backup_path(&path)).unwrap(), "receipt follows the backup too");
        // A file where the parent directory needs to be: deterministic failure even when tests run as root.
        let blocked = d.join("blocked");
        fs::write(&blocked, b"keep").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        write_json_checked_soon(&blocked.join("library.json"), &vec![8], move |result| { let _ = tx.send(result); }).unwrap();
        assert!(rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).unwrap().is_err(), "an accepted request must still report SD I/O errors");
        assert_eq!(fs::read(blocked).unwrap(), b"keep");
    }

    #[test]
    fn coalescing_resolves_old_checked_callbacks_and_keeps_only_the_latest() {
        let d = dir("checked-coalesced");
        let path = d.join("library.json");
        let mut q = Queue { waiting: Default::default(), busy: false, writer: false };
        let (old_tx, old_rx) = std::sync::mpsc::channel();
        let (new_tx, new_rx) = std::sync::mpsc::channel();
        assert!(q.put(PendingWrite { path: path.clone(), bytes: b"[1]".to_vec(), done: Some(Box::new(move |result| { let _ = old_tx.send(result); })) }).is_none());
        superseded(q.put(PendingWrite { path: path.clone(), bytes: b"[2]".to_vec(), done: Some(Box::new(move |result| { let _ = new_tx.send(result); })) }));
        assert_eq!(old_rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).unwrap().unwrap(), WriteStatus::Superseded);
        // Unchecked work on the same file must not discard the remaining error notification.
        assert!(q.put(PendingWrite { path: path.clone(), bytes: b"[3]".to_vec(), done: None }).is_none());
        assert_eq!(q.waiting.len(), 1);
        finish_write(q.waiting.pop_front().unwrap());
        assert_eq!(new_rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).unwrap().unwrap(), WriteStatus::Saved);
        assert_eq!(fs::read(path).unwrap(), b"[3]");
    }

    #[test]
    fn writes_handed_to_the_card_writer_land_in_order_and_are_never_overtaken() {
        let d = dir("soon");
        fs::create_dir_all(&d).unwrap();
        let (a, b) = (d.join("recents.json"), d.join("library.json"));
        write_json_soon(&a, &vec![1]);
        write_json_soon(&b, &vec![2]);
        // A newer copy of a file still waiting replaces it; a later synchronous write comes after both.
        write_json_soon(&a, &vec![3]);
        write_json(&b, &vec![4]).unwrap();
        assert_eq!(fs::read_to_string(&a).unwrap().split_whitespace().collect::<String>(), "[3]");
        assert_eq!(fs::read_to_string(&b).unwrap().split_whitespace().collect::<String>(), "[4]");
        write_json_soon(&a, &vec![5]);
        settle();
        assert_eq!(fs::read_to_string(&a).unwrap().split_whitespace().collect::<String>(), "[5]");
        assert_eq!(fs::read_to_string(backup_path(&a)).unwrap().split_whitespace().collect::<String>(), "[5]", "with its backup");
    }

    #[test]
    fn a_file_written_just_before_the_request_is_no_confirmation() {
        // "written within the last second and the same size twice" took a file that was there
        // before as the one just asked for.
        let d = dir("version-old");
        fs::create_dir_all(&d).unwrap();
        let f = d.join("Game.s01");
        fs::write(&f, b"older state").unwrap();
        let before = stamp(&f);
        let ms = Duration::from_millis;
        assert!(!wait_new_version(&f, before, ms(300), ms(20), None), "nothing new was written");
        // Replaced (a new file renamed over it, as Dolphin and pocket-core write): confirmed.
        fs::write(d.join("tmp"), b"newer state!").unwrap();
        fs::rename(d.join("tmp"), &f).unwrap();
        assert!(wait_new_version(&f, before, ms(1000), ms(20), None));
        // Missing before and written now: confirmed; still missing: not.
        let g = d.join("Game.s02");
        assert!(!wait_new_version(&g, None, ms(100), ms(20), None));
        fs::write(&g, b"x").unwrap();
        assert!(wait_new_version(&g, None, ms(1000), ms(20), None));
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_file_still_being_written_is_waited_for() {
        let d = dir("version-growing");
        fs::create_dir_all(&d).unwrap();
        let f = d.join("Game.s03");
        let writer = {
            let f = f.clone();
            std::thread::spawn(move || {
                let mut out = File::create(&f).unwrap();
                for _ in 0..5 {
                    out.write_all(&[7u8; 1000]).unwrap();
                    out.flush().unwrap();
                    std::thread::sleep(Duration::from_millis(60));
                }
            })
        };
        assert!(wait_new_version(&f, None, Duration::from_secs(5), Duration::from_millis(100), None));
        writer.join().unwrap();
        assert_eq!(fs::metadata(&f).unwrap().len(), 5000, "confirmed only once the writer stopped");
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_file_the_writer_still_holds_open_is_not_done() {
        let d = dir("version-open");
        fs::create_dir_all(&d).unwrap();
        let f = d.join("Game.s04");
        let mut open = File::create(&f).unwrap();
        open.write_all(b"half").unwrap();
        let me = std::process::id() as i32;
        assert!(held_open_by(me, &f));
        assert!(!wait_new_version(&f, None, Duration::from_millis(300), Duration::from_millis(20), Some(me)));
        drop(open);
        assert!(wait_new_version(&f, None, Duration::from_millis(500), Duration::from_millis(20), Some(me)));
    }

    #[test]
    fn only_temp_names_of_the_atomic_writer_are_owned_by_a_pid() {
        assert_eq!(temp_owner("battery-history.bin.4242-0.tmp"), Some(4242));
        assert_eq!(temp_owner("settings.json.bak.17-305.tmp"), Some(17));
        for other in ["Game.pstate.tmp", "a.tmp", "x.12-y.tmp", ".12-3.tmp", "x.-3.tmp", "x.12-.tmp", "x.12-3.tmpx", "x.12-3", "x.1a-3.tmp"] {
            assert_eq!(temp_owner(other), None, "{other}");
        }
    }

    #[test]
    fn temp_files_of_writers_that_are_gone_are_reaped_and_a_live_writers_never() {
        // A writer killed between its temporary file and the rename leaves it for ever.
        let d = dir("reap");
        let sub = d.join("game-settings/ports");
        fs::create_dir_all(&sub).unwrap();
        // A pid that surely ran and ended: a child we waited for.
        let dead = std::process::Command::new("true").spawn().unwrap();
        let dead_pid = dead.id() as i32;
        let mut dead = dead;
        dead.wait().unwrap();
        let me = std::process::id() as i32;
        let file = |p: PathBuf| {
            fs::write(&p, b"half").unwrap();
            p
        };
        let orphan = file(d.join(format!("battery-history.bin.{dead_pid}-0.tmp")));
        let nested = file(sub.join(format!("Deltarune.json.{dead_pid}-3.tmp")));
        // This process writing right now: held open, and one between its close and its rename (young).
        let open_one = file(d.join(format!("recents.json.{me}-90.tmp")));
        let _held = File::open(&open_one).unwrap();
        let young = file(d.join(format!("library.json.{me}-91.tmp")));
        // A file of a pid that runs again, but from long ago (another process before a reboot had that pid).
        let stale = file(d.join(format!("favorites.json.{me}-92.tmp")));
        File::options().write(true).open(&stale).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(3600)).unwrap();
        // Not ours at all.
        let foreign = [file(d.join("Game.pstate.tmp")), file(d.join("notes.tmp")), file(d.join(format!("x.{dead_pid}.tmp")))];
        // Below the depth it is told to look.
        let deep = d.join("a/b/c");
        fs::create_dir_all(&deep).unwrap();
        let too_deep = file(deep.join(format!("x.json.{dead_pid}-1.tmp")));
        let mut gone = reap_temp_files(&d, 2, Duration::from_secs(15 * 60));
        gone.sort();
        let mut want = vec![orphan.clone(), nested.clone(), stale.clone()];
        want.sort();
        assert_eq!(gone, want);
        for kept in [&open_one, &young, &too_deep].into_iter().chain(foreign.iter()) {
            assert!(kept.exists(), "{} kept", kept.display());
        }
    }

    fn dir(name: &str) -> crate::testutil::TestDir {
        TestDir::new(&format!("fsutil-{name}"))
    }

    #[test]
    fn write_atomic_creates_the_directory_replaces_and_leaves_no_temp_file() {
        let root = dir("atomic");
        let d = root.join("sub");
        let f = d.join("a.json");
        write_atomic(&f, b"one").unwrap();
        write_atomic(&f, b"two").unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"two");
        let names: Vec<_> = fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["a.json"]);
    }

    #[test]
    fn a_planted_temp_link_is_never_written_through() {
        // `<file>.tmp` was opened with File::create, which follows a symlink someone left there (the
        // states folder is synced, links included): the link's target was overwritten, and then renamed into place.
        let d = dir("symlink");
        fs::create_dir_all(&d).unwrap();
        let outside = d.join("outside.cfg");
        fs::write(&outside, b"keep me").unwrap();
        let state = d.join("Game.pstate");
        for name in ["Game.pstate.tmp", "Game.pstate.new"] {
            std::os::unix::fs::symlink(&outside, d.join(name)).unwrap();
        }
        write_atomic(&state, b"STATE-DATA").unwrap();
        assert_eq!(fs::read(&outside).unwrap(), b"keep me", "the link's target is untouched");
        assert!(!fs::symlink_metadata(&state).unwrap().file_type().is_symlink(), "the state is a file of its own");
        assert_eq!(fs::read(&state).unwrap(), b"STATE-DATA");
        // The target itself a link: replaced by the file, the link's target untouched.
        let linked = d.join("Linked.pstate");
        std::os::unix::fs::symlink(&outside, &linked).unwrap();
        replace_file(&linked, b"NEW").unwrap();
        assert_eq!(fs::read(&outside).unwrap(), b"keep me");
        assert!(!fs::symlink_metadata(&linked).unwrap().file_type().is_symlink());
        // No temporary file of ours is left behind.
        let left: Vec<String> = fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(left.iter().all(|n| !n.ends_with(".tmp") || n == "Game.pstate.tmp"), "{left:?}");
    }

    #[test]
    fn two_writers_of_one_file_do_not_share_a_temp_file() {
        let d = dir("two-writers");
        let f = d.join("a.bin");
        let threads: Vec<_> = (0..8u8)
            .map(|i| {
                let f = f.clone();
                std::thread::spawn(move || {
                    for _ in 0..20 {
                        write_atomic(&f, &[i; 4096]).unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let back = fs::read(&f).unwrap();
        assert_eq!(back.len(), 4096);
        assert!(back.iter().all(|b| *b == back[0]), "one writer's content, whole");
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1, "no temporary file left");
    }

    #[test]
    fn a_failed_write_leaves_the_old_file_alone() {
        let d = dir("failed");
        let f = d.join("a.txt");
        write_atomic(&f, b"keep me").unwrap();
        // The card is full: writing the temporary file fails.
        fail_next_write();
        assert!(write_atomic(&f, b"new").is_err());
        assert_eq!(fs::read(&f).unwrap(), b"keep me");
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1, "the temporary file is removed");
    }

    #[test]
    fn a_relative_path_without_a_directory_works() {
        let d = dir("relative");
        fs::create_dir_all(&d).unwrap();
        let name = format!("pocketui-fsutil-rel-{}.txt", std::process::id());
        let f = Path::new(&name);
        write_atomic(f, b"x").unwrap();
        assert_eq!(fs::read(f).unwrap(), b"x");
        fs::remove_file(f).unwrap();
    }

    #[test]
    fn every_save_leaves_the_backup_at_the_same_content() {
        let d = dir("bak");
        let f = d.join("v.json");
        write_json(&f, &vec![1, 2]).unwrap();
        assert_eq!(read_json::<Vec<i32>>(&backup_path(&f)).unwrap(), [1, 2]);
        write_json(&f, &vec![1, 2, 3]).unwrap();
        assert_eq!(read_json::<Vec<i32>>(&backup_path(&f)).unwrap(), [1, 2, 3]);
        assert_eq!(read_json::<Vec<i32>>(&f).unwrap(), [1, 2, 3]);
    }

    #[test]
    fn a_damaged_file_is_never_copied_over_the_backup() {
        let d = dir("keep-bak");
        let f = d.join("v.json");
        write_json(&f, &vec![1]).unwrap();
        fs::write(&f, b"[1,").unwrap();
        assert_eq!(read_json_or_backup::<Vec<i32>>(&f), Some(vec![1]));
        assert_eq!(read_json::<Vec<i32>>(&backup_path(&f)).unwrap(), [1]);
        write_json(&f, &vec![3]).unwrap();
        assert_eq!(read_json::<Vec<i32>>(&f).unwrap(), [3]);
    }

    #[test]
    fn reading_falls_back_to_the_backup_for_empty_cut_off_and_wrong_shaped_files() {
        let d = dir("fallback");
        let f = d.join("v.json");
        write_json(&f, &vec![7, 8]).unwrap(); // the backup always follows the last save
        for bad in [&b""[..], b"[9", b"{\"x\": 1}", b"\0\0\0\0"] {
            fs::write(&f, bad).unwrap();
            assert_eq!(read_json_or_backup::<Vec<i32>>(&f), Some(vec![7, 8]), "{bad:?}");
        }
    }

    #[test]
    fn no_file_is_none_and_the_backup_is_not_brought_back() {
        let d = dir("missing");
        let f = d.join("v.json");
        assert_eq!(read_json_or_backup::<Vec<i32>>(&f), None);
        write_json(&f, &vec![1]).unwrap();
        write_json(&f, &vec![2]).unwrap();
        fs::remove_file(&f).unwrap();
        assert_eq!(read_json_or_backup::<Vec<i32>>(&f), None, "a deleted file stays deleted");
    }

    #[test]
    fn bad_file_and_bad_backup_is_none() {
        let d = dir("both-bad");
        let f = d.join("v.json");
        fs::create_dir_all(&d).unwrap();
        fs::write(&f, b"").unwrap();
        fs::write(backup_path(&f), b"[").unwrap();
        assert_eq!(read_json_or_backup::<Vec<i32>>(&f), None);
    }

    /// A folder gets its final name in another folder, but never the place of anything that has something in it. The same
    /// where the kernel knows no `RENAME_NOREPLACE`; there an empty folder may go.
    #[test]
    fn a_published_folder_replaces_nothing() {
        use dirfd::DirFd;
        use std::ffi::OsStr;
        for old_kernel in [false, true] {
            dirfd::set_no_noreplace(old_kernel);
            let d = crate::testutil::TestDir::new("publish-dir");
            for sub in ["from/new", "into/full", "into/empty"] {
                fs::create_dir_all(d.join(sub)).unwrap();
            }
            fs::write(d.join("from/new/f"), "new").unwrap();
            fs::write(d.join("from/file"), "a file").unwrap();
            fs::write(d.join("into/full/f"), "foreign").unwrap();
            fs::write(d.join("into/file"), "foreign").unwrap();
            let open = |p: &str| DirFd::open_root_no_follow(&d.join(p)).unwrap();
            let (from, into) = (open("from"), open("into"));
            let publish = |name: &str, to: &str| from.publish_dir_within(OsStr::new(name), &into, OsStr::new(to));
            assert!(!publish("new", "full").unwrap() && !publish("new", "file").unwrap());
            assert_eq!(fs::read(d.join("into/full/f")).unwrap(), b"foreign");
            assert_eq!(fs::read(d.join("into/file")).unwrap(), b"foreign");
            assert!(publish("file", "x").is_err() && publish("new", "../x").is_err() && publish("gone", "x").is_err());
            assert_eq!(publish("new", "empty").unwrap(), old_kernel);
            assert!(old_kernel || publish("new", "1.0").unwrap());
            assert_eq!(fs::read(d.join(if old_kernel { "into/empty/f" } else { "into/1.0/f" })).unwrap(), b"new");
            assert!(!d.join("from/new").exists());
        }
        dirfd::set_no_noreplace(false);
    }

    /// A direct sync(2) elsewhere would flush the whole build computer from a test again (09.11.).
    #[test]
    fn every_whole_system_flush_goes_through_flush_all() {
        fn walk(dir: &Path, out: &mut Vec<String>) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("src/fsutil.rs") {
                    let text = fs::read_to_string(&p).unwrap();
                    out.extend(text.lines().enumerate().filter(|(_, l)| l.contains(concat!("libc::", "sync()"))).map(|(n, _)| format!("{}:{}", p.display(), n + 1)));
                }
            }
        }
        let mut direct = Vec::new();
        let root = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_else(|| env!("CARGO_MANIFEST_DIR").into()));
        walk(&root.join("src"), &mut direct);
        assert!(direct.is_empty(), "call fsutil::flush_all() instead of sync(2): {direct:?}");
    }

    /// Every way a file and its last good copy can be found, with what may be shown of them and whether a change may be saved
    /// over them. A card that gives no answer is never a missing file, and a deleted file stays deleted.
    #[test]
    fn a_change_is_only_saved_over_what_the_card_was_sure_about() {
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Is {
            Good,
            Gone,
            Cut,
            NoRead,
            NoLook,
        }
        use Is::*;
        // The file, its copy: what is shown, and what a change starts from (None: it is refused).
        let cases: [(Is, Is, Option<i32>, Option<Option<i32>>); 15] = [
            (Good, Good, Some(1), Some(Some(1))),
            (Good, NoLook, Some(1), Some(Some(1))),
            (Gone, Gone, None, Some(None)),
            (Gone, Good, None, Some(None)),
            (Cut, Good, Some(2), Some(Some(2))),
            (Cut, Gone, None, Some(None)),
            (Cut, Cut, None, Some(None)),
            (Cut, NoRead, None, None),
            (Cut, NoLook, None, None),
            (NoRead, Good, Some(2), None),
            (NoRead, Gone, None, None),
            (NoRead, NoRead, None, None),
            (NoLook, Good, Some(2), None),
            (NoLook, Cut, None, None),
            (NoLook, NoLook, None, None),
        ];
        for (file, copy, shown, base) in cases {
            let d = dir("kept");
            let paths = [d.join("list.json"), d.join("list.json.bak")];
            let mut faults = Vec::new();
            for ((path, is), value) in paths.iter().zip([file, copy]).zip([1, 2]) {
                match is {
                    Gone => {}
                    Cut => fs::write(path, format!("[{value}")).unwrap(),
                    _ => fs::write(path, format!("[{value}]")).unwrap(),
                }
                match is {
                    NoRead => faults.push(no_answer::reads(std::slice::from_ref(path))),
                    NoLook => faults.push(no_answer::reads_and_looks(std::slice::from_ref(path))),
                    _ => {}
                }
            }
            let was = paths.each_ref().map(|p| fs::read(p).ok());
            let one = |v: Vec<i32>| v[0];
            assert_eq!(read_json_or_backup::<Vec<i32>>(&paths[0]).map(one), shown, "{file:?}, copy {copy:?}: shown");
            assert_eq!(take_write_trouble(&d), None, "{file:?}, copy {copy:?}: only looked at");
            assert_eq!(read_to_change::<Vec<i32>>(&paths[0]).ok().map(|b| b.map(one)), base, "{file:?}, copy {copy:?}: a change");
            assert_eq!(take_write_trouble(&d).is_some(), base.is_none(), "{file:?}, copy {copy:?}: a refused change is told");
            assert_eq!(paths.each_ref().map(|p| fs::read(p).ok()), was, "{file:?}, copy {copy:?}: both as they were");
            for (path, is) in paths.iter().zip([file, copy]) {
                let kept = fs::read(with_suffix(path, ".damaged")).ok();
                assert_eq!(kept.is_some(), is == Cut && base.is_some(), "{file:?}, copy {copy:?}: a damaged one is kept");
            }
        }
    }

    /// A damaged file is kept once for each accident, not for each try to save, and one with nothing in it not at all.
    #[test]
    fn damaged_files_are_kept_beside_the_new_one_once() {
        let d = dir("damaged");
        let f = d.join("list.json");
        let names = || {
            let mut n: Vec<String> = fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            n.sort();
            n
        };
        fs::write(&f, "[1, 2").unwrap();
        fs::write(backup_path(&f), "").unwrap();
        for _ in 0..3 {
            keep_damaged::<Vec<i32>>(&f).unwrap();
        }
        assert_eq!(names(), ["list.json", "list.json.bak", "list.json.damaged"]);
        fs::write(&f, "{}").unwrap();
        keep_damaged::<Vec<i32>>(&f).unwrap();
        assert_eq!(fs::read_to_string(d.join("list.json.damaged")).unwrap(), "[1, 2", "the first one stays");
        assert_eq!(fs::read_to_string(d.join("list.json.damaged-2")).unwrap(), "{}", "wrong shape");
    }
}
