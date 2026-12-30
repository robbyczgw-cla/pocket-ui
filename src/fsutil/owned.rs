//! The steps a saved moment is put away with, in a folder where another program (a sync tool, a file share, the player's own
//! computer) may write at any time. Four rules, each kept by a type rather than by its callers:
//!
//! * **Nothing goes by name.** A name is only given with `O_CREAT | O_EXCL` or with a rename that can't replace, and content
//!   only goes through the descriptor that was compared ([`retire`], [`discard`]). What lies under a name by then is never
//!   touched by it.
//! * **Written is only what this process made.** [`Made`] has [`Made::append`], and no way to write at an offset; a file that
//!   was found ([`Own`]) has neither.
//! * **Comparing permits nothing.** [`Content`] says that two files are the same, for any file. Only a [`Known`], content that
//!   unpacks completely as one of our moments, permits emptying, and only together with a [`Settled`] successor.
//! * **Proven is what the card confirmed.** [`Durable::Proven`] and [`Settled`] come after the syncs of the file and of every
//!   folder involved; an error that would be easy to shrug off (`EINVAL` from a folder's sync) is [`Durable::Unproven`].
//!
//! ```no_run
//! use pocket_ui::fsutil::owned::{confirm, own, retire, Confirmed, Known};
//! # fn main() -> std::io::Result<()> {
//! let packed: Vec<u8> = Vec::new();
//! let old = own("a".as_ref())?;
//! let new = own("b".as_ref())?;
//! let known = Known::of(&packed).unwrap();
//! let Confirmed::Settled(after) = confirm(&new, known.content()) else { panic!() };
//! retire(old, &known, after);
//! # Ok(()) }
//! ```
//!
//! The same with content that was only compared doesn't compile:
//!
//! ```compile_fail,E0308
//! use pocket_ui::fsutil::owned::{confirm, own, retire, Confirmed, Known};
//! # fn main() -> std::io::Result<()> {
//! let packed: Vec<u8> = Vec::new();
//! let old = own("a".as_ref())?;
//! let new = own("b".as_ref())?;
//! let known = Known::of(&packed).unwrap();
//! let Confirmed::Settled(after) = confirm(&new, known.content()) else { panic!() };
//! retire(old, known.content(), after);
//! # Ok(()) }
//! ```
//!
//! nor without a confirmed successor:
//!
//! ```compile_fail,E0308
//! use pocket_ui::fsutil::owned::{confirm, own, retire, Confirmed, Known};
//! # fn main() -> std::io::Result<()> {
//! let packed: Vec<u8> = Vec::new();
//! let old = own("a".as_ref())?;
//! let new = own("b".as_ref())?;
//! let known = Known::of(&packed).unwrap();
//! let Confirmed::Settled(after) = confirm(&new, known.content()) else { panic!() };
//! retire(old, &known, new);
//! # Ok(()) }
//! ```
//!
//! nor twice with the same one:
//!
//! ```compile_fail,E0382
//! use pocket_ui::fsutil::owned::{confirm, own, retire, Confirmed, Known};
//! # fn main() -> std::io::Result<()> {
//! let packed: Vec<u8> = Vec::new();
//! let old = own("a".as_ref())?;
//! let new = own("b".as_ref())?;
//! let known = Known::of(&packed).unwrap();
//! let Confirmed::Settled(after) = confirm(&new, known.content()) else { panic!() };
//! retire(old, &known, after);
//! retire(own("c".as_ref())?, &known, after);
//! # Ok(()) }
//! ```
//!
//! A made file is written at its end:
//!
//! ```no_run
//! use pocket_ui::fsutil::owned::{make, Kind};
//! let mut made = make(".".as_ref(), "Game.pstate.auto.z".as_ref(), Kind::New).unwrap();
//! made.append(b"moment").unwrap();
//! ```
//!
//! never at an offset:
//!
//! ```compile_fail,E0599
//! use pocket_ui::fsutil::owned::{make, Kind};
//! let mut made = make(".".as_ref(), "Game.pstate.auto.z".as_ref(), Kind::New).unwrap();
//! made.write_at(b"moment", 0).unwrap();
//! ```
//!
//! and a found one not at all:
//!
//! ```compile_fail,E0599
//! let mut found = pocket_ui::fsutil::owned::own("Game.pstate.auto.z".as_ref()).unwrap();
//! found.append(b"moment").unwrap();
//! ```

use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

#[cfg(test)]
pub(crate) mod steps;
#[cfg(test)]
mod tests;

/// A moment is written and read in pieces of this size; before each written one the file's length is checked.
const PART: usize = 256 << 10;

/// Every sync is asked for twice. On vfat before Linux 5.8 one is not enough for a new or grown file or folder: the kernel
/// flushes the card first and writes the allocation table after it, so the table is only behind the next flush. A second
/// sync of something clean costs next to nothing elsewhere.
const SYNCS: usize = 2;

/// Where emptied files go, so that the folder of the moments stays small.
const EMPTIED: &str = ".pui-empty";

/// Every system call with a consequence and every point where another program could step in goes through here. Tests write
/// them down in order, let one fail, end the process there, or change the folder at exactly that point (`steps`).
#[cfg(not(test))]
#[inline(always)]
pub(crate) fn act<T>(_step: &'static str, _path: &Path, run: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    run()
}

#[cfg(test)]
pub(crate) fn act<T>(step: &'static str, path: &Path, run: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    super::crash_point(step);
    let done = match steps::before(step, path) {
        Some(errno) => Err(io::Error::from_raw_os_error(errno)),
        None => run(),
    };
    steps::note(step, path, done.as_ref().err());
    done
}

/// A point between two steps (see [`act`]).
pub(crate) fn point(name: &'static str, path: &Path) {
    let _ = act(name, path, || Ok(()));
}

fn folder(path: &Path) -> &Path {
    super::parent_dir(path).unwrap_or(Path::new("."))
}

