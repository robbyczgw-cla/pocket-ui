//! What "it is on the card" means, once for everything that must survive a power cut: the add-on pointer and Pocket
//! Media's progress.
//!
//! Three things live here. A sync that says which call did it ([`Synced`]): a folder some file systems won't `fsync`
//! falls back to `syncfs`, and that one reports no write errors before Linux 5.8, so it proves nothing there. The second
//! `fsync` on FAT ([`Change::Grew`]): the kernels of several handhelds flush the card before they write the allocation
//! table, so whatever got new clusters is only reachable after another flush. And the writer for two preallocated places
//! ([`TwoSlots`]): on FAT a rename is no safe switch, two places of fixed size are.
//!
//! Being readable is never proof. After an I/O error new bytes can sit in the page cache only, and a second `fsync`
//! without a new write can succeed all the same. So nothing here answers an error by syncing or reading again: the bytes
//! are written again in full, or the file is left alone.

use crate::fsutil::dirfd::{drop_page_cache, open_or_create_root, DirFd, FileLock};
use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::FileExt;
use std::path::Path;

#[cfg(test)]
pub(crate) mod sim;

/// Why something here was refused, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The sync says nothing about write errors on this kernel.
    ProvesNothing,
    /// The card took only part of the bytes.
    ShortWrite,
    /// The card gave back other bytes than were written.
    OtherBytes,
    /// Not the name of a file in this folder.
    NotAName,
    NotAFile,
    /// The value doesn't fit into its place.
    TooLong,
    /// A sync on the way to this folder failed since the system started, so it may be gone after a power cut.
    Unconfirmed,
    /// An earlier write to this pair couldn't be confirmed, so the other place is the only safe one.
    Stopped,
    /// One of the two places can't be read.
    Unreadable,
    /// The two places hold different values under one number.
    SameNumber,
    BothDamaged,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self, f)
    }
}

impl std::error::Error for Refused {}

/// The call that brought something to the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// `fsync` on the file or folder itself.
    Fsync,
    /// The whole file system, because it won't sync a folder of its own.
    Syncfs,
}

/// A sync that came back without an error, and whether that means anything.
#[must_use = "a sync that proves nothing must not count as one"]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Synced {
    pub way: Way,
    /// The kernel would have reported a failed write. False for `syncfs` before Linux 5.8.
    pub proven: bool,
}

impl Synced {
    /// Both together: as weak as the weaker one.
    pub fn and(self, other: Synced) -> Synced {
        if self.proven && (!other.proven || other.way == Way::Syncfs) {
            other
        } else {
            self
        }
    }

    /// An error unless the sync proves something, for a step that nothing may follow otherwise.
    pub fn proof(self) -> io::Result<()> {
        if self.proven {
            Ok(())
        } else {
            Err(io::Error::new(io::ErrorKind::Unsupported, Refused::ProvesNothing))
        }
    }
}

/// What happened to a file or folder since its last sync.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Written in place, or an entry taken out: no new clusters.
    Same,
    /// New, or longer than before. Whether a cluster was really added is not worked out.
    Grew,
}

/// A file's bytes on the card.
pub fn sync_file(file: &File, change: Change) -> io::Result<Synced> {
    for _ in 0..flushes(file.as_raw_fd(), change) {
        fsync(file.as_raw_fd())?;
    }
    Ok(Synced { way: Way::Fsync, proven: true })
}

/// A folder's entries on the card, after a name in it was made, renamed or removed.
pub fn sync_dir(dir: &DirFd, change: Change) -> io::Result<Synced> {
    let fd = dir.as_raw_fd();
    for _ in 0..flushes(fd, change) {
        match fsync_dir(fd) {
            Ok(()) => {}
            Err(e) if matches!(e.raw_os_error(), Some(libc::EINVAL | libc::ENOTSUP | libc::EBADF | libc::EROFS)) => {
                syncfs(fd)?;
                return Ok(Synced { way: Way::Syncfs, proven: syncfs_reports_errors() });
            }
            Err(e) => return Err(e),
        }
    }
    Ok(Synced { way: Way::Fsync, proven: true })
}

/// A folder that was moved from one parent to another: the folder itself (its `..` changed), then the parent it is in now,
/// then the one it left. Stops at the first error; the move counts only when all three are through.
pub fn sync_moved_dir(moved: &DirFd, into: &DirFd, out_of: &DirFd) -> io::Result<Synced> {
    let own = sync_dir(moved, Change::Grew)?;
    let now = sync_dir(into, Change::Grew)?;
    Ok(own.and(now).and(sync_dir(out_of, Change::Same)?))
}

/// How many times to flush. No image has shown yet that its FAT driver writes the table before the flush (its source, or a
/// recorded order of blocks; a version number is no proof), so FAT and exFAT always get the second one.
fn flushes(fd: libc::c_int, change: Change) -> usize {
    if change == Change::Grew && is_fat(fd) {
        2
    } else {
        1
    }
}

fn is_fat(fd: libc::c_int) -> bool {
    #[cfg(test)]
    if let Some(fat) = sim::is_fat() {
        return fat;
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        const MSDOS_SUPER_MAGIC: u64 = 0x4d44;
        const EXFAT_SUPER_MAGIC: u64 = 0x2011_bab0;
        // SAFETY: a zeroed statfs filled in by fstatfs on an open descriptor.
        let mut st: libc::statfs = unsafe { std::mem::zeroed() };
        // One that can't be asked counts as FAT: a flush too many costs time only.
        unsafe { libc::fstatfs(fd, &mut st) != 0 || matches!(st.f_type as u64, MSDOS_SUPER_MAGIC | EXFAT_SUPER_MAGIC) }
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let _ = fd;
        true
    }
}