/// Whether the card has it.
#[derive(Debug)]
pub enum Durable {
    Proven,
    /// It may be there after a power cut or not. Nothing else may be cleared away because of it.
    Unproven(io::Error),
}

impl From<io::Result<()>> for Durable {
    fn from(done: io::Result<()>) -> Durable {
        match done {
            Ok(()) => Durable::Proven,
            Err(e) => Durable::Unproven(e),
        }
    }
}

/// Which file it is, and the length and time that tell of a change to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ident {
    dev: u64,
    ino: u64,
    len: u64,
    mtime_ns: i128,
}

impl Ident {
    fn of(m: &fs::Metadata) -> Ident {
        Ident { dev: m.dev(), ino: m.ino(), len: m.len(), mtime_ns: m.mtime() as i128 * 1_000_000_000 + m.mtime_nsec() as i128 }
    }

    pub fn same_file(&self, other: &Ident) -> bool {
        (self.dev, self.ino) == (other.dev, other.ino)
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// What lies under a name, without following a link.
#[derive(Debug)]
pub enum Look {
    /// Nothing does. Only for `ENOENT`: every other error is [`Look::Unknown`].
    Free,
    File(Ident),
    /// A link, a folder, a device.
    Other,
    Unknown(io::Error),
}

pub fn look(path: &Path) -> Look {
    match act("look", path, || fs::symlink_metadata(path)) {
        Ok(m) if m.is_file() => Look::File(Ident::of(&m)),
        Ok(_) => Look::Other,
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => Look::Free,
        Err(e) => Look::Unknown(e),
    }
}

/// The whole content of a file, any file: one of ours, an old raw state, another program's, a damaged one. Says whether two
/// are the same and permits nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Content {
    len: u64,
    sha256: [u8; 32],
}

impl Content {
    pub fn of(bytes: &[u8]) -> Content {
        Content { len: bytes.len() as u64, sha256: Sha256::digest(bytes).into() }
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn sha256(&self) -> &[u8; 32] {
        &self.sha256
    }

    /// The sum as lists write it.
    pub fn hex(&self) -> String {
        self.sha256.iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// Content that is one of our moments, whole: it was unpacked to the end, every length and sum in it held. The only thing
/// [`retire`] empties a file for. A raw state of an old version has no sums, so there is no `Known` for it.
#[derive(Clone, Debug)]
pub struct Known {
    content: Content,
    _private: (),
}

impl Known {
    /// Unpacks `file`, the bytes of a whole file. There is no other way to a `Known`.
    pub fn of(file: &[u8]) -> Result<Known, crate::state_file::StateError> {
        Known::unpack(file).map(|(known, _)| known)
    }

    /// [`Known::of`] with the moment itself, as the core gets it.
    pub fn unpack(file: &[u8]) -> Result<(Known, Vec<u8>), crate::state_file::StateError> {
        let moment = crate::state_file::unpack_moment(file)?;
        Ok((Known { content: Content::of(file), _private: () }, moment))
    }

    pub fn content(&self) -> &Content {
        &self.content
    }
}

/// A regular file that lay there, held open since. It can be compared and moved, never written.
#[derive(Debug)]
pub struct Own {
    path: PathBuf,
    file: File,
    /// Folders a move left whose sync isn't proven yet: until it is, the old name can come back.
    left: Vec<PathBuf>,
    /// A sync of the file failed. The kernel reports that once and then takes the pages for written, so the next sync says
    /// yes without them; what is compared from then on is read from the card.
    doubt: Cell<bool>,
}

/// Opens what lies at `path`, for reading only: another program's file is not opened for writing to find that out.
pub fn own(path: &Path) -> io::Result<Own> {
    let not_a_file = || io::Error::new(io::ErrorKind::InvalidInput, "not a regular file");
    let seen = match look(path) {
        Look::File(i) => i,
        Look::Free => return Err(io::Error::from_raw_os_error(libc::ENOENT)),
        Look::Other => return Err(not_a_file()),
        Look::Unknown(e) => return Err(e),
    };
    // O_NONBLOCK: a pipe put there since the look must not hold the player up. It means nothing for a regular file.
    let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
    let file = act("open", path, || OpenOptions::new().read(true).custom_flags(flags).open(path))?;
    let m = file.metadata()?;
    if !m.is_file() || !Ident::of(&m).same_file(&seen) {
        return Err(not_a_file());
    }
    Ok(Own { path: path.to_path_buf(), file, left: Vec::new(), doubt: Cell::new(false) })
}

impl Own {
    /// The name it was last given or found under. Another program may have moved it since.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What the open file looks like now, whatever lies under its name.
    pub fn ident(&self) -> io::Result<Ident> {
        Ok(Ident::of(&self.file.metadata()?))
    }

    /// The whole content through the open file. An error when it changed on the way.
    pub fn content(&self) -> io::Result<Content> {
        self.steady(u64::MAX, |_| ())
    }

    /// [`Own::content`] with the bytes, for a file of at most `limit` bytes.
    pub fn read(&self, limit: u64) -> io::Result<(Vec<u8>, Content)> {
        // Not even begun for a file that is larger already; one that grows from here on is stopped in the loop.
        if self.ident()?.len > limit {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "larger than it may be"));
        }
        point("before_measure", &self.path);
        let mut bytes = Vec::new();
        let content = self.steady(limit, |part| bytes.extend_from_slice(part))?;
        Ok((bytes, content))
    }

    fn steady(&self, limit: u64, each: impl FnMut(&[u8])) -> io::Result<Content> {
        let before = self.ident()?;
        point("before_read", &self.path);
        let content = self.whole("read", limit, None, each)?;
        if self.ident()? != before || content.len != before.len {
            return Err(io::Error::other("the file changed while it was read"));
        }
        Ok(content)
    }

    /// Reads from the first byte to the end, noted as `step`. A file that grows meanwhile ends one byte past the length it
    /// began with, which is no content anyone expects. The limit holds here, whatever the length said before: one byte past
    /// it is read at most, and `each` never gets that part. `after_first` is a point for the tests.
    fn whole(&self, step: &'static str, limit: u64, after_first: Option<&'static str>, mut each: impl FnMut(&[u8])) -> io::Result<Content> {
        if self.doubt.get() {
            self.forget_pages();
        }
        let end = self.ident()?.len.min(limit).saturating_add(1);
        act(step, &self.path, || {
            let (mut hash, mut at, mut buf) = (Sha256::new(), 0u64, vec![0u8; PART]);
            while at < end {
                let want = (end - at).min(PART as u64) as usize;
                let n = match self.file.read_at(&mut buf[..want], at) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                if at + n as u64 > limit {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "larger than it may be"));
                }
                hash.update(&buf[..n]);
                each(&buf[..n]);
                if let (0, Some(name)) = (at, after_first) {
                    point(name, &self.path);
                }
                at += n as u64;
            }
            Ok(Content { len: at, sha256: hash.finalize().into() })
        })
    }

    /// The next read comes from the card, not from what the kernel kept of the write (it may keep pages all the same).
    fn forget_pages(&self) {
        point("forget_pages", &self.path);
        super::dirfd::drop_page_cache(&self.file);
    }

    /// The bytes on the card.
    fn sync_file(&self) -> io::Result<()> {
        for _ in 0..SYNCS {
            act("sync_file", &self.path, || self.file.sync_all()).inspect_err(|_| self.doubt.set(true))?;
        }
        Ok(())
    }

    /// The bytes, then the folder it is in, then those it came from. The file goes first: after a rename vfat's new entry
    /// says 0 bytes until the file itself is synced, and a folder synced before that puts the empty entry on the card.
    fn sync(&self) -> io::Result<()> {
        self.sync_file()?;
        for dir in std::iter::once(folder(&self.path)).chain(self.left.iter().map(PathBuf::as_path)) {
            if let Durable::Unproven(e) = sync_dir_proven(dir) {
                return Err(e);
            }
        }
        Ok(())
    }

    /// When it was written.
    pub fn modified(&self) -> io::Result<std::time::SystemTime> {
        self.file.metadata()?.modified()
    }

    /// How many names it has.
    pub fn names(&self) -> io::Result<u64> {
        Ok(self.file.metadata()?.nlink())
    }

    /// Whether its name still leads to it. An error when that can't be seen.
    pub fn in_place(&self) -> io::Result<bool> {
        Ok(match look(&self.path) {
            Look::File(i) => i.same_file(&self.ident()?),
            Look::Free | Look::Other => false,
            Look::Unknown(e) => return Err(e),
        })
    }

    /// A second handle of the same open file.
    pub fn again(&self) -> io::Result<Own> {
        Ok(Own { path: self.path.clone(), file: self.file.try_clone()?, left: self.left.clone(), doubt: self.doubt.clone() })
    }
}

/// A folder's entries on the card, or why that is not known. `syncfs` stands in where the file system has no sync of a
/// folder, but only from Linux 5.8 on: before that it answers yes whatever happened.
pub fn sync_dir_proven(dir: &Path) -> Durable {
    let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
    (|| {
        let d = act("open_dir", dir, || File::open(dir))?;
        for _ in 0..SYNCS {
            let Err(e) = act("sync_dir", dir, || d.sync_all()) else { continue };
            if !matches!(e.raw_os_error(), Some(libc::EINVAL | libc::ENOTSUP)) || !syncfs_reports_errors(&kernel_release()) {
                return Err(e);
            }
            act("sync_fs", dir, || syncfs(&d))?;
        }
        Ok(())
    })()
    .into()
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn syncfs(dir: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: an open descriptor of ours.
    if unsafe { libc::syncfs(dir.as_raw_fd()) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn syncfs(_: &File) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

fn kernel_release() -> String {
    fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default()
}

fn syncfs_reports_errors(release: &str) -> bool {
    let mut parts = release.split(|c: char| !c.is_ascii_digit()).map(|n| n.parse::<u32>().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0)) >= (5, 8)
}

/// Gives a file a name that is free. As one step where the file system can. exFAT on Linux 4.9 can't, and has no hard links
/// either: there, and nowhere else, it is looked at under the folder's lock first (`super::rename_if_free`).
pub(crate) fn rename_free(from: &Path, to: &Path) -> io::Result<()> {
    rename_looking(from, to, false)
}

/// `locked`: the caller has the lock of the folder already.
fn rename_looking(from: &Path, to: &Path, locked: bool) -> io::Result<()> {
    let refused = match rename_as_one_step(from, to) {
        Err(e) if matches!(e.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)) => e,
        done => return done,
    };
    if !has_no_links(from, to) {
        return Err(refused);
    }
    let _alone = if locked { None } else { Some(super::folder_lock(folder(to))?) };
    act("rename_looking", to, || super::rename_if_free(from, to))
}

/// Whether the file system refuses a second name for `from`. It is asked for one that nobody else has, and that goes again.
fn has_no_links(from: &Path, to: &Path) -> bool {
    let Ok(random) = random() else { return false };
    let second = to.with_file_name(format!(".pui-link-{random}"));
    let linked = act("link", to, || {
        #[cfg(test)]
        super::no_way::no_links()?;
        fs::hard_link(from, &second)
    });
    match linked {
        Ok(()) => {
            let _ = fs::remove_file(&second);
            false
        }
        Err(e) => super::refuses_links(&e),
    }
}

/// The rename that can't replace, and nothing else: `super::rename_no_replace` falls back to a hard link and then removes
/// the source by name, which could be another program's file by then.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn rename_as_one_step(from: &Path, to: &Path) -> io::Result<()> {
    if cfg!(target_os = "android") && !renameat2_is_allowed() {
        return Err(io::Error::from_raw_os_error(libc::ENOSYS));
    }
    let (a, b) = (std::ffi::CString::new(from.as_os_str().as_bytes())?, std::ffi::CString::new(to.as_os_str().as_bytes())?);
    act("rename", to, || {
        #[cfg(test)]
        if let Some(e) = super::no_way::refuses(from, to) {
            return Err(e);
        }
        // SAFETY: both are NUL-terminated paths that outlive the call; the kernel only reads them.
        let done = unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), NOREPLACE) };
        if done == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
    })
}