fn fsync(fd: libc::c_int) -> io::Result<()> {
    #[cfg(test)]
    if let Some(done) = sim::fsync(fd) {
        return done;
    }
    // SAFETY: fsync on a descriptor the caller keeps open.
    if unsafe { libc::fsync(fd) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn fsync_dir(fd: libc::c_int) -> io::Result<()> {
    #[cfg(test)]
    if let Some(done) = sim::fsync_dir(fd) {
        return done;
    }
    // SAFETY: fsync on a descriptor the caller keeps open.
    if unsafe { libc::fsync(fd) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn syncfs(fd: libc::c_int) -> io::Result<()> {
    #[cfg(test)]
    if let Some(done) = sim::syncfs(fd) {
        return done;
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        // SAFETY: syncfs on a descriptor the caller keeps open.
        if unsafe { libc::syncfs(fd) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let _ = fd;
        Ok(())
    }
}

/// `syncfs` reports write errors since Linux 5.8. A kernel that doesn't say its version is taken for an old one.
fn syncfs_reports_errors() -> bool {
    #[cfg(test)]
    if let Some(release) = sim::kernel() {
        return at_least_5_8(release.as_str());
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        // SAFETY: a zeroed utsname filled in by uname; its fields end with a NUL.
        let mut name: libc::utsname = unsafe { std::mem::zeroed() };
        if unsafe { libc::uname(&mut name) } != 0 {
            return false;
        }
        let release = unsafe { std::ffi::CStr::from_ptr(name.release.as_ptr()) };
        at_least_5_8(&release.to_string_lossy())
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    false
}

fn at_least_5_8(release: &str) -> bool {
    let mut parts = release.split(|c: char| !c.is_ascii_digit()).map(|p| p.parse::<u32>().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0)) >= (5, 8)
}

fn short_write() -> io::Error {
    io::Error::new(io::ErrorKind::WriteZero, Refused::ShortWrite)
}

/// All of `bytes` at `at`, in one go. Less than all of it is an error: what is on the card then is anybody's guess.
fn write_all_at(file: &File, bytes: &[u8], at: u64) -> io::Result<()> {
    #[cfg(test)]
    sim::write(file, bytes, at)?;
    loop {
        match file.write_at(bytes, at) {
            Ok(n) if n == bytes.len() => return Ok(()),
            Ok(_) => return Err(short_write()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// What stands at `at` is `bytes`, read from the card as far as the kernel lets us (dropping its cache is a request).
fn read_back(file: &File, bytes: &[u8], at: u64) -> io::Result<()> {
    drop_page_cache(file);
    let mut buf = vec![0u8; bytes.len().min(64 << 10)];
    let mut done = 0;
    while done < bytes.len() {
        let n = buf.len().min(bytes.len() - done);
        file.read_exact_at(&mut buf[..n], at + done as u64)?;
        if buf[..n] != bytes[done..done + n] {
            return Err(io::Error::new(io::ErrorKind::InvalidData, Refused::OtherBytes));
        }
        done += n;
    }
    Ok(())
}

fn open_at(dir: &DirFd, name: &str, flags: libc::c_int) -> io::Result<File> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, Refused::NotAName));
    }
    let c = CString::new(name)?;
    #[cfg(test)]
    if flags & libc::O_CREAT != 0 {
        sim::entry(dir, name)?;
    }
    // SAFETY: an open folder and a NUL-terminated single name; the result is checked.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), c.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK, 0o644 as libc::c_uint) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh descriptor nobody else owns.
    let file = unsafe { File::from_raw_fd(fd) };
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, Refused::NotAFile));
    }
    #[cfg(test)]
    if flags & libc::O_CREAT != 0 {
        sim::created(&file);
    }
    Ok(file)
}

/// The whole of a file in `dir`, at most `max` bytes of it (`InvalidData`: there is more). `NotFound` and `InvalidData` say
/// something about the file. Every other error says only that the card didn't answer: what the file holds stays open, and it
/// must not be taken for damaged.
pub fn read(dir: &DirFd, name: &str, max: u64) -> io::Result<Vec<u8>> {
    #[cfg(test)]
    if sim::unreadable(name) {
        return Err(io::Error::from_raw_os_error(libc::EIO));
    }
    dir.read_file_bounded(OsStr::new(name), max)
}

/// The start of the system this runs in. What is read after a power cut is what the card has; within one run it can also be
/// what only the memory has. None: it can't be told.
pub fn boot() -> Option<String> {
    #[cfg(test)]
    if let Some(boot) = sim::boot() {
        return Some(boot);
    }
    // Android's player has no `logs`, and nothing there asks.
    #[cfg(all(target_os = "android", not(feature = "handheld")))]
    return None;
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    crate::logs::boot_id()
}

/// A new file with `bytes`, on the card with its name. An existing one is never touched (`AlreadyExists`).
pub fn create_new(dir: &DirFd, name: &str, bytes: &[u8]) -> io::Result<(File, Synced)> {
    let file = open_at(dir, name, libc::O_RDWR | libc::O_CREAT | libc::O_EXCL)?;
    write_all_at(&file, bytes, 0)?;
    let own = sync_file(&file, Change::Grew)?;
    read_back(&file, bytes, 0)?;
    Ok((file, own.and(sync_dir(dir, Change::Grew)?)))
}

/// `bytes` behind the first `len` bytes of a file that has exactly those. After an error the file must not be written
/// again: nobody knows what of it is on the card, and a later sync would not say.
pub fn append(file: &File, len: u64, bytes: &[u8]) -> io::Result<Synced> {
    write_all_at(file, bytes, len)?;
    let synced = sync_file(file, Change::Grew)?;
    read_back(file, bytes, len)?;
    Ok(synced)
}

/// `bytes` under `name`, whatever was there before: written beside it, synced, read back, then renamed over it. One writer
/// at a time (the caller holds a lock). On FAT a power cut in the rename can leave neither name, so the caller keeps a
/// second copy.
pub fn replace(dir: &DirFd, name: &str, bytes: &[u8]) -> io::Result<Synced> {
    let new = format!("{name}.new");
    match remove(dir, &new) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let file = open_at(dir, &new, libc::O_RDWR | libc::O_CREAT | libc::O_EXCL)?;
    let written = write_all_at(&file, bytes, 0).and_then(|()| sync_file(&file, Change::Grew)).and_then(|s| read_back(&file, bytes, 0).map(|()| s));
    let own = match written {
        Ok(synced) => synced,
        Err(e) => {
            // Best effort: the next call clears it away as well.
            let _ = remove(dir, &new);
            return Err(e);
        }
    };
    rename(dir, &new, name)?;
    Ok(own.and(sync_dir(dir, Change::Grew)?))
}

/// Gives a file of `dir` another name there, over whatever has it. The caller syncs the folder.
pub fn rename(dir: &DirFd, from: &str, to: &str) -> io::Result<()> {
    #[cfg(test)]
    sim::entry(dir, to)?;
    dir.rename_replace_within(OsStr::new(from), OsStr::new(to))
}

/// Takes a file out of `dir`. The caller syncs the folder when that must last.
pub fn remove(dir: &DirFd, name: &str) -> io::Result<()> {
    #[cfg(test)]
    sim::entry(dir, name)?;
    dir.unlink_file(OsStr::new(name))
}

/// Takes an empty folder out of `dir`. The caller syncs `dir` when that must last.
pub fn remove_dir(dir: &DirFd, name: &str) -> io::Result<()> {
    #[cfg(test)]
    sim::entry(dir, name)?;
    dir.unlink_dir(OsStr::new(name))
}

/// A new folder in `parent`, both on the card. `AlreadyExists` when the name is taken.
pub fn make_dir(parent: &DirFd, name: &str) -> io::Result<(DirFd, Synced)> {
    #[cfg(test)]
    sim::entry(parent, name)?;
    let (dir, made) = parent.ensure_rel_dir(Path::new(name))?;
    if made.is_empty() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    #[cfg(test)]
    sim::made_dir(&dir);
    let own = sync_dir(&dir, Change::Grew)?;
    Ok((dir, own.and(sync_dir(parent, Change::Grew)?)))
}

/// Metadata of what is at `path` itself, links not followed. None: nothing is there. Every other error says only that the card
/// didn't answer, and whoever makes a list of what is there has to stop.
pub fn look(path: &Path) -> io::Result<Option<std::fs::Metadata>> {
    #[cfg(test)]
    sim::look(path)?;
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        other => other.map(Some),
    }
}

/// Left in a folder when a sync of the way to it failed and the folders couldn't be made anew. It holds the start of the
/// system ([`boot`]) that happened in.
const DOUBT: &str = "not-on-the-card";

/// The folder at `path`, made with its parents when it isn't there, and every name on the way to it on the card, up to where
/// the file system or our right to look ends. `first` is a file the caller makes only once this succeeded: while it is
/// missing, whoever made the folders may have been stopped before their sync, so the way is confirmed again. Without a
/// `first` that is done each time.
///
/// After a failed sync another one proves nothing about the same names. So the folders made here are taken away again, and
/// the next call makes them, and their names, anew. Where that can't be done, because they were there before or something is
/// in them by now, the folder is refused until the system has started again: what is seen then is what the card has.
pub fn ensure_path(path: &Path, first: Option<&Path>) -> io::Result<DirFd> {
    let (dir, made) = open_or_make(path)?;
    let doubted = match read(&dir, DOUBT, 1 << 10) {
        Ok(from) if from == boot().unwrap_or_default().as_bytes() => return Err(io::Error::other(Refused::Unconfirmed)),
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        other => other.is_ok(),
    };
    if made == 0 && first.is_some_and(|f| f.symlink_metadata().is_ok()) {
        return Ok(dir);
    }
    let path = std::fs::canonicalize(path)?;
    let device = dir.dir_id()?.dev;
    for (up, at) in path.ancestors().enumerate() {
        let folder = match DirFd::open_root_no_follow(at) {
            Ok(folder) if folder.dir_id()?.dev == device => folder,
            Err(e) if up == 0 => return Err(e),
            _ => break,
        };
        let e = match sync_dir(&folder, Change::Grew) {
            Ok(synced) => {
                synced.proof()?;
                continue;
            }
            Err(e) => e,
        };
        // In doubt are the names in this folder, and the folder itself if it is new.
        if up.max(1) > made || take_away(&path, made.min(up + 1)).is_err() {
            let noted = open_or_make(&path).and_then(|(dir, _)| replace(&dir, DOUBT, boot().unwrap_or_default().as_bytes()));
            if let Err(e) = noted {
                eprintln!("{}: no note of a failed sync: {e}", path.display());
            }
        }
        return Err(e);
    }
    if doubted {
        remove(&dir, DOUBT)?;
    }
    Ok(dir)
}

/// The folder at `path` and how many of the folders on the way, itself included, had to be made.
fn open_or_make(path: &Path) -> io::Result<(DirFd, usize)> {
    let (dir, made) = open_or_create_root(path)?;
    // Each new folder follows the one it was made in.
    #[cfg(test)]
    made.iter().skip(1).step_by(2).for_each(sim::made_dir);
    Ok((dir, made.len() / 2))
}

/// Takes the folder at `path` and the ones above it away, `levels` in all. Only empty ones go.
fn take_away(path: &Path, levels: usize) -> io::Result<()> {
    for at in path.ancestors().take(levels) {
        let (Some(parent), Some(name)) = (at.parent(), at.file_name().and_then(OsStr::to_str)) else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, Refused::NotAName));
        };
        remove_dir(&DirFd::open_root_no_follow(parent)?, name)?;
    }
    Ok(())
}