#[cfg(any(target_os = "linux", target_os = "android"))]
const NOREPLACE: libc::c_uint = 1;

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn rename_as_one_step(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::from_raw_os_error(libc::ENOSYS))
}

/// Older Android versions end an app for a system call that isn't on their list, instead of answering with an error. So the
/// first call is made by a child process, once.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn renameat2_is_allowed() -> bool {
    static ALLOWED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ALLOWED.get_or_init(|| {
        a_child_survives(|| {
            // SAFETY: empty NUL-terminated paths; the kernel answers ENOENT and changes nothing.
            unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, c"".as_ptr(), libc::AT_FDCWD, c"".as_ptr(), NOREPLACE) };
        })
    })
}

/// Whether a child process gets through `call`, which may only make system calls (other threads' locks stay locked in it).
#[cfg(any(target_os = "linux", target_os = "android"))]
fn a_child_survives(call: fn()) -> bool {
    // SAFETY: the child makes async-signal-safe calls only and leaves with _exit; the parent waits for exactly that child.
    unsafe {
        match libc::fork() {
            -1 => false,
            0 => {
                // The app's own crash handler would report this as a crash of the app.
                libc::signal(libc::SIGSYS, libc::SIG_DFL);
                call();
                libc::_exit(0)
            }
            child => {
                let mut status = 0;
                loop {
                    if libc::waitpid(child, &mut status, 0) == child {
                        return libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0;
                    }
                    if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                        return false;
                    }
                }
            }
        }
    }
}

/// Why a file is not, or not provably, where it was to go.
#[derive(Debug)]
pub enum Moved {
    /// It is where it was. `AlreadyExists`: something lies under the new name, and stays there untouched. That may be a
    /// second name of this very file: it still has its old one then, so it wasn't moved.
    Not(io::Error),
    /// Its name leads to another program's file. None: that file is where that program put it. Some: it isn't, or not
    /// provably, and has to be seen to first.
    Swapped(Option<Stray>),
    /// It has the new name, and the card hasn't confirmed it. [`placed`] or [`confirm`] go on from here.
    Unconfirmed(io::Error),
}

/// Another program's file that got the name of ours between the look and the rename, so that it was carried off, and that
/// isn't provably back under that name. It is whole; whoever gets this has to put it where it is found again.
#[derive(Debug)]
pub struct Stray {
    /// Where it lies: where our file was to go, or its own name again.
    pub path: PathBuf,
    /// The file, open, to know it by when it is moved again. None when it isn't a regular one, or can't be opened.
    pub file: Option<Own>,
    /// Why it isn't back, or not provably.
    pub why: io::Error,
}

/// What was carried off to `at` by mistake goes back to `name`. None when the card has confirmed that.
fn carry_back(at: &Path, name: &Path) -> Option<Stray> {
    let mut file = own(at).ok();
    if let Err(why) = rename_free(at, name) {
        return Some(Stray { path: at.to_path_buf(), file, why });
    }
    let proven = match &mut file {
        Some(f) => {
            now_at(f, name);
            f.sync().and_then(|()| if f.in_place()? { Ok(()) } else { Err(io::Error::other("another file has the name now")) })
        }
        None => [folder(name), folder(at)].into_iter().try_for_each(|dir| match sync_dir_proven(dir) {
            Durable::Proven => Ok(()),
            Durable::Unproven(e) => Err(e),
        }),
    };
    proven.err().map(|why| Stray { path: name.to_path_buf(), file, why })
}

/// Gives `own` the name `to`, if that is free, and has the card confirm it.
pub fn move_own(own: &mut Own, to: &Path) -> Result<(), Moved> {
    move_own_by(own, to, rename_free)
}

fn move_own_by(own: &mut Own, to: &Path, rename: fn(&Path, &Path) -> io::Result<()>) -> Result<(), Moved> {
    rename_own_by(own, to, rename)?;
    own.sync().map_err(Moved::Unconfirmed)?;
    own.left.clear();
    Ok(())
}

/// [`move_own`] without the syncs.
fn rename_own(own: &mut Own, to: &Path) -> Result<(), Moved> {
    rename_own_by(own, to, rename_free)
}

fn rename_own_by(own: &mut Own, to: &Path, rename: fn(&Path, &Path) -> io::Result<()>) -> Result<(), Moved> {
    let ours = own.ident().map_err(Moved::Not)?;
    if !own.in_place().map_err(Moved::Not)? {
        return Err(Moved::Swapped(None));
    }
    let renamed = match rename(&own.path, to) {
        // Taken, by whatever it is. Another name of our own file is no arrival either.
        Err(e) if e.raw_os_error() == Some(libc::EEXIST) => return Err(Moved::Not(e)),
        other => other,
    };
    let there = look(to);
    let arrived = matches!(&there, Look::File(i) if i.same_file(&ours));
    if let Err(e) = renamed {
        // Under both names it wasn't moved, and where the old one can't be seen nothing says that it was.
        let left = match look(&own.path) {
            Look::Free | Look::Other => true,
            Look::File(i) => !i.same_file(&ours),
            Look::Unknown(_) => false,
        };
        if !arrived || !left {
            return Err(Moved::Not(e));
        }
        // An error after the fact: it is there all the same.
        now_at(own, to);
        return Err(Moved::Unconfirmed(e));
    }
    match there {
        _ if arrived => {}
        Look::Unknown(e) => {
            now_at(own, to);
            return Err(Moved::Unconfirmed(e));
        }
        Look::Free => {
            now_at(own, to);
            return Err(Moved::Unconfirmed(io::Error::from_raw_os_error(libc::ENOENT)));
        }
        // The name was given to another file between the look and the rename. That one goes back.
        _ => return Err(Moved::Swapped(carry_back(to, &own.path))),
    }
    now_at(own, to);
    Ok(())
}

fn now_at(own: &mut Own, to: &Path) {
    let from = std::mem::replace(&mut own.path, to.to_path_buf());
    let dir = folder(&from).to_path_buf();
    if dir != folder(to) && !own.left.contains(&dir) {
        own.left.push(dir);
    }
}

/// Whether our file is on the card under its name. Enough to move it on, never to empty another file for it: that takes
/// [`confirm`].
pub fn placed(own: &Own) -> Durable {
    let done = own.sync().and_then(|()| match own.in_place()? {
        true => Ok(()),
        false => Err(io::Error::other("another file has the name now")),
    });
    done.into()
}

/// A successor whose whole content was just proven to be what it has to be, still open. It brings that content along, and
/// [`retire`] uses it up: a proof doesn't serve twice, and not later.
#[derive(Debug)]
pub struct Settled {
    own: Own,
    want: Content,
    _private: (),
}

#[derive(Debug)]
pub enum Confirmed {
    Settled(Settled),
    /// Not known yet. Nothing may be cleared away; the same question can be asked again.
    Unproven(io::Error),
    /// Another file has the name, or this one holds something else. It isn't ours any more.
    Changed,
}

/// Whether `own` is on the card, under its name, with exactly the content `want`. `want` never comes from the file that is
/// asked about: it is what was written, or what was read before.
pub fn confirm(own: &Own, want: &Content) -> Confirmed {
    let asked = (|| {
        own.sync()?;
        let before = own.ident()?;
        let same = |look: Look| match look {
            Look::File(i) => Ok(i == before),
            Look::Free | Look::Other => Ok(false),
            Look::Unknown(e) => Err(e),
        };
        if !same(look(&own.path))? || own.whole("read", u64::MAX, None, |_| ())? != *want {
            return Ok(None);
        }
        if !same(look(&own.path))? || own.ident()? != before {
            return Ok(None);
        }
        Ok(Some(own.again()?))
    })();
    match asked {
        Ok(Some(own)) => {
            point("settled", &own.path);
            Confirmed::Settled(Settled { own, want: want.clone(), _private: () })
        }
        Ok(None) => Confirmed::Changed,
        Err(e) => Confirmed::Unproven(e),
    }
}

/// What became of a file that was to be emptied. In every case but `Emptied` it holds what it held.
#[derive(Debug)]
pub enum Retired {
    /// With what was carried off by mistake while the empty file was put away.
    Emptied(Option<Stray>),
    /// It has to be kept, under a name where the player finds it: [`Own::path`] says where it is now.
    Kept(Own, Kept),
    /// The card gave no answer. To be tried again, with a new [`Settled`].
    Pending(Own, io::Error),
    /// Its name leads to another program's file by now, see [`Moved::Swapped`]. [`Own::path`] says nothing about where ours is.
    Swapped(Own, Option<Stray>),
    /// The successor isn't what it was. The file goes back under the name it had; what came of that is said with it.
    SuccessorChanged(Own, Result<(), Moved>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// It has a second name (older versions made hard links for Previous quit): emptying it would empty that one too.
    SecondName,
    /// It is the successor itself.
    Successor,
    /// Its content isn't the known one.
    Content,
    /// Another program wrote to it while this process did.
    Shared,
    /// Its content was the known one, and its length, time or number of names changed while that was checked.
    Touched,
}

/// Length, time and number of names of an open file.
fn stat_of(own: &Own, step: &'static str) -> io::Result<(Ident, u64)> {
    let m = act(step, &own.path, || own.file.metadata())?;
    Ok((Ident::of(&m), m.nlink()))
}

/// Empties `own` once `after` has taken its place. It gets a private name first; then its whole content has to be `known`,
/// after that the successor's whole content what it was, and `own` untouched since before its first byte was read. Only
/// then does its content go, through the descriptor it was read with.
pub fn retire(mut own: Own, known: &Known, after: Settled) -> Retired {
    let before = own.path.clone();
    let parked = if kind_of(&own.path) == Some(Kind::Out) {
        own.sync().map_err(Moved::Unconfirmed)
    } else {
        match private_name(own.path.file_name().unwrap_or_default(), Kind::Out) {
            Ok(name) => {
                let out = own.path.with_file_name(name);
                move_own(&mut own, &out)
            }
            Err(e) => Err(Moved::Not(e)),
        }
    };
    match parked {
        Ok(()) => {}
        Err(Moved::Not(e) | Moved::Unconfirmed(e)) => return Retired::Pending(own, e),
        Err(Moved::Swapped(stray)) => return Retired::Swapped(own, stray),
    }
    match own.in_place() {
        Ok(true) => {}
        Ok(false) => return Retired::Swapped(own, None),
        Err(e) => return Retired::Pending(own, e),
    }
    // From here on everything goes through one descriptor that can also empty the file.
    let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
    let opened = act("open_to_empty", &own.path, || OpenOptions::new().read(true).write(true).custom_flags(flags).open(&own.path))
        .and_then(|f| Ok((Ident::of(&f.metadata()?).same_file(&own.ident()?), f)));
    match opened {
        Ok((true, file)) => own.file = file,
        Ok((false, _)) => return Retired::Swapped(own, None),
        Err(e) => return Retired::Pending(own, e),
    }
    // Before the first byte is read: a time taken after it would already include a change to the part read by then.
    let first = match stat_of(&own, "first_stat") {
        Ok(s) => s,
        Err(e) => return Retired::Pending(own, e),
    };
    if first.1 != 1 {
        return Retired::Kept(own, Kept::SecondName);
    }
    match after.own.ident() {
        Ok(i) if i.same_file(&first.0) => return Retired::Kept(own, Kept::Successor),
        Ok(_) => {}
        Err(e) => return Retired::Pending(own, e),
    }
    match own.whole("read", u64::MAX, Some("after_first_old_block"), |_| ()) {
        Ok(c) if c == known.content => {}
        Ok(_) => return Retired::Kept(own, Kept::Content),
        Err(e) => return Retired::Pending(own, e),
    }
    // Reading up to 40 MB took its time. The successor is read once more, whole, as the last thing before the old one goes.
    point("before_last_check", &after.own.path);
    match confirm(&after.own, &after.want) {
        Confirmed::Settled(_) => {}
        Confirmed::Unproven(e) => return Retired::Pending(own, e),
        Confirmed::Changed => {
            let back = if own.path == before { Ok(()) } else { move_own(&mut own, &before) };
            return Retired::SuccessorChanged(own, back);
        }
    }
    match stat_of(&own, "last_stat") {
        Ok(s) if s == first => {}
        Ok(_) => return Retired::Kept(own, Kept::Touched),
        Err(e) => return Retired::Pending(own, e),
    }
    empty(own)
}

/// Only [`retire`] and [`discard`] come here, with a file they have just compared through this descriptor.
fn empty(mut own: Own) -> Retired {
    if let Err(e) = act("empty", &own.path, || own.file.set_len(0)) {
        return Retired::Pending(own, e);
    }
    // Neither of these needs a proof: whatever a power cut brings back is a whole file that is kept, or an empty one.
    let _ = own.sync_file();
    Retired::Emptied(put_away(&mut own))
}

/// An empty file into the folder of such files. It stays where it is if that fails. Some: another program's file went there
/// in its place.
fn put_away(own: &mut Own) -> Option<Stray> {
    let (Some(name), dir) = (own.path.file_name(), folder(&own.path).join(EMPTIED)) else { return None };
    let to = dir.join(name);
    if matches!(look(&dir), Look::Free) {
        let _ = act("make_dir", &dir, || fs::create_dir(&dir));
    }
    if fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
        if let Err(Moved::Swapped(stray)) = rename_own(own, &to) {
            return stray;
        }
    }
    None
}