/// Two places of the same fixed size for one small value, and the rule that makes them safe: **a place is only written
/// while the other one is known to be on the card.** So there is always one whole place nobody is touching.
///
/// Every write takes a number one above the last (`gen`); the valid place with the higher one counts. A place full of
/// zeros was never written and counts as `gen` 0: only at its whole size, and only beside a place that isn't past `gen` 1,
/// because the second value ever written goes there. Everything else that holds only zeros or nothing lost what it had. The
/// value is the caller's own (a small JSON text).
pub struct TwoSlots {
    dir: DirFd,
    names: [&'static str; 2],
    size: usize,
}

/// A valid place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub gen: u64,
    /// None: never written.
    pub body: Option<Vec<u8>>,
}

/// What the two places hold, before anybody repairs anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    /// Neither was ever written, or neither got to its size: also what a first start that was stopped leaves.
    /// A caller that finds signs of an earlier value elsewhere knows better.
    Blank,
    /// Both can be read. The **older** one is safe; whether the newer one ever reached the card is open.
    Both { newer: Slot, older: Slot },
    /// One can be read, the other is damaged or gone. The caller looks for signs that the damaged one was the newer
    /// (`media_progress.next.json` in Pocket Media) **before** it opens a writer.
    One(Slot),
    /// Nothing can be told: write nothing, tidy nothing up.
    Unclear(Refused),
}

/// Why no writer was given.
#[derive(Debug)]
pub enum SlotError {
    /// See [`Found::Unclear`].
    Unclear(Refused),
    Io(io::Error),
}

impl From<io::Error> for SlotError {
    fn from(e: io::Error) -> Self {
        SlotError::Io(e)
    }
}

enum Place {
    Missing,
    /// Its whole size in zeros: made and never written.
    Zeros,
    /// Empty, or zeros and too short: being made, or cut off since.
    Begun,
    Good(Slot),
    Damaged,
    Unreadable,
}

const HASH_LEN: usize = 64;

impl TwoSlots {
    pub fn new(dir: DirFd, names: [&'static str; 2], size: usize) -> TwoSlots {
        TwoSlots { dir, names, size }
    }

    /// `<sha256 of all that follows> <gen> <length>\n<body>`, then zeros to the end.
    fn encode(&self, slot: &Slot) -> io::Result<Vec<u8>> {
        let Some(body) = &slot.body else { return Ok(vec![0; self.size]) };
        let mut rest = format!(" {} {}\n", slot.gen, body.len()).into_bytes();
        rest.extend_from_slice(body);
        if HASH_LEN + rest.len() > self.size {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, Refused::TooLong));
        }
        rest.resize(self.size - HASH_LEN, 0);
        let mut out = sha256_hex(&rest).into_bytes();
        out.append(&mut rest);
        Ok(out)
    }

    fn decode(&self, bytes: &[u8]) -> Option<Slot> {
        if bytes.len() != self.size {
            return None;
        }
        let (hash, rest) = bytes.split_at(HASH_LEN);
        if hash != sha256_hex(rest).as_bytes() {
            return None;
        }
        let end = rest.iter().position(|&b| b == b'\n')?;
        let mut head = std::str::from_utf8(&rest[1..end]).ok()?.split(' ');
        let gen = head.next()?.parse().ok()?;
        let len: usize = head.next()?.parse().ok()?;
        Some(Slot { gen, body: Some(rest.get(end + 1..end.checked_add(1)?.checked_add(len)?)?.to_vec()) })
    }

    fn read(&self, place: usize) -> Place {
        match read(&self.dir, self.names[place], self.size as u64 * 2) {
            Ok(bytes) if bytes.len() <= self.size && bytes.iter().all(|&b| b == 0) => {
                if bytes.len() == self.size {
                    Place::Zeros
                } else {
                    Place::Begun
                }
            }
            Ok(bytes) => self.decode(&bytes).map_or(Place::Damaged, Place::Good),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Place::Missing,
            // Far too long: not something the card failed to read.
            Err(e) if e.kind() == io::ErrorKind::InvalidData => Place::Damaged,
            Err(_) => Place::Unreadable,
        }
    }

    /// The place's index of the slot that counts, and what was found.
    fn judge(&self) -> (usize, Found) {
        let places = (self.read(0), self.read(1));
        let written_twice = [&places.0, &places.1].iter().any(|p| matches!(p, Place::Good(s) if s.gen > 1));
        let of = |place| match place {
            Place::Zeros if !written_twice => Place::Good(Slot { gen: 0, body: None }),
            other => other,
        };
        match places {
            (Place::Zeros | Place::Begun | Place::Missing, Place::Zeros | Place::Begun | Place::Missing) => (1, Found::Blank),
            (Place::Unreadable, _) | (_, Place::Unreadable) => (0, Found::Unclear(Refused::Unreadable)),
            (a, b) => match (of(a), of(b)) {
                (Place::Good(a), Place::Good(b)) if a.gen == b.gen && a.body != b.body => (0, Found::Unclear(Refused::SameNumber)),
                (Place::Good(a), Place::Good(b)) if a.gen >= b.gen => (0, Found::Both { newer: a, older: b }),
                (Place::Good(a), Place::Good(b)) => (1, Found::Both { newer: b, older: a }),
                (Place::Good(a), _) => (0, Found::One(a)),
                (_, Place::Good(b)) => (1, Found::One(b)),
                _ => (0, Found::Unclear(Refused::BothDamaged)),
            },
        }
    }

    /// What is there now. Changes nothing.
    pub fn look(&self) -> Found {
        self.judge().1
    }

    /// Every value that can be read, also in an unclear state: a repair takes its numbers above all of them.
    pub fn readable(&self) -> Vec<Slot> {
        [self.read(0), self.read(1)].into_iter().filter_map(|p| if let Place::Good(s) = p { Some(s) } else { None }).collect()
    }

    /// The one way to write, under the caller's lock. It starts from what is on the card, not from what this process
    /// remembers, because the last writer may have been another one: of two valid places the **newer** is written again in
    /// full and confirmed before the older may be touched; a damaged one is filled from the valid one.
    pub fn writer<'l>(&'l self, _lock: &'l FileLock) -> Result<SlotWriter<'l>, SlotError> {
        let (at, found) = self.judge();
        let mut w = SlotWriter { slots: self, held: [None, None], newer: at, stopped: false };
        match found {
            Found::Unclear(why) => return Err(SlotError::Unclear(why)),
            Found::Blank => {
                for place in 0..2 {
                    self.put(place, &Slot { gen: 0, body: None })?;
                    w.held[place] = Some(Slot { gen: 0, body: None });
                }
            }
            Found::Both { newer, older } => {
                self.put(at, &newer)?;
                w.held[at] = Some(newer);
                w.held[1 - at] = Some(older);
            }
            Found::One(slot) => {
                w.held[at] = Some(slot.clone());
                if slot.body.is_some() {
                    let copy = Slot { gen: slot.gen + 1, ..slot };
                    self.put(1 - at, &copy)?;
                    w.held[1 - at] = Some(copy);
                    w.newer = 1 - at;
                }
            }
        }
        // The names too, each time: whoever made them may have been stopped before the folder was synced.
        sync_dir(&self.dir, Change::Grew)?.proof()?;
        Ok(w)
    }

    /// A new start with `body` in both places, numbered above all that can be read: only for a repair the player asked for.
    /// The place that holds the least is written first.
    pub fn start_over(&self, _lock: &FileLock, body: &[u8]) -> Result<(), HoldError> {
        let places = [self.read(0), self.read(1)];
        let gen = |p: &Place| if let Place::Good(s) = p { s.gen + 1 } else { 0 };
        let first = usize::from(gen(&places[1]) < gen(&places[0]));
        let next = places.iter().map(gen).max().unwrap_or(0) + 1;
        for (places, place) in [first, 1 - first].into_iter().enumerate() {
            let slot = Slot { gen: next + places as u64, body: Some(body.to_vec()) };
            let put = self.put(place, &slot).and_then(|()| sync_dir(&self.dir, Change::Grew)?.proof());
            put.map_err(|error| HoldError { places, error })?;
        }
        Ok(())
    }

    /// Fills one place whole and confirms it. After an error it is written whole again, at most twice: only new writes
    /// make a following sync mean something. Its length says nothing about its clusters: whoever made it may have failed, or
    /// stopped, before they were on the card. So it always counts as grown.
    fn put(&self, place: usize, slot: &Slot) -> io::Result<()> {
        let bytes = self.encode(slot)?;
        let mut last = None;
        for _ in 0..3 {
            match self.put_once(self.names[place], &bytes) {
                Ok(()) => return Ok(()),
                Err(e) => last = Some(e),
            }
        }
        Err(last.unwrap_or_else(short_write))
    }

    fn put_once(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let file = match open_at(&self.dir, name, libc::O_RDWR) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => open_at(&self.dir, name, libc::O_RDWR | libc::O_CREAT | libc::O_EXCL)?,
            other => other?,
        };
        if file.metadata()?.len() > bytes.len() as u64 {
            file.set_len(bytes.len() as u64)?;
        }
        write_all_at(&file, bytes, 0)?;
        sync_file(&file, Change::Grew)?.proof()?;
        read_back(&file, bytes, 0)
    }
}

/// Writes the two places in turn. Both are known, and all but the newest place is on the card, for as long as it lives.
pub struct SlotWriter<'l> {
    slots: &'l TwoSlots,
    /// None: damaged, to be written next.
    held: [Option<Slot>; 2],
    newer: usize,
    /// A place couldn't be confirmed: the other one stays as it is.
    stopped: bool,
}

/// How far a value got before the error.
#[derive(Debug)]
pub struct HoldError {
    /// In how many places it stands for certain (0 or 1).
    pub places: usize,
    pub error: io::Error,
}