/// What a private file is for: its name ends with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A new moment that has no name of its own yet.
    New,
    /// A moment on its way out.
    Out,
    /// The parked mark.
    Mark,
    /// What a game's files are on their way to while they get another name (`moments::outside`).
    Move,
}

impl Kind {
    const ALL: [Kind; 4] = [Kind::New, Kind::Out, Kind::Mark, Kind::Move];

    fn suffix(self) -> &'static str {
        match self {
            Kind::New => ".new",
            Kind::Out => ".out",
            Kind::Mark => ".mark",
            Kind::Move => ".move",
        }
    }
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The kind and family of a private name, `.pui-<16 hex: family>-<32 hex: random>.<kind>`. A name says nothing about who
/// made the file.
fn private_parts(name: &OsStr) -> Option<(Kind, &str)> {
    let rest = name.to_str()?.strip_prefix(".pui-")?;
    let (kind, rest) = Kind::ALL.iter().find_map(|k| Some((*k, rest.strip_suffix(k.suffix())?)))?;
    let (family, random) = rest.split_once('-')?;
    (is_hex(family, 16) && is_hex(random, 32)).then_some((kind, family))
}

pub fn kind_of(path: &Path) -> Option<Kind> {
    private_parts(path.file_name()?).map(|(kind, _)| kind)
}

/// The family a file belongs to, as private names carry it: the same for a game's Continue, everything set aside from it
/// (`.taken`, `.prev`, `.kept0` ...), its raw form of old versions, and the private files made for any of them.
pub fn family_of(name: &OsStr) -> String {
    if let Some((_, family)) = private_parts(name) {
        return family.to_string();
    }
    const AUTO: &[u8] = b".pstate.auto";
    let bytes = name.as_bytes();
    let base = bytes.windows(AUTO.len()).rposition(|w| w == AUTO).map_or(bytes, |at| &bytes[..at + AUTO.len()]);
    hex(&Sha256::digest(base)[..8])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn random() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(hex(&bytes))
}

/// A new private name in the family of `name`. At most 59 bytes, however long the game's name is.
fn private_name(name: &OsStr, kind: Kind) -> io::Result<OsString> {
    Ok(format!(".pui-{}-{}{}", family_of(name), random()?, kind.suffix()).into())
}

/// [`private_name`] in the folder of `path`, for a file that gets it by a rename.
pub fn private_path(path: &Path, kind: Kind) -> io::Result<PathBuf> {
    Ok(path.with_file_name(private_name(path.file_name().unwrap_or_default(), kind)?))
}

/// A file this process made, open ever since. Bytes go to its end, whatever another program has put there meanwhile.
#[derive(Debug)]
pub struct Made {
    own: Own,
    written: u64,
    /// Written, on the card and read back: this is what it holds. Nothing is appended any more.
    whole: Option<Content>,
    /// A write failed or found the file longer than what was written.
    broken: bool,
    /// The file didn't hold what was written, at some point: another program has it too, and it is never emptied.
    shared: bool,
}

/// Makes an empty private file in `dir`, for the family of `name`. Nothing that lies there is opened or used again, not even
/// an empty file.
pub fn make(dir: &Path, name: &OsStr, kind: Kind) -> io::Result<Made> {
    make_at(dir.join(private_name(name, kind)?))
}