impl SlotWriter<'_> {
    /// The value that counts; None when nothing was ever written.
    pub fn body(&self) -> Option<&[u8]> {
        self.held[self.newer].as_ref()?.body.as_deref()
    }

    /// Puts `body` into the older place and makes it the newer one. After an error this writer writes no more.
    pub fn write(&mut self, body: &[u8]) -> io::Result<()> {
        if self.stopped {
            return Err(io::Error::other(Refused::Stopped));
        }
        let gen = self.held[self.newer].as_ref().map_or(0, |s| s.gen) + 1;
        let slot = Slot { gen, body: Some(body.to_vec()) };
        if let Err(e) = self.slots.put(1 - self.newer, &slot) {
            self.stopped = true;
            return Err(e);
        }
        self.newer = 1 - self.newer;
        self.held[self.newer] = Some(slot);
        Ok(())
    }

    /// `body` in **both** places, so that no single damaged one can bring back what was before. Writes only what is missing.
    pub fn hold(&mut self, body: &[u8]) -> Result<(), HoldError> {
        let has = |s: &Option<Slot>| s.as_ref().is_some_and(|s| s.body.as_deref() == Some(body));
        let mut places = usize::from(has(&self.held[self.newer]));
        if places == 1 && has(&self.held[1 - self.newer]) {
            return Ok(());
        }
        while places < 2 {
            self.write(body).map_err(|error| HoldError { places, error })?;
            places += 1;
        }
        Ok(())
    }
}