fn make_at(path: PathBuf) -> io::Result<Made> {
    // `append` is O_APPEND, `create_new` is O_CREAT | O_EXCL.
    let mut options = OpenOptions::new();
    options.read(true).append(true).create_new(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let file = act("make", &path, || options.open(&path))?;
    let own = Own { path, file, left: Vec::new(), doubt: Cell::new(false) };
    Ok(Made { own, written: 0, whole: None, broken: false, shared: false })
}

impl Made {
    pub fn path(&self) -> &Path {
        self.own.path()
    }

    /// Which file it is, for an inventory that has to leave out the ones this process is busy with.
    pub fn ident(&self) -> io::Result<Ident> {
        self.own.ident()
    }

    /// Writes `bytes` at the end, in parts. When the file isn't as long as what was written so far, another program has put
    /// something there: the writing stops, for good, and what that program wrote stays. What arrives between that look and
    /// the write stays as well, before our part, and shows at the next look.
    pub fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.broken || self.whole.is_some() {
            return Err(io::Error::other("nothing more is written to this file"));
        }
        self.broken = true;
        let mut rest = bytes;
        while !rest.is_empty() {
            point(if self.written == 0 { "before_first_part" } else { "between_parts" }, &self.own.path);
            self.as_long_as_written()?;
            point("before_write", &self.own.path);
            let part = &rest[..rest.len().min(PART)];
            match act("write", &self.own.path, || (&self.own.file).write(part)) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => {
                    self.written += n as u64;
                    rest = &rest[n..];
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        self.broken = false;
        Ok(())
    }

    fn as_long_as_written(&mut self) -> io::Result<()> {
        if self.own.ident()?.len != self.written {
            self.shared = true;
            return Err(io::Error::new(io::ErrorKind::InvalidData, "another program wrote to the new file"));
        }
        Ok(())
    }

    /// The time it was taken, for a copy of an older moment. Before [`Made::finish`], after the last [`Made::append`].
    pub fn set_modified(&mut self, at: std::time::SystemTime) -> io::Result<()> {
        if self.broken || self.whole.is_some() {
            return Err(io::Error::other("nothing more is changed about this file"));
        }
        self.own.file.set_modified(at)
    }

    /// The finished file as one that stays where it is, and what it holds: a moment that didn't get its name keeps the
    /// private one. None when it isn't finished.
    pub fn leave(self) -> Option<(Own, Content)> {
        let whole = self.whole?;
        Some((self.own, whole))
    }

    /// Has the card confirm the file and reads it back from there: it holds `bytes`, all that was to be written, and nothing
    /// else. Once: a finished file stays as it was found then.
    pub fn finish(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.broken || self.whole.is_some() {
            return Err(io::Error::other("this file can't be finished, or was already"));
        }
        self.broken = true;
        point("after_last_part", &self.own.path);
        self.as_long_as_written()?;
        self.own.sync()?;
        self.own.forget_pages();
        let want = Content::of(bytes);
        if self.own.content()? != want {
            self.shared = true;
            return Err(io::Error::new(io::ErrorKind::InvalidData, "the new file doesn't read back as it was written"));
        }
        self.whole = Some(want);
        self.broken = false;
        Ok(())
    }

    /// Gives the finished file its name, if that is free. Comes back with the content it has to have. Nothing is proven by
    /// this: [`confirm`] has to follow, and does all the syncs. On an error the file is still the private one.
    pub fn publish(mut self, to: &Path) -> Result<(Own, Content), (Made, Moved)> {
        let Some(want) = self.whole.clone() else {
            return Err((self, Moved::Not(io::Error::other("not finished"))));
        };
        match rename_own(&mut self.own, to) {
            Ok(()) | Err(Moved::Unconfirmed(_)) => Ok((self.own, want)),
            Err(e) => Err((self, e)),
        }
    }
}

/// Clears away an attempt of this process that came to nothing. `written` is what was to be written. Only a file with exactly
/// the bytes that our own writes reported is emptied. What another program added stays, also when it is what would have
/// come next: how much of the file is ours is what was counted, never what is found there.
pub fn discard(made: Made, written: &[u8]) -> Retired {
    let Made { own, written: ours, shared, .. } = made;
    point("before_discard", &own.path);
    let first = match stat_of(&own, "first_stat") {
        Ok(s) => s,
        Err(e) => return Retired::Pending(own, e),
    };
    if first.1 > 1 {
        return Retired::Kept(own, Kept::SecondName);
    }
    if shared || first.0.len != ours {
        return Retired::Kept(own, Kept::Shared);
    }
    let beginning = usize::try_from(ours).ok().and_then(|n| written.get(..n)).map(Content::of);
    match own.whole("read", u64::MAX, None, |_| ()) {
        Ok(c) if Some(&c) == beginning.as_ref() => {}
        Ok(_) => return Retired::Kept(own, Kept::Content),
        Err(e) => return Retired::Pending(own, e),
    }
    match stat_of(&own, "last_stat") {
        Ok(s) if s == first => {}
        Ok(_) => return Retired::Kept(own, Kept::Touched),
        Err(e) => return Retired::Pending(own, e),
    }
    empty(own)
}

/// Whether moments can be moved about on a card at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Volume {
    /// A name can be given without replacing anything (on exFAT of Linux 4.9: under the folder's lock, see [`rename_free`]),
    /// and a folder synced.
    Swap,
    /// Not so. Moments stay where they are.
    Fixed(Why),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// The file system can't. That stays so.
    Cant(&'static str),
    /// Something went wrong while asking (a full card, a read error). The next question may have another answer.
    Trouble(String),
}

/// The two probe files' content, and the names they have for good. `c` is the free name one of them visits.
const PROBE: [&[u8]; 2] = [b"pocket-ui probe a\n", b"pocket-ui probe b\n"];

/// Asks the card of `dir`, by doing it with two small files of our own: once per mount, answers that stay so are kept as
/// long as this program runs.
pub fn volume(dir: &Path) -> Volume {
    static ASKED: std::sync::Mutex<Answers> = std::sync::Mutex::new(Vec::new());
    volume_once(dir, &ASKED)
}

/// (mount, device, its source, its file system), and what it answered.
type Answers = Vec<((Option<u64>, u64, Option<String>, Option<String>), Volume)>;

fn volume_once(dir: &Path, asked: &std::sync::Mutex<Answers>) -> Volume {
    let key = super::dirfd::DirFd::open_root_allow_mount(dir)
        .and_then(|d| super::dirfd::MountIdentity::from_dir_fd(&d))
        .ok()
        .filter(|m| m.mnt_id.is_some())
        .map(|m| (m.mnt_id, m.dev, m.mount_source, m.fstype));
    let asked = || asked.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, v)) = asked().iter().find(|(k, _)| Some(k) == key.as_ref()) {
        return v.clone();
    }
    let answer = probe(dir);
    if let (Some(key), Volume::Swap | Volume::Fixed(Why::Cant(_))) = (key, &answer) {
        asked().push((key, answer.clone()));
    }
    answer
}