/// SHA-256 in hex digits.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex(&Sha256::digest(bytes))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut out = Vec::with_capacity(bytes.len() * 2);
    for b in bytes {
        // Writing to a Vec can't fail.
        let _ = write!(out, "{b:02x}");
    }
    String::from_utf8(out).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::sim::{self, Fault, Loss, Op};
    use super::*;
    use crate::testutil::TestDir;
    use std::path::Path;

    const NAMES: [&str; 2] = ["pair-a.json", "pair-b.json"];

    fn pair(root: &Path) -> TwoSlots {
        TwoSlots::new(DirFd::open_root_no_follow(root).unwrap(), NAMES, 4096)
    }

    fn lock(root: &Path) -> FileLock {
        DirFd::open_root_no_follow(root).unwrap().try_flock_exclusive(OsStr::new("lock")).unwrap()
    }

    /// The value that counts, as a reader sees it.
    fn value(root: &Path) -> Option<Vec<u8>> {
        match pair(root).look() {
            Found::Both { newer, .. } | Found::One(newer) => newer.body,
            Found::Blank => None,
            Found::Unclear(why) => panic!("{why}"),
        }
    }

    fn put(root: &Path, bodies: &[&str]) {
        let (slots, lock) = (pair(root), lock(root));
        let mut w = slots.writer(&lock).unwrap();
        for b in bodies {
            w.write(b.as_bytes()).unwrap();
        }
    }

    /// Linux 4.9 flushes a FAT card before it writes the allocation table, so a line that made a file longer is only
    /// reachable after a second flush. Every line of a growing file is there when the power goes right after `append`.
    #[test]
    fn a_line_that_grew_a_file_on_an_old_fat_card_survives_a_power_cut() {
        let d = TestDir::new("durable-grow");
        sim::insert(&d, |c| c.fat = true);
        let dir = DirFd::open_root_no_follow(&d).unwrap();
        let (file, synced) = create_new(&dir, "log", b"first line\n").unwrap();
        synced.proof().unwrap();
        let mut all = b"first line\n".to_vec();
        for n in 0..40 {
            let line = format!("{n:0100}\n");
            append(&file, all.len() as u64, line.as_bytes()).unwrap().proof().unwrap();
            all.extend_from_slice(line.as_bytes());
            let left = TestDir::new("durable-grow-left");
            sim::with(|c| c.after(Loss::All, &left));
            assert_eq!(std::fs::read(left.join("log")).unwrap(), all, "line {n}");
        }
        sim::eject();
    }

    /// One flush is what other file systems get, and FAT where nothing grew.
    #[test]
    fn only_growth_on_fat_is_flushed_twice() {
        for (fat, change, want) in [(true, Change::Grew, 2), (true, Change::Same, 1), (false, Change::Grew, 1), (false, Change::Same, 1)] {
            let d = TestDir::new("durable-flushes");
            std::fs::write(d.join("f"), "x").unwrap();
            sim::insert(&d, |c| c.fat = fat);
            let dir = DirFd::open_root_no_follow(&d).unwrap();
            sync_file(&File::open(d.join("f")).unwrap(), change).unwrap().proof().unwrap();
            assert_eq!(sim::with(|c| c.steps), want, "file, fat {fat}, {change:?}");
            sync_dir(&dir, change).unwrap().proof().unwrap();
            assert_eq!(sim::eject().steps, want * 2, "folder, fat {fat}, {change:?}");
        }
    }

    /// `syncfs` stands in for a folder that can't be synced. Before Linux 5.8 it reports no write error, so its success
    /// proves nothing, and nothing that needs proof goes on.
    #[test]
    fn syncfs_proves_nothing_before_linux_5_8() {
        for (kernel, proven) in [("4.9.191", false), ("5.4.0-android", false), ("5.7.19", false), ("5.8.0", true), ("5.10.1-g12", true), ("6.6.30", true), ("7.0", true), ("", false)] {
            let d = TestDir::new("durable-syncfs");
            sim::insert(&d, |c| {
                c.folders_sync = false;
                c.kernel = kernel.into();
            });
            let dir = DirFd::open_root_no_follow(&d).unwrap();
            assert_eq!(sync_dir(&dir, Change::Grew).unwrap(), Synced { way: Way::Syncfs, proven }, "{kernel}");
            let (_, new) = create_new(&dir, "f", b"x").unwrap();
            assert_eq!(new, Synced { way: Way::Syncfs, proven }, "{kernel}: a new file's name");
            assert_eq!(pair(&d).writer(&lock(&d)).is_ok(), proven, "{kernel}: the pair");
            sim::eject();
        }
        let whole = Synced { way: Way::Fsync, proven: true };
        let weak = Synced { way: Way::Syncfs, proven: false };
        let fs = Synced { way: Way::Syncfs, proven: true };
        assert_eq!((whole.and(weak), weak.and(whole), whole.and(fs), fs.and(whole), weak.and(fs), fs.and(weak)), (weak, weak, fs, fs, weak, weak));
    }

    /// A folder moved from one parent to another counts as moved only once itself and both parents are synced, in this
    /// order, and an error at any of the three is an error of the whole.
    #[test]
    fn a_moved_folder_syncs_itself_and_both_parents() {
        let d = TestDir::new("durable-move");
        std::fs::create_dir_all(d.join("from")).unwrap();
        std::fs::create_dir_all(d.join("into/moved")).unwrap();
        let open = |rel: &str| DirFd::open_root_no_follow(&d.join(rel)).unwrap();
        let go = || sync_moved_dir(&open("into/moved"), &open("into"), &open("from"));
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = seen.clone();
        sim::insert(&d, |c| {
            c.rule = Some(Box::new(move |op, name| {
                log.borrow_mut().push((op, name.to_string()));
                None
            }))
        });
        go().unwrap().proof().unwrap();
        assert_eq!(*seen.borrow(), ["moved", "into", "from"].map(|n| (Op::SyncDir, n.to_string())));
        for bad in ["moved", "into", "from"] {
            sim::with(|c| c.rule = Some(Box::new(move |_, name| (name == bad).then_some(Fault::Errno(libc::EIO)))));
            assert_eq!(go().unwrap_err().raw_os_error(), Some(libc::EIO), "{bad}");
        }
        sim::eject();
    }

    /// A pair is written in turn, holds a value in both places when asked, and is never half read.
    #[test]
    fn a_pair_keeps_the_last_value() {
        let d = TestDir::new("durable-pair");
        assert_eq!(pair(&d).look(), Found::Blank);
        put(&d, &[]);
        assert_eq!(std::fs::read(d.join(NAMES[0])).unwrap(), vec![0; 4096], "made and never written");
        assert_eq!(pair(&d).look(), Found::Blank);
        put(&d, &["one"]);
        assert_eq!(value(&d).unwrap(), b"one");
        put(&d, &["two", "three"]);
        let Found::Both { newer, older } = pair(&d).look() else { panic!() };
        assert_eq!((newer.gen, newer.body.unwrap(), older.gen, older.body.unwrap()), (3, b"three".to_vec(), 2, b"two".to_vec()));
        let (slots, lock) = (pair(&d), lock(&d));
        let mut w = slots.writer(&lock).unwrap();
        w.hold(b"three").unwrap();
        w.hold(b"three").unwrap();
        assert_eq!(w.body(), Some(b"three".as_slice()));
        let Found::Both { newer, older } = pair(&d).look() else { panic!() };
        assert_eq!((newer.gen, newer.body == older.body), (4, true), "one write was enough, and the second call needs none");
        assert_eq!(w.write(&[b'x'; 5000]).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(value(&d).unwrap(), b"three", "too long for its place: nothing changed");
    }

    /// The writer before met an I/O error: its new value can be read, but it is in the page cache only. The next one, which
    /// knows nothing of it, loses its power at every step of its first write. What is left is always one of the values, whole.
    #[test]
    fn a_new_writer_confirms_the_newer_place_before_it_touches_the_older() {
        for fat in [false, true] {
            let d = TestDir::new("durable-eio");
            put(&d, &["zero", "one"]);
            for step in 0..60 {
                let work = TestDir::new("durable-eio-work");
                sim::copy_tree(&d, &work);
                sim::insert(&work, |c| c.fat = fat);
                {
                    let (slots, lock) = (pair(&work), lock(&work));
                    let mut w = slots.writer(&lock).unwrap();
                    sim::with(|c| c.rule = Some(Box::new(|op, _| (op == Op::SyncFile).then_some(Fault::Errno(libc::EIO)))));
                    assert_eq!(w.write(b"two").unwrap_err().raw_os_error(), Some(libc::EIO));
                    assert!(w.write(b"three").is_err(), "the other place is the only safe one now");
                }
                assert_eq!(value(&work).unwrap(), b"two", "readable, and still not on the card");
                let steps = sim::with(|c| {
                    c.rule = None;
                    c.cut_at = Some(c.steps + step);
                    c.steps
                });
                let done = {
                    let (slots, lock) = (pair(&work), lock(&work));
                    let done = slots.writer(&lock).is_ok_and(|mut w| w.write(b"four").is_ok());
                    done
                };
                let mut card = sim::eject();
                assert_eq!(done, !card.off);
                // Many mixtures: only few of them leave half of a place.
                for loss in (0..16).map(|i| Loss::Some(step as u64 * 16 + i)).chain([Loss::All]) {
                    let left = TestDir::new("durable-eio-left");
                    card.after(loss, &left);
                    let got = value(&left).unwrap();
                    assert!([b"one".as_slice(), b"two", b"four"].contains(&got.as_slice()), "fat {fat}, step {step}, {loss:?}: {got:?}");
                    assert!(!done || got == b"four", "fat {fat}: confirmed, and gone after {loss:?}");
                }
                if done {
                    assert!(card.steps > steps);
                    break;
                }
                assert!(step < 59, "it never got through");
            }
        }
    }

    /// An error that goes away costs nothing: the place is written again in full.
    #[test]
    fn a_place_is_written_again_after_one_error_and_given_up_after_three() {
        for (errors, ok) in [(1, true), (2, true), (3, false)] {
            let d = TestDir::new("durable-again");
            put(&d, &["zero", "one"]);
            sim::insert(&d, |_| ());
            {
                let (slots, lock) = (pair(&d), lock(&d));
                let mut w = slots.writer(&lock).unwrap();
                let mut left = errors;
                sim::with(|c| {
                    c.rule = Some(Box::new(move |op, _| {
                        let fail = op == Op::Write && left > 0;
                        left -= i32::from(fail);
                        fail.then_some(Fault::Short(100))
                    }))
                });
                assert_eq!(w.hold(b"two").is_ok(), ok, "{errors} errors");
            }
            let left = TestDir::new("durable-again-left");
            sim::eject().after(Loss::All, &left);
            assert_eq!(value(&left).unwrap(), if ok { b"two" } else { b"one" }, "{errors} errors");
        }
    }

    /// Two places that contradict each other or can't be read: no writer, and not a byte changed.
    #[test]
    fn an_unclear_pair_is_left_alone() {
        let d = TestDir::new("durable-unclear");
        put(&d, &["one", "two"]);
        let whole: Vec<Vec<u8>> = NAMES.iter().map(|n| std::fs::read(d.join(n)).unwrap()).collect();
        let other = pair(&d).encode(&Slot { gen: 2, body: Some(b"else".to_vec()) }).unwrap();
        let mut broken = whole[0].clone();
        broken[100] ^= 1;
        let cases = [("same number", other, whole[1].clone(), None), ("both damaged", broken.clone(), broken.clone(), None), ("no answer", whole[0].clone(), whole[1].clone(), Some(NAMES[0]))];
        for (what, a, b, unreadable) in cases {
            std::fs::write(d.join(NAMES[0]), &a).unwrap();
            std::fs::write(d.join(NAMES[1]), &b).unwrap();
            sim::insert(&d, |c| c.unreadable.extend(unreadable.map(String::from)));
            assert!(matches!(pair(&d).look(), Found::Unclear(_)), "{what}");
            assert!(matches!(pair(&d).writer(&lock(&d)), Err(SlotError::Unclear(_))), "{what}");
            assert_eq!(sim::eject().steps, 0, "{what}");
            assert!(std::fs::read(d.join(NAMES[0])).unwrap() == a && std::fs::read(d.join(NAMES[1])).unwrap() == b, "{what}");
        }
        // Only the player's own wish starts over, above every number that can be read.
        std::fs::write(d.join(NAMES[0]), &whole[0]).unwrap();
        std::fs::write(d.join(NAMES[1]), &broken).unwrap();
        pair(&d).start_over(&lock(&d), b"new").unwrap();
        let Found::Both { newer, older } = pair(&d).look() else { panic!() };
        assert!(older.gen > 1 && newer.gen > older.gen && newer.body == older.body);
        assert_eq!(newer.body.unwrap(), b"new");
    }

    /// One damaged place is filled from the valid one, and the value stays.
    #[test]
    fn a_damaged_place_is_filled_from_the_valid_one() {
        for bad in 0..2 {
            for harm in 0..3 {
                let d = TestDir::new("durable-one");
                put(&d, &["one"]);
                put(&d, &["two"]);
                put(&d, &[]);
                let survivor = match pair(&d).read(1 - bad) {
                    Place::Good(s) => s.body.unwrap(),
                    _ => panic!(),
                };
                let path = d.join(NAMES[bad]);
                match harm {
                    0 => std::fs::remove_file(&path).unwrap(),
                    1 => std::fs::write(&path, b"short").unwrap(),
                    _ => std::fs::write(&path, vec![b'x'; 5000]).unwrap(),
                }
                assert!(matches!(pair(&d).look(), Found::One(_)));
                put(&d, &[]);
                let Found::Both { newer, older } = pair(&d).look() else { panic!("place {bad}, harm {harm}") };
                assert!(newer.gen > older.gen && newer.body == older.body && newer.body.unwrap() == survivor, "place {bad}, harm {harm}");
            }
        }
    }

    /// A place cut off to nothing or to a few zeros had a value, and so had one that is all zeros beside a third value. It is
    /// damaged, and never the older one of two. Only where neither place holds anything is it a first start that was stopped.
    #[test]
    fn a_place_that_lost_its_bytes_was_not_never_written() {
        let d = TestDir::new("durable-cut-off");
        put(&d, &["one", "two", "three"]);
        for bad in 0..2 {
            for len in [0, 1, 100, 4095, 4096] {
                let work = TestDir::new("durable-cut-off-work");
                sim::copy_tree(&d, &work);
                std::fs::write(work.join(NAMES[bad]), vec![0; len]).unwrap();
                let Found::One(left) = pair(&work).look() else { panic!("place {bad}, {len} zeros: {:?}", pair(&work).look()) };
                put(&work, &[]);
                assert_eq!(value(&work), left.body, "place {bad}, {len} zeros");
            }
        }
        for len in [0, 100, 4095, 4096] {
            let first = TestDir::new("durable-cut-off-first");
            put(&first, &["one"]);
            std::fs::write(first.join(NAMES[1]), vec![0; len]).unwrap();
            assert_eq!(matches!(pair(&first).look(), Found::Both { .. }), len == 4096, "{len} zeros beside the first value");
            assert_eq!(value(&first).unwrap(), b"one");
        }
        for (a, b) in [(0, None), (100, None), (4096, None), (4096, Some(0)), (100, Some(4096)), (0, Some(0))] {
            let begun = TestDir::new("durable-cut-off-begun");
            std::fs::write(begun.join(NAMES[0]), vec![0; a]).unwrap();
            if let Some(b) = b {
                std::fs::write(begun.join(NAMES[1]), vec![0; b]).unwrap();
            }
            assert_eq!(pair(&begun).look(), Found::Blank, "{a} and {b:?}");
            put(&begun, &["one"]);
            assert_eq!(value(&begun).unwrap(), b"one");
        }
    }

    /// A place is gone and made again. Its first sync fails, once or for a whole writer, and then it has its full length
    /// without having its clusters on the card. The power goes at every step after, also while the other place is written:
    /// what was confirmed last is there, from one of the two.
    #[test]
    fn a_place_made_again_is_on_the_card_before_the_other_is_touched() {
        for (fat, gone, errors) in [(false, 0, 1), (true, 0, 1), (true, 1, 1), (true, 0, 3), (true, 1, 3)] {
            let d = TestDir::new("durable-remade");
            put(&d, &["1", "2"]);
            std::fs::remove_file(d.join(NAMES[gone])).unwrap();
            let number = |root: &Path| std::str::from_utf8(&value(root).unwrap()).unwrap().parse::<u32>().unwrap();
            let start = number(&d);
            for step in 0..200 {
                let work = TestDir::new("durable-remade-work");
                sim::copy_tree(&d, &work);
                let mut errors = errors;
                sim::insert(&work, |c| {
                    c.fat = fat;
                    c.cut_at = Some(step);
                    c.rule = Some(Box::new(move |op, name| {
                        let fail = op == Op::SyncFile && name == NAMES[gone] && errors > 0;
                        errors -= i32::from(fail);
                        fail.then_some(Fault::Errno(libc::EIO))
                    }));
                });
                let mut confirmed = start;
                // Two writers, one after the other: the second knows nothing of the first one's trouble.
                for bodies in [["3", "4"], ["5", "6"]] {
                    let (slots, lock) = (pair(&work), lock(&work));
                    let Ok(mut w) = slots.writer(&lock) else { continue };
                    for body in bodies {
                        if w.write(body.as_bytes()).is_ok() {
                            confirmed = body.parse().unwrap();
                        }
                    }
                }
                let mut card = sim::eject();
                for loss in (0..16).map(|i| Loss::Some(step as u64 * 16 + i)).chain([Loss::All]) {
                    let left = TestDir::new("durable-remade-left");
                    card.after(loss, &left);
                    let got = number(&left);
                    assert!(got >= confirmed, "fat {fat}, place {gone}, step {step}, {loss:?}: {got}, confirmed was {confirmed}");
                }
                if !card.off {
                    assert_eq!(confirmed, 6);
                    break;
                }
                assert!(step < 199, "it never got through");
            }
        }
    }

    /// A folder with its parents, made here or by someone who was stopped before the first sync: what is saved in it is
    /// found again after a power cut, so every name on the way is on the card.
    #[test]
    fn every_folder_on_the_way_is_on_the_card() {
        for fat in [false, true] {
            for made_before in [false, true] {
                let d = TestDir::new("durable-path");
                sim::insert(&d, |c| c.fat = fat);
                let path = d.join("a/b/data");
                if made_before {
                    std::fs::create_dir_all(&path).unwrap();
                }
                let first = path.join("f");
                create_new(&ensure_path(&path, Some(&first)).unwrap(), "f", b"x").unwrap().1.proof().unwrap();
                let steps = sim::with(|c| c.steps);
                ensure_path(&path, Some(&first)).unwrap();
                let mut card = sim::eject();
                assert_eq!(card.steps, steps, "nothing to do the next time");
                let left = TestDir::new("durable-path-left");
                card.after(Loss::All, &left);
                assert_eq!(std::fs::read(left.join("a/b/data/f")).ok().as_deref(), Some(b"x".as_slice()), "fat {fat}, made before {made_before}");
            }
        }
    }

    /// One sync on the way to a new folder fails, at each folder in turn, and the same program tries again. Folders it made
    /// itself are made anew, and what is saved then is found after a power cut. Those that were there, or have something in them
    /// by now, are refused until the system has started again, because no second sync proves anything about their names.
    #[test]
    fn a_failed_sync_on_the_way_is_not_made_good_by_the_next() {
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum There {
            Nothing,
            /// Made by someone who was stopped before the first sync.
            Folders,
            /// Something else is saved in the new folder while its sync still runs.
            FileMeanwhile,
        }
        for there in [There::Nothing, There::Folders, There::FileMeanwhile] {
            for (fat, bad, errors) in [false, true].into_iter().flat_map(|f| ["data", "b", "a", "card"].map(|b| [(f, b, 1), (f, b, 2)])).flatten() {
                let at = format!("{there:?}, fat {fat}, {errors} errors at {bad}");
                let d = TestDir::new("durable-way");
                let card = d.join("card");
                std::fs::create_dir(&card).unwrap();
                let path = card.join("a/b/data");
                let (mut left, other) = (errors, path.join("other.json"));
                sim::insert(&card, |c| {
                    c.fat = fat;
                    c.rule = Some(Box::new(move |op, name| {
                        let fail = op == Op::SyncDir && name == bad && left > 0;
                        left -= i32::from(fail);
                        if fail && there == There::FileMeanwhile {
                            std::fs::write(&other, "x").unwrap();
                        }
                        fail.then_some(Fault::Errno(libc::EIO))
                    }));
                });
                if there == There::Folders {
                    open_or_make(&path).unwrap();
                }
                let save = |path: &Path| create_new(&ensure_path(path, Some(&path.join("f")))?, "f", b"x")?.1.proof();
                assert_eq!(save(&path).unwrap_err().raw_os_error(), Some(libc::EIO), "{at}");
                if there == There::Nothing {
                    for _ in 1..errors {
                        assert!(save(&path).is_err(), "{at}");
                    }
                    save(&path).unwrap_or_else(|e| panic!("{at}: {e}"));
                } else {
                    for _ in 0..3 {
                        assert_eq!(save(&path).unwrap_err().to_string(), "Unconfirmed", "{at}");
                    }
                }
                let after = d.join("after");
                sim::eject().after(Loss::All, &after);
                let path = after.join("a/b/data");
                if there != There::Nothing {
                    save(&path).unwrap_or_else(|e| panic!("{at}, after a restart: {e}"));
                    assert!(!path.join(DOUBT).exists(), "{at}");
                }
                assert_eq!(std::fs::read(path.join("f")).ok().as_deref(), Some(b"x".as_slice()), "{at}: confirmed, and gone");
            }
        }
    }

    /// The same without a power cut: once the system has started again, folders that are there are taken as they are.
    #[test]
    fn a_doubted_folder_is_good_again_after_a_restart() {
        let d = TestDir::new("durable-doubt");
        std::fs::write(d.join("other.json"), "x").unwrap();
        sim::insert(&d, |c| c.rule = Some(Box::new(|op, _| (op == Op::SyncDir).then_some(Fault::Errno(libc::EIO)))));
        assert!(ensure_path(&d, None).is_err());
        sim::with(|c| c.rule = None);
        // No sync at all may answer for it.
        let steps = sim::with(|c| c.steps);
        assert_eq!(ensure_path(&d, None).map(|_| ()).unwrap_err().to_string(), "Unconfirmed");
        assert_eq!(sim::eject().steps, steps);
        ensure_path(&d, None).unwrap();
        assert!(!d.join(DOUBT).exists() && d.join("other.json").exists());
    }

    /// The first value of a new pair, cut at every step: nothing, or the value. Never an unclear state.
    #[test]
    fn a_new_pair_is_empty_or_whole_after_a_power_cut() {
        for fat in [false, true] {
            let d = TestDir::new("durable-first");
            let act = |root: &Path| {
                let (slots, lock) = (pair(root), lock(root));
                if let Ok(mut w) = slots.writer(&lock) {
                    let _ = w.hold(b"one");
                };
            };
            sim::every_cut(&d, |c| c.fat = fat, act, |left, cut, loss| match pair(left).look() {
                Found::Both { newer, .. } | Found::One(newer) => {
                    assert!(newer.body.as_deref().is_none_or(|b| b == b"one"));
                    assert!(cut.is_some() || newer.body.is_some(), "confirmed, then gone: {loss:?}");
                }
                Found::Blank => assert!(cut.is_some(), "confirmed, then gone: {loss:?}"),
                Found::Unclear(why) => panic!("fat {fat}, step {cut:?}, {loss:?}: {why}"),
            });
        }
    }

    /// A file replaced by another, cut at every step: on a file system with whole renames always one of the two; and once
    /// `replace` returned, the new one, on FAT too.
    #[test]
    fn a_replaced_file_is_the_old_or_the_new_one() {
        for fat in [false, true] {
            let d = TestDir::new("durable-replace");
            std::fs::write(d.join("f"), "old").unwrap();
            std::fs::write(d.join("f.new"), "left over").unwrap();
            let act = |root: &Path| {
                let _ = replace(&DirFd::open_root_no_follow(root).unwrap(), "f", b"new");
            };
            sim::every_cut(&d, |c| c.fat = fat, act, |left, cut, loss| match std::fs::read(left.join("f")) {
                Ok(got) => assert!(got == b"new" || cut.is_some() && got == b"old", "fat {fat}, step {cut:?}, {loss:?}: {got:?}"),
                Err(_) => assert!(fat && cut.is_some(), "fat {fat}, step {cut:?}, {loss:?}: gone"),
            });
        }
    }

    /// Where these tests run nothing says how a handheld's own kernel orders its writes; the run says so instead of
    /// passing for that proof. On the device this same test shows which call its real mounts take.
    #[test]
    fn the_real_way_of_this_computer_is_named() {
        let d = TestDir::new("durable-real");
        let dir = DirFd::open_root_no_follow(&d).unwrap();
        let (_, synced) = create_new(&dir, "f", b"x").unwrap();
        println!("folder sync here: {synced:?}, FAT: {}. This proves no FAT write order; that takes the device's kernel.", is_fat(dir.as_raw_fd()));
        assert_eq!(std::fs::read(d.join("f")).unwrap(), b"x");
        assert_eq!(create_new(&dir, "f", b"y").unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        let (sub, _) = make_dir(&dir, "sub").unwrap();
        assert_eq!(make_dir(&dir, "sub").map(|_| ()).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        create_new(&sub, "f", b"z").unwrap().1.proof().unwrap();
        assert!(create_new(&dir, "../f", b"z").is_err() && create_new(&dir, "", b"z").is_err());
    }
}