fn probe(dir: &Path) -> Volume {
    // Two programs asking at once would take each other's file for missing. A card without this lock is asked all the same.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let every = std::time::Duration::from_millis(20);
    let alone = File::open(dir).and_then(|d| super::FlockGuard::poll(d, every, || std::time::Instant::now() >= until));
    match ask(dir, matches!(alone, Ok(Some(_)))) {
        Ok(()) => Volume::Swap,
        Err(why) => Volume::Fixed(why),
    }
}

/// An error of the probe: the file system's no, or trouble of the moment.
fn why(what: &'static str, e: io::Error) -> Why {
    match e.raw_os_error() {
        Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP | libc::EPERM) => Why::Cant(what),
        _ => Why::Trouble(format!("{what}: {e}")),
    }
}

/// `locked`: this thread has the folder's lock, which a second handle would wait for in vain.
fn ask(dir: &Path, locked: bool) -> Result<(), Why> {
    let trouble = |e: io::Error| Why::Trouble(e.to_string());
    let [a, b, c] = probe_files(dir, locked).map_err(trouble)?;
    let both_whole = || -> Result<bool, Why> { Ok(holds(&a, PROBE[0]).map_err(trouble)? && holds(&b, PROBE[1]).map_err(trouble)?) };
    // A name that is taken.
    match rename_looking(&a, &b, locked) {
        Err(e) if e.raw_os_error() == Some(libc::EEXIST) => {}
        Err(e) => return Err(why("rename without replacing", e)),
        Ok(()) => return Err(Why::Cant("a rename replaces what is there")),
    }
    if !both_whole()? {
        return Err(Why::Cant("a refused rename changes the files"));
    }
    // A free one, there and back. Its own question: exFAT on Linux 4.9 says EEXIST above, because the kernel looks before the
    // file system is asked, and EINVAL here. Without hard links either, it is done under the lock.
    let mut file = own(&a).map_err(trouble)?;
    let rename: fn(&Path, &Path) -> io::Result<()> = if locked { |from: &Path, to: &Path| rename_looking(from, to, true) } else { rename_free };
    for to in [&c, &a] {
        match move_own_by(&mut file, to, rename) {
            Ok(()) => {}
            Err(Moved::Not(e)) => return Err(why("rename to a free name", e)),
            Err(Moved::Unconfirmed(e)) => {
                // Back under its name for the next time, if the card lets it.
                let _ = rename_own_by(&mut file, &a, rename);
                return Err(why("sync of a folder", e));
            }
            Err(Moved::Swapped(stray)) => {
                let lies = stray.map_or(String::new(), |s| format!("; its file is at {}", s.path.display()));
                return Err(Why::Trouble(format!("another program moved the probe file{lies}")));
            }
        }
    }
    if !both_whole()? {
        return Err(Why::Cant("a rename changes the file"));
    }
    Ok(())
}

fn holds(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    match own(path) {
        Ok(f) => Ok(f.ident()?.len == bytes.len() as u64 && f.content()? == Content::of(bytes)),
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::InvalidInput) => Ok(false),
        Err(e) => Err(e),
    }
}

/// The pair `[a, b]` as an earlier question left it, or a new one, and the free name `c`. The files are made once and only
/// renamed after that, so a full card can still be asked. One that holds anything else is left alone, and another pair made.
fn probe_files(dir: &Path, locked: bool) -> io::Result<[PathBuf; 3]> {
    let names = |id: &str| ["a", "b", "c"].map(|n| dir.join(format!(".pui-probe-{id}-{n}")));
    let mut ids: Vec<String> = Vec::new();
    for e in fs::read_dir(dir)? {
        let name = e?.file_name();
        let id = name.to_str().and_then(|n| n.strip_prefix(".pui-probe-")).and_then(|n| n.rsplit_once('-')).map(|(id, _)| id);
        if let Some(id) = id.filter(|id| is_hex(id, 32) && !ids.iter().any(|i| i == id)) {
            ids.push(id.to_string());
        }
    }
    ids.sort();
    'pairs: for id in &ids {
        let [a, b, c] = names(id);
        // Ended between the two renames: the file is still visiting.
        if matches!(look(&a), Look::Free) && holds(&c, PROBE[0])? {
            let _ = rename_looking(&c, &a, locked);
        }
        if !matches!(look(&c), Look::Free) {
            continue;
        }
        for (path, bytes) in [(&a, PROBE[0]), (&b, PROBE[1])] {
            match look(path) {
                // The other half was never made (a full card, a power cut).
                Look::Free => make_probe_file(path, bytes)?,
                _ if holds(path, bytes)? => {}
                _ => continue 'pairs,
            }
        }
        return Ok([a, b, c]);
    }
    let [a, b, c] = names(&random()?);
    make_probe_file(&a, PROBE[0])?;
    make_probe_file(&b, PROBE[1])?;
    Ok([a, b, c])
}

fn make_probe_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut made = make_at(path.to_path_buf())?;
    let done = made.append(bytes).and_then(|()| made.finish(bytes));
    if done.is_err() {
        discard(made, bytes);
    }
    done
}
