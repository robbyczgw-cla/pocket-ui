//! libretro's virtual file system interface (version 3) on top of buffered POSIX streams. Some cores (Stella
//! among them) read their files only through it; without it they cannot even open the ROM.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};

/// Logs every call (POCKET_CORE_TRACE=1), to see what a core does with the interface.
pub static TRACE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn trace(msg: impl FnOnce() -> String) {
    if TRACE.load(std::sync::atomic::Ordering::Relaxed) {
        eprintln!("[vfs] {}", msg());
    }
}

const READ: c_uint = 1;
const WRITE: c_uint = 2;
const UPDATE_EXISTING: c_uint = 4;
const STAT_VALID: c_int = 1;
const STAT_DIR: c_int = 2;
const STAT_CHAR_SPECIAL: c_int = 4;

pub struct File {
    /// Null for a file with `own`.
    stream: *mut libc::FILE,
    path: CString,
    writable: bool,
    /// PPSSPP's written files: every byte leaves through one place that looks at the file first (`psp::Written`).
    own: Option<psp::Written>,
}

pub struct Dir {
    dir: *mut libc::DIR,
    entry: *mut libc::dirent,
    hidden: bool,
}

unsafe extern "C" fn get_path(f: *mut File) -> *const c_char {
    (*f).path.as_ptr()
}

/// Dreamcast: the folder where ROCKNIX's standalone Flycast keeps one memory card per game
/// (`<game id>_vmu_save_A1.bin`, in `bios/dc`); see `share_flycast_vmus`.
static FLYCAST_VMU_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Lets the Flycast core use the standalone emulator's memory card of each game, so a game saved in
/// one is continued in the other. With per-game cards (`flycast_per_content_vmus`), the core opens
/// `<save dir>/<game id>.A1.bin`; that name becomes a link to `<dir>/<game id>_vmu_save_A1.bin`, made
/// when the core first opens it (the game id is known only then). A dangling link is fine: the card
/// is created through it.
pub fn share_flycast_vmus(dir: &std::path::Path) {
    let _ = FLYCAST_VMU_DIR.set(dir.to_path_buf());
}

/// Prepares `bios/dc` for Nodosumi when the player already has Flycast's `dc_flash.bin` or `dc_boot.bin`:
/// - Copies `dc_flash.bin` to `flash.bin` when `flash.bin` is absent (copy rather than symlink, because
///   Nodosumi rewrites `flash.bin` in place and Brick cards use FAT32).
/// - Copies `dc_boot.bin` to `boot.bin` only when `want_boot_rom` is true (Console boot screen on a fresh
///   start) and `boot.bin` is absent, keeping Nodosumi's HLE fast boot untouched otherwise.
pub fn prepare_nodosumi_dc_dir(dc_dir: &std::path::Path, want_boot_rom: bool) {
    if !dc_dir.is_dir() {
        return;
    }
    let copy_if_missing = |src_name: &str, dst_name: &str| {
        let src = dc_dir.join(src_name);
        let dst = dc_dir.join(dst_name);
        if !dst.exists() && src.is_file() {
            if let Err(e) = std::fs::copy(&src, &dst) {
                eprintln!("nodosumi dc file {} -> {}: {e}", src.display(), dst.display());
            }
        }
    };
    copy_if_missing("dc_flash.bin", "flash.bin");
    if want_boot_rom {
        copy_if_missing("dc_boot.bin", "boot.bin");
    }
}

/// `MK-5111750.A1.bin` → `MK-5111750_vmu_save_A1.bin`, for the card names Flycast's core uses.
fn standalone_vmu_name(file: &str) -> Option<String> {
    let (id, slot) = file.strip_suffix(".bin")?.rsplit_once('.')?;
    let b = slot.as_bytes();
    let card = b.len() == 2 && (b'A'..=b'D').contains(&b[0]) && (b'1'..=b'2').contains(&b[1]);
    let id_ok = !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_');
    (card && id_ok).then(|| format!("{id}_vmu_save_{slot}.bin"))
}

/// Links a per-game memory card the core is about to open to the standalone emulator's (see
/// `share_flycast_vmus`). A card the core made on its own before moves there unless the standalone
/// one exists; then it is kept as `.pocket-core.bak`.
fn link_flycast_vmu(path: &std::path::Path) {
    let (Some(dir), Some(name)) = (FLYCAST_VMU_DIR.get(), path.file_name().and_then(|n| n.to_str()).and_then(standalone_vmu_name)) else {
        return;
    };
    if path.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
        return;
    }
    let target = dir.join(name);
    if path.exists() {
        let moved = if target.exists() {
            std::fs::rename(path, path.with_extension("bin.pocket-core.bak"))
        } else {
            std::fs::rename(path, &target)
        };
        if moved.is_err() {
            return;
        }
    }
    match std::os::unix::fs::symlink(&target, path) {
        Ok(()) => eprintln!("memory card {} -> {}", path.display(), target.display()),
        Err(e) => eprintln!("memory card link {}: {e}", path.display()),
    }
}

unsafe extern "C" fn open(path: *const c_char, mode: c_uint, _hints: c_uint) -> *mut File {
    if let Some(done) = psp::guarded(|g| g.open(CStr::from_ptr(path), mode)).flatten() {
        trace(|| format!("open {:?} mode {mode} -> {}", CStr::from_ptr(path), if done.is_null() { "refused or missing" } else { "guarded" }));
        return done;
    }
    if FLYCAST_VMU_DIR.get().is_some() {
        if let Ok(p) = CStr::from_ptr(path).to_str() {
            link_flycast_vmu(std::path::Path::new(p));
        }
    }
    let flags = match (mode & READ != 0, mode & WRITE != 0) {
        (true, true) => libc::O_RDWR | if mode & UPDATE_EXISTING != 0 { 0 } else { libc::O_CREAT | libc::O_TRUNC },
        (false, true) => libc::O_WRONLY | if mode & UPDATE_EXISTING != 0 { 0 } else { libc::O_CREAT | libc::O_TRUNC },
        _ => libc::O_RDONLY,
    };
    let fd = libc::open(path, flags | libc::O_CLOEXEC, 0o644 as c_uint);
    trace(|| format!("open {:?} mode {mode} -> {fd}", CStr::from_ptr(path)));
    if fd < 0 {
        return std::ptr::null_mut();
    }
    // Cores use this as stdio (including byte-at-a-time fputc/fgets). In particular,
    // PCSX formats a missing 128 KiB memory card with 131072 writes. Unbuffered
    // writes on the Brick's sync-mounted FAT card stall startup for minutes.
    // Keep open's creation/truncation flags; fdopen only adds stdio buffering.
    let stream_mode = if mode & WRITE == 0 { c"rb" } else if mode & READ != 0 { c"r+b" } else { c"wb" };
    streamed(fd, stream_mode, CStr::from_ptr(path), mode & WRITE != 0)
}

/// A file on stdio; takes `fd` over.
unsafe fn streamed(fd: c_int, stream_mode: &CStr, path: &CStr, writable: bool) -> *mut File {
    let stream = libc::fdopen(fd, stream_mode.as_ptr());
    if stream.is_null() {
        libc::close(fd);
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(File { stream, path: path.to_owned(), writable, own: None }))
}

unsafe extern "C" fn close(f: *mut File) -> c_int {
    let mut f = Box::from_raw(f);
    if let Some(own) = f.own.as_mut() {
        return own.close();
    }
    libc::fclose(f.stream)
}

unsafe extern "C" fn size(f: *mut File) -> i64 {
    if let Some(own) = (*f).own.as_mut() {
        return own.size();
    }
    let mut st: libc::stat = std::mem::zeroed();
    // Bionic rejects fflush on a read-only stream (EBADF), even before its first read.
    // ROM size must not depend on an output operation; writable save files still flush pending bytes.
    if (!(*f).writable || libc::fflush((*f).stream) == 0) && libc::fstat(libc::fileno((*f).stream), &mut st) == 0 {
        st.st_size as i64
    } else {
        -1
    }
}

unsafe extern "C" fn truncate(f: *mut File, len: i64) -> i64 {
    if let Some(own) = (*f).own.as_mut() {
        return own.truncate(len);
    }
    if libc::fflush((*f).stream) == 0 && libc::ftruncate(libc::fileno((*f).stream), len as libc::off_t) == 0 {
        0
    } else {
        -1
    }
}

unsafe extern "C" fn tell(f: *mut File) -> i64 {
    if let Some(own) = (*f).own.as_mut() {
        return own.tell();
    }
    libc::ftello((*f).stream) as i64
}

unsafe extern "C" fn seek(f: *mut File, offset: i64, whence: c_int) -> i64 {
    if let Some(own) = (*f).own.as_mut() {
        return own.seek(offset, whence);
    }
    let w = match whence {
        0 => libc::SEEK_SET,
        1 => libc::SEEK_CUR,
        _ => libc::SEEK_END,
    };
    // Like RetroArch's own implementation: 0 on success, -1 on failure (not the new position; cores
    // such as pcsx_rearmed treat any non-zero result as an error).
    let r = libc::fseeko((*f).stream, offset as libc::off_t, w) as i64;
    trace(|| format!("seek fd {} {offset} whence {whence} -> {r}", libc::fileno((*f).stream)));
    r
}

unsafe extern "C" fn read(f: *mut File, buf: *mut c_void, len: u64) -> i64 {
    if let Some(own) = (*f).own.as_mut() {
        return own.read(std::slice::from_raw_parts_mut(buf.cast(), len as usize));
    }
    let n = libc::fread(buf, 1, len as usize, (*f).stream);
    let r = if n == 0 && libc::ferror((*f).stream) != 0 { -1 } else { n as i64 };
    trace(|| format!("read fd {} {len} -> {r}", libc::fileno((*f).stream)));
    r
}

unsafe extern "C" fn write(f: *mut File, buf: *const c_void, len: u64) -> i64 {
    if let Some(own) = (*f).own.as_mut() {
        return own.write(std::slice::from_raw_parts(buf.cast(), len as usize));
    }
    let n = libc::fwrite(buf, 1, len as usize, (*f).stream);
    if n == 0 && libc::ferror((*f).stream) != 0 { -1 } else { n as i64 }
}

unsafe extern "C" fn flush(f: *mut File) -> c_int {
    if let Some(own) = (*f).own.as_mut() {
        return own.flush();
    }
    if !(*f).writable { return 0; }
    if libc::fflush((*f).stream) != 0 { return -1; }
    libc::fsync(libc::fileno((*f).stream))
}

unsafe extern "C" fn remove(path: *const c_char) -> c_int {
    psp::guarded(|g| g.remove(CStr::from_ptr(path))).unwrap_or_else(|| libc::unlink(path))
}

unsafe extern "C" fn rename(from: *const c_char, to: *const c_char) -> c_int {
    psp::guarded(|g| g.rename(CStr::from_ptr(from), CStr::from_ptr(to))).unwrap_or_else(|| libc::rename(from, to))
}

unsafe extern "C" fn stat(path: *const c_char, size_out: *mut i32) -> c_int {
    let mut st: libc::stat = std::mem::zeroed();
    let found = match psp::guarded(|g| g.stat(CStr::from_ptr(path))).flatten() {
        Some(private) => private.map(|p| st = p).is_some(),
        None => libc::stat(path, &mut st) == 0,
    };
    if !found {
        trace(|| format!("stat {:?} -> missing", CStr::from_ptr(path)));
        return 0;
    }
    trace(|| format!("stat {:?} -> size {}", CStr::from_ptr(path), st.st_size));
    if !size_out.is_null() {
        *size_out = st.st_size as i32;
    }
    let kind = st.st_mode & libc::S_IFMT;
    STAT_VALID | if kind == libc::S_IFDIR { STAT_DIR } else { 0 } | if kind == libc::S_IFCHR { STAT_CHAR_SPECIAL } else { 0 }
}

unsafe extern "C" fn mkdir(path: *const c_char) -> c_int {
    if let Some(done) = psp::guarded(|g| g.mkdir(CStr::from_ptr(path))).flatten() {
        return done;
    }
    if libc::mkdir(path, 0o755) == 0 {
        0
    } else if std::io::Error::last_os_error().raw_os_error() == Some(libc::EEXIST) {
        -2
    } else {
        -1
    }
}

unsafe extern "C" fn opendir(path: *const c_char, hidden: bool) -> *mut Dir {
    let dir = psp::guarded(|g| g.opendir(CStr::from_ptr(path))).flatten().unwrap_or_else(|| libc::opendir(path));
    if dir.is_null() {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(Dir {
        dir,
        entry: std::ptr::null_mut(),
        hidden,
    }))
}

unsafe extern "C" fn readdir(d: *mut Dir) -> bool {
    loop {
        (*d).entry = libc::readdir((*d).dir);
        if (*d).entry.is_null() {
            return false;
        }
        let name = CStr::from_ptr((*(*d).entry).d_name.as_ptr()).to_bytes();
        if (*d).hidden || !name.starts_with(b".") {
            return true;
        }
    }
}

unsafe extern "C" fn dirent_get_name(d: *mut Dir) -> *const c_char {
    (*(*d).entry).d_name.as_ptr()
}

unsafe extern "C" fn dirent_is_dir(d: *mut Dir) -> bool {
    (*(*d).entry).d_type == libc::DT_DIR
}

unsafe extern "C" fn closedir(d: *mut Dir) -> c_int {
    let d = Box::from_raw(d);
    libc::closedir(d.dir)
}

/// `struct retro_vfs_interface` (libretro.h): version 1 entries, then 2 (truncate), then 3.
#[repr(C)]
pub struct Interface {
    get_path: unsafe extern "C" fn(*mut File) -> *const c_char,
    open: unsafe extern "C" fn(*const c_char, c_uint, c_uint) -> *mut File,
    close: unsafe extern "C" fn(*mut File) -> c_int,
    size: unsafe extern "C" fn(*mut File) -> i64,
    tell: unsafe extern "C" fn(*mut File) -> i64,
    seek: unsafe extern "C" fn(*mut File, i64, c_int) -> i64,
    read: unsafe extern "C" fn(*mut File, *mut c_void, u64) -> i64,
    write: unsafe extern "C" fn(*mut File, *const c_void, u64) -> i64,
    flush: unsafe extern "C" fn(*mut File) -> c_int,
    remove: unsafe extern "C" fn(*const c_char) -> c_int,
    rename: unsafe extern "C" fn(*const c_char, *const c_char) -> c_int,
    truncate: unsafe extern "C" fn(*mut File, i64) -> i64,
    stat: unsafe extern "C" fn(*const c_char, *mut i32) -> c_int,
    mkdir: unsafe extern "C" fn(*const c_char) -> c_int,
    opendir: unsafe extern "C" fn(*const c_char, bool) -> *mut Dir,
    readdir: unsafe extern "C" fn(*mut Dir) -> bool,
    dirent_get_name: unsafe extern "C" fn(*mut Dir) -> *const c_char,
    dirent_is_dir: unsafe extern "C" fn(*mut Dir) -> bool,
    closedir: unsafe extern "C" fn(*mut Dir) -> c_int,
}

pub static INTERFACE: Interface = Interface {
    get_path,
    open,
    close,
    size,
    tell,
    seek,
    read,
    write,
    flush,
    remove,
    rename,
    truncate,
    stat,
    mkdir,
    opendir,
    readdir,
    dirent_get_name,
    dirent_is_dir,
    closedir,
};

/// The version of the interface this implements.
pub const VERSION: u32 = 3;

/// `struct retro_vfs_interface_info`, the argument of GET_VFS_INTERFACE.
#[repr(C)]
pub struct InterfaceInfo {
    pub required_interface_version: u32,
    pub iface: *const Interface,
}

pub use psp::{cheat_refusals, cheats_redirected, forget_private_cheats, guard_ppsspp, player_keeps_cheats, private_cheats, redirect_cheats};

/// PPSSPP keeps its cheats in `<save dir>/PSP/Cheats/<game id>.ini`, the file a player may have filled by hand, and
/// `retro_cheat_reset` / `retro_cheat_set` empty and rewrite it. Two rules, for PPSSPP cores only:
///
/// * A file found in the player's cheat folder is read and never changed, whichever name leads to it: links, `..`, a
///   second name of the same file (hard link), a link in that folder to a file elsewhere, also one that appears after the
///   file was opened.
/// * Once codes are to be handed over (`redirect_cheats`) everything for that folder goes to a private one in the temporary
///   directory, reached through its open descriptor only, until the process ends.
mod psp {
    use super::{c_int, c_uint, CStr, CString, File, READ, UPDATE_EXISTING, WRITE};
    use std::collections::VecDeque;
    use std::ffi::OsStr;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::Mutex;

    /// Every other core goes past the lock.
    static ON: AtomicBool = AtomicBool::new(false);
    /// Opening a file and switching the redirect on exclude each other: the core reads its cheats on a thread of its own.
    static GUARD: Mutex<Option<Guard>> = Mutex::new(None);
    /// Accesses to a cheat path that were refused.
    static REFUSED: AtomicU64 = AtomicU64::new(0);
    /// Files open for writing in the player's own cheat folder.
    static PLAYER_WRITERS: AtomicUsize = AtomicUsize::new(0);
    /// Refusals written to the log; a core may repeat one every frame.
    static LOGGED: AtomicUsize = AtomicUsize::new(0);

    const NAME_MAX: usize = 255;
    /// Links on the way to one file, as many as the system follows.
    const MOST_LINKS: usize = 40;

    pub struct Guard {
        /// The save folder as the core was given it.
        root: PathBuf,
        private: Option<Private>,
    }

    struct Private {
        dir: OwnedFd,
        path: PathBuf,
    }

    /// Where a path of the core's leads, by its name alone.
    #[derive(Debug, PartialEq, Eq)]
    enum Place {
        Outside,
        Folder,
        /// Exactly one component that stays in the folder; made only by `Guard::place`.
        Entry(CString),
        /// In the cheat folder and out of it again, below it, or too long.
        Refused,
    }

    enum Denied {
        /// It leads into the player's cheat folder, or that can't be ruled out.
        Cheats,
        /// `..` in the path of something to be changed.
        Unclear,
        /// The folder isn't there.
        Missing,
    }

    /// PPSSPP starts with this save folder; None: another core does, and nothing here applies.
    pub fn guard_ppsspp(root: Option<&Path>) {
        let mut guard = GUARD.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = guard.as_ref().and_then(|g| g.private.as_ref()) {
            old.empty();
        }
        *guard = root.map(|r| Guard { root: r.to_path_buf(), private: None });
        ON.store(guard.is_some(), Ordering::SeqCst);
    }

    pub(super) fn guarded<R>(f: impl FnOnce(&mut Guard) -> R) -> Option<R> {
        if !ON.load(Ordering::SeqCst) {
            return None;
        }
        GUARD.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(f)
    }

    /// From now on the core's cheat folder is an empty private one. False: it isn't, because there is no such folder or the
    /// core still has a file of the player's open for writing.
    pub fn redirect_cheats() -> bool {
        guarded(|g| {
            if g.private.is_some() {
                return true;
            }
            if PLAYER_WRITERS.load(Ordering::SeqCst) != 0 {
                eprintln!("cheats: the core is still writing its cheat file; no codes in this game");
                return false;
            }
            match Private::new() {
                Ok(p) => {
                    g.private = Some(p);
                    true
                }
                Err(e) => {
                    eprintln!("cheats: no private folder: {e}");
                    false
                }
            }
        })
        .unwrap_or(false)
    }

    pub fn cheats_redirected() -> bool {
        guarded(|g| g.private.is_some()).unwrap_or(false)
    }

    /// How many accesses to cheat paths were refused so far.
    pub fn cheat_refusals() -> u64 {
        REFUSED.load(Ordering::SeqCst)
    }

    /// What the core has written into the private folder; None without one.
    pub fn private_cheats() -> Option<Vec<Vec<u8>>> {
        guarded(|g| g.private.as_ref().map(Private::files)).flatten()
    }

    /// Whether the player has cheat files of their own, which rest while the redirect is on.
    pub fn player_keeps_cheats() -> bool {
        guarded(|g| g.cheats())
            .and_then(|dir| std::fs::read_dir(dir).ok())
            .is_some_and(|d| d.flatten().any(|e| Path::new(&e.file_name()).extension().is_some_and(|x| x.eq_ignore_ascii_case("ini"))))
    }

    /// The game has ended: the private folder's files go. The redirect stays, so a thread of the core that is left finds nothing.
    pub fn forget_private_cheats() {
        guarded(|g| {
            if let Some(p) = &g.private {
                p.empty();
            }
        });
    }

    fn refuse(cheats: bool, what: &str, path: &CStr) {
        if cheats {
            REFUSED.fetch_add(1, Ordering::SeqCst);
        }
        if LOGGED.fetch_add(1, Ordering::Relaxed) < 20 {
            eprintln!("[vfs] refused or failed: {what} {path:?}");
        }
    }

    fn owned(fd: c_int) -> io::Result<OwnedFd> {
        // SAFETY: a new descriptor from the call before, owned by nobody else.
        if fd < 0 { Err(io::Error::last_os_error()) } else { Ok(unsafe { OwnedFd::from_raw_fd(fd) }) }
    }

    fn open_at(dir: &OwnedFd, name: &CStr, flags: c_int, mode: c_uint) -> io::Result<OwnedFd> {
        // SAFETY: a live descriptor and a C string.
        owned(unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags | libc::O_CLOEXEC, mode) })
    }

    fn stat_fd(fd: &OwnedFd) -> io::Result<libc::stat> {
        // SAFETY: fstat fills the struct it is given.
        unsafe {
            let mut st: libc::stat = std::mem::zeroed();
            if libc::fstat(fd.as_raw_fd(), &mut st) == 0 { Ok(st) } else { Err(io::Error::last_os_error()) }
        }
    }

    /// The entry itself, never what a link points to.
    fn stat_at(dir: &OwnedFd, name: &CStr) -> io::Result<libc::stat> {
        // SAFETY: fstatat fills the struct it is given.
        unsafe {
            let mut st: libc::stat = std::mem::zeroed();
            if libc::fstatat(dir.as_raw_fd(), name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) == 0 { Ok(st) } else { Err(io::Error::last_os_error()) }
        }
    }

    fn read_link(dir: &OwnedFd, name: &CStr) -> io::Result<Vec<u8>> {
        let mut to = vec![0; libc::PATH_MAX as usize];
        // SAFETY: at most the buffer's length is written.
        let n = unsafe { libc::readlinkat(dir.as_raw_fd(), name.as_ptr(), to.as_mut_ptr().cast(), to.len()) };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        to.truncate(n as usize);
        Ok(to)
    }

    fn open_dir(path: &CStr) -> Result<OwnedFd, Denied> {
        // SAFETY: a C string.
        owned(unsafe { libc::open(path.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) }).map_err(|_| Denied::Missing)
    }

    /// Follows `names` from `dir` one at a time, links too, to the open folder and the name they end at. `last`: also through a
    /// link that stands at the end. `pass` is told every link and folder on the way and may stop there.
    fn follow(mut dir: OwnedFd, mut names: VecDeque<Vec<u8>>, last: bool, mut pass: impl FnMut((u64, u64)) -> Result<(), Denied>) -> Result<(OwnedFd, CString), Denied> {
        let mut links = 0;
        while let Some(name) = names.pop_front() {
            let name = CString::new(name).map_err(|_| Denied::Missing)?;
            let at_end = names.is_empty();
            let there = stat_at(&dir, &name).ok();
            let kind = if name.as_bytes() == b".." { libc::S_IFDIR } else { there.map_or(0, |st| st.st_mode & libc::S_IFMT) };
            if kind == libc::S_IFLNK && (last || !at_end) {
                links += 1;
                if links > MOST_LINKS {
                    return Err(Denied::Unclear);
                }
                if let Some(link) = &there {
                    pass(id(link))?;
                }
                let to = read_link(&dir, &name).map_err(|_| Denied::Unclear)?;
                if to.starts_with(b"/") {
                    dir = open_dir(c"/")?;
                }
                for part in parts(&to).into_iter().rev() {
                    names.push_front(part.to_vec());
                }
                continue;
            }
            if at_end {
                return if name.as_bytes() == b".." { Err(Denied::Missing) } else { Ok((dir, name)) };
            }
            // `kind` 0: it isn't there, or may be walked through and not be looked at.
            let follow = if kind == 0 { 0 } else { libc::O_NOFOLLOW };
            dir = open_at(&dir, &name, libc::O_PATH | libc::O_DIRECTORY | follow, 0).map_err(|_| Denied::Missing)?;
            if let Ok(st) = stat_fd(&dir) {
                pass(id(&st))?;
            }
        }
        Err(Denied::Missing)
    }

    /// Whether a link in the player's cheat folder leads to this file: then it is one of the player's cheat files under the
    /// name it has elsewhere. The same for a link or a folder on the way there: without it the cheat file leads nowhere, and what
    /// it led to is no longer known as one. A folder that can't be read to its end may hold such a link.
    fn linked_from(cheats: &Path, file: io::Result<libc::stat>) -> bool {
        let Ok(file) = file.map(|st| id(&st)) else { return true };
        let entries = match std::fs::read_dir(cheats) {
            Ok(entries) => entries,
            Err(e) => return !matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory),
        };
        for e in entries {
            let Ok(e) = e else { return true };
            if !e.file_type().map_or(true, |t| t.is_symlink()) {
                continue;
            }
            let Some(start) = CString::new(cheats.as_os_str().as_bytes()).ok().and_then(|c| open_dir(&c).ok()) else { return true };
            let mut on_the_way = id_of(&e.path()) == Some(file);
            let _ = follow(start, VecDeque::from([e.file_name().into_vec()]), true, |at| {
                on_the_way |= at == file;
                Ok(())
            });
            if on_the_way {
                return true;
            }
        }
        false
    }

    fn id(st: &libc::stat) -> (u64, u64) {
        #[allow(clippy::unnecessary_cast)]
        (st.st_dev as u64, st.st_ino as u64)
    }

    fn id_of(path: &Path) -> Option<(u64, u64)> {
        std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
    }

    /// A plain file with no second name: what is written to it changes nothing else.
    fn only_name(fd: &OwnedFd) -> bool {
        stat_fd(fd).is_ok_and(|st| st.st_mode & libc::S_IFMT == libc::S_IFREG && st.st_nlink <= 1)
    }

    /// The path's components without empty ones and `.` (the save folder is handed over with a final `/.`).
    fn parts(path: &[u8]) -> Vec<&[u8]> {
        path.split(|b| *b == b'/').filter(|c| !c.is_empty() && *c != b".").collect()
    }

    fn without_dots<'a>(parts: &[&'a [u8]]) -> Vec<&'a [u8]> {
        let mut out: Vec<&[u8]> = Vec::new();
        for p in parts {
            if *p == b".." { out.pop(); } else { out.push(p); }
        }
        out
    }

    /// What follows `<root>/PSP/Cheats` in `path`.
    fn in_cheats<'p, 'a>(root: &[&'a [u8]], path: &'p [&'a [u8]]) -> Option<&'p [&'a [u8]]> {
        match path.strip_prefix(root)? {
            [psp, cheats, rest @ ..] if psp.eq_ignore_ascii_case(b"PSP") && cheats.eq_ignore_ascii_case(b"Cheats") => Some(rest),
            _ => None,
        }
    }

    fn access(mode: c_uint) -> c_int {
        libc::O_NOFOLLOW | libc::O_NONBLOCK | if mode & READ != 0 { libc::O_RDWR } else { libc::O_WRONLY }
    }

    fn raw(f: File) -> *mut File {
        Box::into_raw(Box::new(f))
    }

    impl Private {
        fn new() -> io::Result<Private> {
            let mut template = std::env::temp_dir().join("pocket-core-cheats-XXXXXX").into_os_string().into_vec();
            template.push(0);
            // SAFETY: a writable, terminated template, as mkdtemp wants it; the folder is 0700.
            if unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) }.is_null() {
                return Err(io::Error::last_os_error());
            }
            template.pop();
            let path = PathBuf::from(std::ffi::OsString::from_vec(template));
            let name = CString::new(path.as_os_str().as_bytes())?;
            // SAFETY: a C string.
            let dir = owned(unsafe { libc::open(name.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) })?;
            Ok(Private { dir, path })
        }

        fn names(&self) -> Vec<CString> {
            let mut out = Vec::new();
            // SAFETY: the stream owns the new descriptor and is closed here; `d_name` is terminated.
            unsafe {
                let d = self.opendir();
                if d.is_null() {
                    return out;
                }
                loop {
                    let e = libc::readdir(d);
                    if e.is_null() {
                        break;
                    }
                    let name = CStr::from_ptr((*e).d_name.as_ptr());
                    if !matches!(name.to_bytes(), b"." | b"..") {
                        out.push(name.to_owned());
                    }
                }
                libc::closedir(d);
            }
            out
        }

        fn opendir(&self) -> *mut libc::DIR {
            let Ok(fd) = open_at(&self.dir, c".", libc::O_RDONLY | libc::O_DIRECTORY, 0) else { return std::ptr::null_mut() };
            // SAFETY: fdopendir takes the descriptor over when it succeeds.
            unsafe {
                let d = libc::fdopendir(fd.as_raw_fd());
                if !d.is_null() {
                    std::mem::forget(fd);
                }
                d
            }
        }

        fn files(&self) -> Vec<Vec<u8>> {
            use std::io::Read;
            let read = |name: &CString| {
                let fd = open_at(&self.dir, name, libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK, 0).ok().filter(only_name)?;
                let mut bytes = Vec::new();
                std::fs::File::from(fd).take(8 << 20).read_to_end(&mut bytes).ok()?;
                Some(bytes)
            };
            self.names().iter().filter_map(read).collect()
        }

        fn empty(&self) {
            for name in self.names() {
                // SAFETY: a name of this folder.
                unsafe { libc::unlinkat(self.dir.as_raw_fd(), name.as_ptr(), 0) };
            }
            let ours = std::fs::symlink_metadata(&self.path).ok().map(|m| (m.dev(), m.ino()));
            if ours.is_some() && ours == stat_fd(&self.dir).ok().map(|st| id(&st)) {
                let _ = std::fs::remove_dir(&self.path);
            }
        }
    }

    impl Guard {
        /// The player's own cheat folder.
        fn cheats(&self) -> PathBuf {
            self.root.join("PSP/Cheats")
        }

        fn place(&self, path: &CStr) -> Place {
            let (root, path) = (parts(self.root.as_os_str().as_bytes()), parts(path.to_bytes()));
            match in_cheats(&root, &path) {
                Some([]) => Place::Folder,
                Some([name]) if *name != b".." && name.len() <= NAME_MAX => CString::new(*name).map_or(Place::Refused, Place::Entry),
                Some(_) => Place::Refused,
                None if in_cheats(&without_dots(&root), &without_dots(&path)).is_some() => Place::Refused,
                None => Place::Outside,
            }
        }

        /// Whether `dir` is the player's cheat folder or below it.
        fn under_cheats(&self, dir: &OwnedFd) -> io::Result<bool> {
            let Some(cheats) = id_of(&self.cheats()) else { return Ok(false) };
            let root = id_of(&self.root);
            let mut at = dir.try_clone()?;
            let mut here = id(&stat_fd(&at)?);
            loop {
                if here == cheats {
                    return Ok(true);
                }
                if Some(here) == root {
                    return Ok(false);
                }
                at = match open_at(&at, c"..", libc::O_PATH | libc::O_DIRECTORY, 0) {
                    Ok(up) => up,
                    // Closed to this process, as the cheat folder looked up above is not.
                    Err(e) if matches!(e.raw_os_error(), Some(libc::EACCES | libc::EPERM)) => return Ok(false),
                    Err(e) => return Err(e),
                };
                let up = id(&stat_fd(&at)?);
                if up == here {
                    return Ok(false);
                }
                here = up;
            }
        }

        /// Follows `path` one name at a time, links too, to the open folder and the name it ends at. `last`: also through a link
        /// that stands at its end. A way through the player's cheat folder is refused wherever it leads: a link in there is
        /// one of its files, also when the bytes lie elsewhere.
        fn walk(&self, path: &[u8], last: bool) -> Result<(OwnedFd, CString), Denied> {
            let cheats = id_of(&self.cheats());
            let root = self.root.as_os_str().as_bytes();
            let mut names: VecDeque<Vec<u8>> = parts(path).into_iter().map(<[u8]>::to_vec).collect();
            // The way to the save folder is the system's: some of it can't be looked at from here on Android.
            let dir = if path.starts_with(b"/") == root.starts_with(b"/") && parts(path).starts_with(&parts(root)) {
                names.drain(..parts(root).len());
                open_dir(&CString::new(root).map_err(|_| Denied::Missing)?)?
            } else {
                open_dir(if path.starts_with(b"/") { c"/" } else { c"." })?
            };
            follow(dir, names, last, |at| if Some(at) == cheats { Err(Denied::Cheats) } else { Ok(()) })
        }

        /// The open folder and the name of something outside that is to be changed. `target`: of what a final link points to.
        fn outside(&self, path: &CStr, target: bool) -> Result<(OwnedFd, CString), Denied> {
            if path.to_bytes().split(|b| *b == b'/').any(|c| c == b"..") {
                return Err(Denied::Unclear);
            }
            let (dir, name) = self.walk(path.to_bytes(), target)?;
            if self.under_cheats(&dir).unwrap_or(true) {
                return Err(Denied::Cheats);
            }
            Ok((dir, name))
        }

        fn change(&self, what: &str, path: &CStr, target: bool) -> Option<(OwnedFd, CString)> {
            match self.outside(path, target) {
                Ok(found) => Some(found),
                Err(Denied::Missing) => None,
                Err(why) => {
                    refuse(matches!(why, Denied::Cheats), what, path);
                    None
                }
            }
        }

        /// A folder on the way to the player's cheats, or a file one of them links to: moving it would take them away.
        fn holds_cheats(&self, dir: &OwnedFd, name: &CStr) -> bool {
            let Ok(st) = stat_at(dir, name) else { return false };
            let psp = self.root.join("PSP");
            let link = std::fs::symlink_metadata(&psp).ok().map(|m| (m.dev(), m.ino()));
            [link, id_of(&psp), id_of(&self.cheats()), id_of(&self.root)].contains(&Some(id(&st))) || linked_from(&self.cheats(), Ok(st))
        }

        /// None: a file outside that is only read, opened as ever.
        pub(super) unsafe fn open(&mut self, path: &CStr, mode: c_uint) -> Option<*mut File> {
            let null = std::ptr::null_mut();
            let writes = mode & WRITE != 0;
            let update = mode & UPDATE_EXISTING != 0;
            let create = if update { 0 } else { libc::O_CREAT };
            let (fd, cheats) = match (self.place(path), &self.private) {
                (Place::Refused | Place::Folder, _) => {
                    refuse(true, "open", path);
                    return Some(null);
                }
                (Place::Entry(name), Some(private)) => {
                    let flags = if writes { access(mode) | create } else { libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK };
                    match open_at(&private.dir, &name, flags, 0o600) {
                        Ok(fd) if writes => (fd, true),
                        Ok(fd) if only_name(&fd) => return Some(super::streamed(std::os::fd::IntoRawFd::into_raw_fd(fd), c"rb", path, false)),
                        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => return Some(null),
                        _ => {
                            refuse(true, "open", path);
                            return Some(null);
                        }
                    }
                }
                (Place::Entry(_) | Place::Outside, _) if !writes => return None,
                (Place::Entry(_), None) => {
                    // The player's own folder: only a file that isn't there yet, and only onto its end.
                    let flags = access(mode) | libc::O_CREAT | libc::O_EXCL | libc::O_APPEND | libc::O_CLOEXEC;
                    let Some(fd) = (!update).then(|| owned(libc::open(path.as_ptr(), flags, 0o644 as c_uint)).ok()).flatten() else {
                        refuse(true, "change", path);
                        return Some(null);
                    };
                    PLAYER_WRITERS.fetch_add(1, Ordering::SeqCst);
                    return Some(raw(File { stream: null.cast(), path: path.to_owned(), writable: true, own: Some(Written::new(fd, mode, true, true, self.cheats())) }));
                }
                (Place::Outside, _) => {
                    let Some((dir, name)) = self.change("write", path, true) else { return Some(null) };
                    match open_at(&dir, &name, access(mode) | create, 0o644) {
                        Ok(fd) => (fd, false),
                        Err(_) => return Some(null),
                    }
                }
            };
            // Asked before it is cut short: O_TRUNC would have emptied the other name's file already.
            if !only_name(&fd) {
                refuse(cheats, "write-second-name", path);
                return Some(null);
            }
            if linked_from(&self.cheats(), stat_fd(&fd)) {
                refuse(true, "write-linked-from-cheats", path);
                return Some(null);
            }
            if !update && libc::ftruncate(fd.as_raw_fd(), 0) != 0 {
                refuse(cheats, "empty", path);
                return Some(null);
            }
            Some(raw(File { stream: null.cast(), path: path.to_owned(), writable: true, own: Some(Written::new(fd, mode, cheats, false, self.cheats())) }))
        }

        /// None: asked of the real path.
        pub(super) unsafe fn stat(&mut self, path: &CStr) -> Option<Option<libc::stat>> {
            match (self.place(path), &self.private) {
                (Place::Refused, _) => {
                    refuse(true, "stat", path);
                    Some(None)
                }
                (Place::Folder, Some(p)) => Some(stat_fd(&p.dir).ok()),
                (Place::Entry(name), Some(p)) => Some(match stat_at(&p.dir, &name) {
                    Ok(st) if st.st_mode & libc::S_IFMT == libc::S_IFREG => Some(st),
                    Ok(_) => {
                        refuse(true, "stat", path);
                        None
                    }
                    Err(_) => None,
                }),
                _ => None,
            }
        }

        /// None: made as ever.
        pub(super) unsafe fn mkdir(&mut self, path: &CStr) -> Option<c_int> {
            match (self.place(path), &self.private) {
                (Place::Folder, Some(_)) => Some(-2),
                (Place::Folder, None) => None,
                (Place::Entry(_) | Place::Refused, _) => {
                    refuse(true, "make", path);
                    Some(-1)
                }
                (Place::Outside, _) => {
                    if Path::new(OsStr::from_bytes(path.to_bytes())).is_dir() {
                        return Some(-2);
                    }
                    let Some((dir, name)) = self.change("make", path, false) else { return Some(-1) };
                    Some(if libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o755) == 0 {
                        0
                    } else if io::Error::last_os_error().raw_os_error() == Some(libc::EEXIST) {
                        -2
                    } else {
                        -1
                    })
                }
            }
        }

        /// None: opened as ever.
        pub(super) unsafe fn opendir(&mut self, path: &CStr) -> Option<*mut libc::DIR> {
            match (self.place(path), &self.private) {
                (Place::Folder, Some(p)) => Some(p.opendir()),
                (Place::Refused, _) | (Place::Entry(_), Some(_)) => {
                    refuse(true, "list", path);
                    Some(std::ptr::null_mut())
                }
                _ => None,
            }
        }

        pub(super) unsafe fn remove(&mut self, path: &CStr) -> c_int {
            match (self.place(path), &self.private) {
                (Place::Entry(name), Some(p)) => libc::unlinkat(p.dir.as_raw_fd(), name.as_ptr(), 0),
                (Place::Outside, _) => {
                    let Some((dir, name)) = self.change("remove", path, false) else { return -1 };
                    if self.holds_cheats(&dir, &name) {
                        refuse(true, "remove", path);
                        return -1;
                    }
                    libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0)
                }
                _ => {
                    refuse(true, "remove", path);
                    -1
                }
            }
        }

        /// Both ends private or both outside; anything else moves nothing.
        pub(super) unsafe fn rename(&mut self, from: &CStr, to: &CStr) -> c_int {
            match (self.place(from), self.place(to), &self.private) {
                (Place::Entry(from), Place::Entry(to), Some(p)) => libc::renameat(p.dir.as_raw_fd(), from.as_ptr(), p.dir.as_raw_fd(), to.as_ptr()),
                (Place::Outside, Place::Outside, _) => {
                    let Some((from_dir, from_name)) = self.change("rename", from, false) else { return -1 };
                    let Some((to_dir, to_name)) = self.change("rename", to, false) else { return -1 };
                    if self.holds_cheats(&from_dir, &from_name) || self.holds_cheats(&to_dir, &to_name) {
                        refuse(true, "rename", from);
                        return -1;
                    }
                    libc::renameat(from_dir.as_raw_fd(), from_name.as_ptr(), to_dir.as_raw_fd(), to_name.as_ptr())
                }
                _ => {
                    refuse(true, "rename", from);
                    -1
                }
            }
        }
    }

    /// A file PPSSPP writes. Its bytes are collected here and leave through `out` alone, which looks each time whether the
    /// file has got a second name meanwhile; after a refusal what was collected is gone and nothing more is written.
    pub struct Written {
        fd: OwnedFd,
        read: bool,
        /// In a cheat folder: a refusal makes the hand-over of codes unclear.
        cheats: bool,
        /// New in the player's own cheat folder: only grows.
        player: bool,
        /// The player's own cheat folder.
        folder: PathBuf,
        at: u64,
        kept: Vec<u8>,
        kept_at: u64,
        failed: bool,
        refused: bool,
    }

    const KEEP: usize = 64 * 1024;

    impl Written {
        fn new(fd: OwnedFd, mode: c_uint, cheats: bool, player: bool, folder: PathBuf) -> Written {
            Written { fd, read: mode & READ != 0, cheats, player, folder, at: 0, kept: Vec::new(), kept_at: 0, failed: false, refused: false }
        }

        /// The file isn't what the core wanted it to be. In the cheat folder that counts as a refusal: old codes may still be in it.
        fn fail(&mut self, what: &str) {
            self.failed = true;
            if self.cheats {
                refuse(true, what, c"cheat-file");
            }
        }

        fn may_change(&mut self) -> bool {
            if !self.refused && !only_name(&self.fd) {
                self.refused = true;
                refuse(self.cheats, "write", c"second-name");
            }
            if !self.refused && linked_from(&self.folder, stat_fd(&self.fd)) {
                self.refused = true;
                refuse(true, "write", c"linked-from-cheats");
            }
            if self.refused {
                self.kept.clear();
            }
            !self.refused
        }

        fn out(&mut self) -> bool {
            if self.kept.is_empty() {
                return !self.refused;
            }
            if !self.may_change() {
                return false;
            }
            let mut done = 0;
            while done < self.kept.len() {
                let rest = &self.kept[done..];
                // SAFETY: the bytes live through the call; an appending file takes them at its end.
                let n = unsafe {
                    if self.player {
                        libc::write(self.fd.as_raw_fd(), rest.as_ptr().cast(), rest.len())
                    } else {
                        libc::pwrite(self.fd.as_raw_fd(), rest.as_ptr().cast(), rest.len(), (self.kept_at + done as u64) as libc::off_t)
                    }
                };
                match n {
                    n if n > 0 => done += n as usize,
                    n if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => {}
                    _ => {
                        self.fail("write");
                        break;
                    }
                }
            }
            let whole = done == self.kept.len();
            self.kept.clear();
            whole
        }

        pub(super) fn write(&mut self, bytes: &[u8]) -> i64 {
            if self.refused || self.at != self.kept_at + self.kept.len() as u64 && !self.out() {
                return -1;
            }
            if self.kept.is_empty() {
                self.kept_at = self.at;
            }
            self.kept.extend_from_slice(bytes);
            self.at += bytes.len() as u64;
            if self.kept.len() >= KEEP && !self.out() {
                return -1;
            }
            bytes.len() as i64
        }

        pub(super) fn read(&mut self, buf: &mut [u8]) -> i64 {
            if !self.read || !self.out() {
                return -1;
            }
            let mut done = 0;
            while done < buf.len() {
                let rest = &mut buf[done..];
                // SAFETY: at most the rest of the caller's buffer.
                let n = unsafe { libc::pread(self.fd.as_raw_fd(), rest.as_mut_ptr().cast(), rest.len(), self.at as libc::off_t) };
                match n {
                    0 => break,
                    n if n > 0 => {
                        done += n as usize;
                        self.at += n as u64;
                    }
                    _ if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => {}
                    _ if done > 0 => break,
                    _ => return -1,
                }
            }
            done as i64
        }

        pub(super) fn size(&mut self) -> i64 {
            if !self.out() {
                return -1;
            }
            stat_fd(&self.fd).map_or(-1, |st| st.st_size as i64)
        }

        pub(super) fn tell(&self) -> i64 {
            self.at as i64
        }

        pub(super) fn seek(&mut self, offset: i64, whence: c_int) -> i64 {
            let from = match whence {
                0 => 0,
                1 => self.at as i64,
                _ => self.size(),
            };
            match from.checked_add(offset).filter(|to| from >= 0 && *to >= 0) {
                Some(to) if self.out() => {
                    self.at = to as u64;
                    0
                }
                _ => -1,
            }
        }

        pub(super) fn truncate(&mut self, len: i64) -> i64 {
            if self.player {
                refuse(true, "cut", c"cheat-file");
                return -1;
            }
            if len < 0 || !self.out() || !self.may_change() {
                return -1;
            }
            // SAFETY: the file's own descriptor.
            if unsafe { libc::ftruncate(self.fd.as_raw_fd(), len as libc::off_t) } == 0 {
                return 0;
            }
            self.fail("cut");
            -1
        }

        pub(super) fn flush(&mut self) -> c_int {
            if !self.out() {
                return -1;
            }
            // SAFETY: the file's own descriptor.
            if unsafe { libc::fsync(self.fd.as_raw_fd()) } == 0 {
                return 0;
            }
            self.fail("write");
            -1
        }

        pub(super) fn close(&mut self) -> c_int {
            if self.out() && !self.failed && !self.refused { 0 } else { -1 }
        }
    }

    impl Drop for Written {
        fn drop(&mut self) {
            if self.player {
                PLAYER_WRITERS.fetch_sub(1, Ordering::SeqCst);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    #[test]
    fn a_core_can_size_and_rewind_read_only_content_without_flushing_an_output_stream() {
        let dir = TestDir::new("vfs-rom-size");
        for ext in ["md", "bin", "gen", "a26", "sfc", "gba", "chd", "pbp"] {
            let path = dir.join(format!("Game (日本語).{ext}"));
            std::fs::write(&path, b"ROM contents").unwrap();
            let name = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
            unsafe {
                let f = open(name.as_ptr(), READ, 0);
                assert!(!f.is_null());
                assert_eq!(size(f), 12);
                let mut bytes = [0; 12];
                assert_eq!(read(f, bytes.as_mut_ptr().cast(), 3), 3);
                assert_eq!(size(f), 12);
                assert_eq!(tell(f), 3);
                assert_eq!(flush(f), 0);
                assert_eq!(seek(f, 0, 0), 0);
                assert_eq!(read(f, bytes.as_mut_ptr().cast(), 12), 12);
                assert_eq!(&bytes, b"ROM contents");
                assert_eq!(close(f), 0);
            }
        }
    }

    #[test]
    fn core_owned_save_folders_support_cards_and_save_data_with_spaces() {
        let dir = TestDir::new("core-owned-saves");
        for relative in ["PSP/SAVEDATA/TEST00001/DATA.BIN", "dc/vmu_save_A1.bin", "melonDS/firmware.bin", "dolphin-emu/GC/MemoryCardA.USA.raw", "pcsx/card2.mcd"] {
            let path = dir.join("EASYROMS with spaces").join(relative);
            for parent in path.parent().unwrap().ancestors().collect::<Vec<_>>().into_iter().rev() {
                let name = CString::new(parent.as_os_str().as_encoded_bytes()).unwrap();
                unsafe {
                    assert!(matches!(mkdir(name.as_ptr()), 0 | -2));
                    assert_ne!(stat(name.as_ptr(), std::ptr::null_mut()) & STAT_DIR, 0);
                }
            }
            let name = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
            unsafe {
                let f = open(name.as_ptr(), READ | WRITE, 0);
                assert!(!f.is_null(), "{relative}");
                assert_eq!(write(f, b"progress".as_ptr().cast(), 8), 8);
                assert_eq!(flush(f), 0);
                assert_eq!(close(f), 0);
                let f = open(name.as_ptr(), READ | WRITE | UPDATE_EXISTING, 0);
                assert!(!f.is_null());
                let mut data = [0; 8];
                assert_eq!(read(f, data.as_mut_ptr().cast(), 8), 8);
                assert_eq!(&data, b"progress");
                assert_eq!(close(f), 0);
            }
        }
    }

    // PCSX formats a missing second memory card one byte at a time. On the Brick's
    // sync-mounted FAT card every unbuffered write waits for the card; the game
    // never reaches its first frame before the stall guard kills it.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_new_ps1_memory_card_does_not_stall_the_game_with_a_disk_write_per_byte() {
        fn writes() -> u64 {
            std::fs::read_to_string("/proc/thread-self/io").unwrap().lines()
                .find_map(|line| line.strip_prefix("syscw: ")).unwrap().parse().unwrap()
        }
        let dir = TestDir::new("vfs-new-memcard");
        let path = dir.join("pcsx-card2.mcd");
        let name = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        let expected: Vec<u8> = (0..128 * 1024).map(|i| (i % 251) as u8).collect();
        let before = writes();
        unsafe {
            let f = open(name.as_ptr(), WRITE, 0);
            assert!(!f.is_null());
            for byte in &expected {
                assert_eq!(write(f, byte as *const u8 as *const c_void, 1), 1);
            }
            assert_eq!(close(f), 0, "the entire new card reaches disk before the core reopens it");
        }
        let calls = writes() - before;
        assert!(calls < 128, "formatting one memory card made {calls} disk writes; on synchronous FAT the player waits for each one");
        assert_eq!(std::fs::read(path).unwrap(), expected, "the game sees every byte after reopening its card");
    }

    #[test]
    fn a_game_can_flush_reopen_patch_and_shorten_its_saved_card() {
        let dir = TestDir::new("vfs-saved-card");
        let path = dir.join("saved card (玩家's).mcd");
        let name = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        unsafe {
            let f = open(name.as_ptr(), READ | WRITE, 0);
            assert!(!f.is_null());
            assert_eq!(write(f, b"before".as_ptr().cast(), 6), 6);
            assert_eq!(tell(f), 6, "the cursor includes buffered bytes");
            assert_eq!(size(f), 6, "size includes the game's latest changes");
            assert_eq!(seek(f, -3, 1), 0);
            assert_eq!(write(f, b"!!!".as_ptr().cast(), 3), 3);
            assert_eq!(flush(f), 0);
            assert_eq!(std::fs::read(&path).unwrap(), b"bef!!!", "explicit flush makes a complete save visible to another reader");
            assert_eq!(seek(f, 0, 0), 0);
            let mut data = [0u8; 6];
            assert_eq!(read(f, data.as_mut_ptr().cast(), 6), 6);
            assert_eq!(&data, b"bef!!!");
            assert_eq!(seek(f, 0, 2), 0);
            assert_eq!(write(f, b"tail".as_ptr().cast(), 4), 4);
            assert_eq!(truncate(f, 4), 0, "a pending tail must not reappear on close after truncation");
            assert_eq!(close(f), 0);
            let f = open(name.as_ptr(), READ | WRITE | UPDATE_EXISTING, 0);
            assert!(!f.is_null());
            assert_eq!(size(f), 4, "updating an existing save never truncates it on open");
            assert_eq!(read(f, data.as_mut_ptr().cast(), 6), 4);
            assert_eq!(&data[..4], b"bef!");
            assert_eq!(read(f, data.as_mut_ptr().cast(), 6), 0, "EOF remains distinguishable from an I/O error");
            assert_eq!(seek(f, 0, 0), 0, "rewinding after EOF works");
            assert_eq!(read(f, data.as_mut_ptr().cast(), 4), 4);
            assert_eq!(close(f), 0);
        }
    }

    #[test]
    fn flycast_card_names() {
        assert_eq!(standalone_vmu_name("MK-5111750.A1.bin").as_deref(), Some("MK-5111750_vmu_save_A1.bin"));
        assert_eq!(standalone_vmu_name("T-8101N.B2.bin").as_deref(), Some("T-8101N_vmu_save_B2.bin"));
        assert_eq!(standalone_vmu_name("vmu_save_A1.bin"), None, "the shared card isn't a game's");
        assert_eq!(standalone_vmu_name("Sonic Adventure 2.cdi"), None);
        assert_eq!(standalone_vmu_name("dc_nvmem.bin"), None);
    }

    #[test]
    fn links_a_game_card_to_the_standalone_one() {
        let dir = TestDir::new("vmu");
        let (roms, bios) = (dir.join("roms"), dir.join("bios"));
        std::fs::create_dir_all(&roms).unwrap();
        std::fs::create_dir_all(&bios).unwrap();
        share_flycast_vmus(&bios);
        // A card the core made earlier moves to the standalone name; the link points there.
        std::fs::write(roms.join("MK-1.A1.bin"), b"card").unwrap();
        link_flycast_vmu(&roms.join("MK-1.A1.bin"));
        assert_eq!(std::fs::read(bios.join("MK-1_vmu_save_A1.bin")).unwrap(), b"card");
        assert_eq!(std::fs::read(roms.join("MK-1.A1.bin")).unwrap(), b"card", "read through the link");
        // No card yet: a dangling link, created through on the first write.
        link_flycast_vmu(&roms.join("MK-2.A1.bin"));
        std::fs::write(roms.join("MK-2.A1.bin"), b"new").unwrap();
        assert_eq!(std::fs::read(bios.join("MK-2_vmu_save_A1.bin")).unwrap(), b"new");
    }

    #[test]
    fn nodosumi_dc_dir_copies_flash_and_conditionally_boot_without_overwriting() {
        let dir = TestDir::new("nodosumi-dc");
        let dc = dir.join("dc");
        std::fs::create_dir_all(&dc).unwrap();
        std::fs::write(dc.join("dc_flash.bin"), b"flash-flycast").unwrap();
        std::fs::write(dc.join("dc_boot.bin"), b"boot-flycast").unwrap();

        // HLE fast boot (want_boot_rom = false): copies flash.bin, keeps boot.bin absent.
        prepare_nodosumi_dc_dir(&dc, false);
        assert_eq!(std::fs::read(dc.join("flash.bin")).unwrap(), b"flash-flycast");
        assert!(!dc.join("boot.bin").exists(), "must not copy dc_boot.bin when boot screen is off");

        // Console boot screen enabled (want_boot_rom = true): copies boot.bin without touching existing flash.bin.
        std::fs::write(dc.join("flash.bin"), b"flash-nodosumi").unwrap();
        prepare_nodosumi_dc_dir(&dc, true);
        assert_eq!(std::fs::read(dc.join("flash.bin")).unwrap(), b"flash-nodosumi", "never overwrite existing flash.bin");
        assert_eq!(std::fs::read(dc.join("boot.bin")).unwrap(), b"boot-flycast");
    }

    /// The calls a core makes, on Rust paths.
    mod asks {
        use super::*;

        pub fn c(path: &Path) -> CString {
            CString::new(path.as_os_str().as_encoded_bytes()).unwrap()
        }

        pub fn open_file(path: &Path, mode: c_uint) -> Option<*mut File> {
            let f = unsafe { open(c(path).as_ptr(), mode, 0) };
            (!f.is_null()).then_some(f)
        }

        /// Opens, writes, closes: whether every step said yes.
        pub fn put(path: &Path, mode: c_uint, bytes: &[u8]) -> bool {
            let Some(f) = open_file(path, mode) else { return false };
            unsafe {
                let wrote = write(f, bytes.as_ptr().cast(), bytes.len() as u64) == bytes.len() as i64;
                close(f) == 0 && wrote
            }
        }

        pub fn get(path: &Path) -> Option<Vec<u8>> {
            let f = open_file(path, READ)?;
            let mut buf = vec![0; 4096];
            unsafe {
                let n = read(f, buf.as_mut_ptr().cast(), 4096);
                close(f);
                buf.truncate(n.max(0) as usize);
            }
            Some(buf)
        }

        pub fn there(path: &Path) -> bool {
            unsafe { stat(c(path).as_ptr(), std::ptr::null_mut()) != 0 }
        }

        pub fn delete(path: &Path) -> bool {
            unsafe { remove(c(path).as_ptr()) == 0 }
        }

        pub fn move_to(from: &Path, to: &Path) -> bool {
            unsafe { rename(c(from).as_ptr(), c(to).as_ptr()) == 0 }
        }

        pub fn make(path: &Path) -> c_int {
            unsafe { mkdir(c(path).as_ptr()) }
        }

        pub fn lists(path: &Path) -> bool {
            let d = unsafe { opendir(c(path).as_ptr(), true) };
            if d.is_null() {
                return false;
            }
            unsafe { closedir(d) };
            true
        }
    }

    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    const OWN: &[u8] = b"_S ULUS-10000\n_C1 My own code\n_L 0x20000000 0x00000009\n";

    /// PPSSPP's save folder with a cheat file of the player's. Holds the lock: the guard is the process's.
    struct Saves {
        dir: TestDir,
        before: Vec<(PathBuf, u64, Vec<u8>)>,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl Saves {
        fn new(name: &str) -> Saves {
            let lock = crate::libretro::core_test_globals();
            let dir = TestDir::new(name);
            std::fs::create_dir_all(dir.join("PSP/Cheats")).unwrap();
            std::fs::create_dir_all(dir.join("PSP/SAVEDATA/X")).unwrap();
            std::fs::write(dir.join("PSP/Cheats/ULUS10000.ini"), OWN).unwrap();
            guard_ppsspp(Some(&dir));
            let mut s = Saves { dir, before: Vec::new(), _lock: lock };
            s.before = s.cheats();
            s
        }

        /// As the core asks for it: below the save folder with its `/.`.
        fn at(&self, path: &str) -> PathBuf {
            PathBuf::from(format!("{}/./{path}", self.dir.display()))
        }

        fn ini(&self) -> PathBuf {
            self.at("PSP/Cheats/ULUS10000.ini")
        }

        fn cheats(&self) -> Vec<(PathBuf, u64, Vec<u8>)> {
            let mut all: Vec<_> = std::fs::read_dir(self.dir.join("PSP/Cheats")).unwrap().flatten()
                .map(|e| (e.path(), e.metadata().unwrap().ino(), std::fs::read(e.path()).unwrap())).collect();
            all.sort();
            all
        }

        fn untouched(&self, after: &str) {
            assert_eq!(self.cheats(), self.before, "after {after}");
        }
    }

    impl Drop for Saves {
        fn drop(&mut self) {
            guard_ppsspp(None);
        }
    }

    const MODES: [c_uint; 4] = [WRITE, READ | WRITE, WRITE | UPDATE_EXISTING, READ | WRITE | UPDATE_EXISTING];

    #[test]
    fn a_psp_core_never_changes_a_cheat_file_it_found() {
        for redirected in [false, true] {
            let s = Saves::new("psp-foreign-cheats");
            let (ini, save) = (s.dir.join("PSP/Cheats/ULUS10000.ini"), s.dir.join("PSP/SAVEDATA/X"));
            std::os::unix::fs::symlink(&ini, save.join("LINK.BIN")).unwrap();
            std::fs::hard_link(&ini, save.join("SECOND.BIN")).unwrap();
            std::os::unix::fs::symlink(s.dir.join("PSP/Cheats"), save.join("FOLDER")).unwrap();
            if redirected {
                assert!(redirect_cheats());
            }
            for mode in MODES {
                if !redirected {
                    assert!(!asks::put(&s.ini(), mode, b"new"), "mode {mode}");
                }
                for alias in ["PSP/SAVEDATA/X/LINK.BIN", "PSP/SAVEDATA/X/SECOND.BIN", "PSP/SAVEDATA/X/FOLDER/ULUS10000.ini", "PSP/SAVEDATA/X/FOLDER/NEW.ini", "PSP/SAVEDATA/../Cheats/ULUS10000.ini"] {
                    assert!(!asks::put(&s.at(alias), mode, b"new"), "{alias} mode {mode}");
                    s.untouched(alias);
                }
            }
            let other = s.at("PSP/SAVEDATA/X/OTHER.BIN");
            std::fs::write(&other, b"other").unwrap();
            for (from, to) in [(s.ini(), s.at("PSP/SAVEDATA/X/STOLEN")), (other.clone(), s.ini()), (other.clone(), s.at("PSP/SAVEDATA/X/FOLDER/ULUS10000.ini")), (s.at("PSP"), s.at("PSQ")), (s.at("PSP/Cheats"), s.at("PSP/Gone"))] {
                assert!(!asks::move_to(&from, &to), "{from:?} -> {to:?}");
                s.untouched("rename");
            }
            assert!(!asks::delete(&s.at("PSP/SAVEDATA/X/FOLDER/ULUS10000.ini")));
            if !redirected {
                assert!(!asks::delete(&s.ini()));
                assert_eq!(asks::get(&s.ini()).unwrap(), OWN, "it is read as ever");
            }
            s.untouched("everything");
            // Beside it a save is written, cut and moved as with any other core.
            let data = s.at("PSP/SAVEDATA/X/DATA.BIN");
            assert!(asks::put(&data, WRITE, b"longer than before") && asks::put(&data, WRITE, b"progress"));
            assert_eq!(asks::get(&data).unwrap(), b"progress");
            assert!(asks::put(&data, READ | WRITE | UPDATE_EXISTING, b"PRO"));
            assert_eq!(asks::get(&data).unwrap(), b"PROgress");
            assert!(asks::move_to(&data, &s.at("PSP/SAVEDATA/X/MOVED.BIN")) && asks::delete(&s.at("PSP/SAVEDATA/X/MOVED.BIN")));
            assert_eq!(asks::get(&s.at("PSP/SAVEDATA/X/SECOND.BIN")).unwrap(), OWN, "a file with two names is still read");
            assert_eq!((asks::make(&s.at("PSP/SAVEDATA/Y")), asks::make(&s.at("PSP/SAVEDATA/Y"))), (0, -2));
        }
    }

    /// A cheat file may itself be a link: then the player's bytes lie elsewhere, with one name only, and are kept all the same.
    #[test]
    fn a_psp_cheat_file_that_is_a_link_is_kept_where_its_bytes_are() {
        use std::os::unix::fs::symlink;
        for redirected in [false, true] {
            let s = Saves::new("psp-linked-cheats");
            let (cheats, save, own) = (s.dir.join("PSP/Cheats"), s.dir.join("PSP/SAVEDATA/X"), s.dir.join("elsewhere"));
            std::fs::create_dir(&own).unwrap();
            std::fs::write(own.join("mine.ini"), OWN).unwrap();
            symlink(own.join("mine.ini"), cheats.join("ULES00003.ini")).unwrap();
            symlink("ULES00003.ini", cheats.join("ULES00004.ini")).unwrap();
            symlink(&own, cheats.join("folder")).unwrap();
            symlink(own.join("none.ini"), cheats.join("ULES00005.ini")).unwrap();
            // Out of the saves, through the cheat folder, to the file elsewhere; also by a relative link, a folder and two links.
            symlink(cheats.join("ULES00003.ini"), save.join("CHAIN.BIN")).unwrap();
            symlink("../../Cheats/ULES00004.ini", save.join("LONG.BIN")).unwrap();
            symlink("CHAIN.BIN", save.join("TWICE.BIN")).unwrap();
            symlink("../../Cheats/folder", save.join("DIR")).unwrap();
            symlink(cheats.join("ULES00005.ini"), save.join("NONE.BIN")).unwrap();
            symlink(own.join("mine.ini"), save.join("PAST.BIN")).unwrap();
            symlink("LOOP.BIN", save.join("LOOP.BIN")).unwrap();
            if redirected {
                assert!(redirect_cheats());
            }
            for mode in MODES {
                for name in ["CHAIN.BIN", "LONG.BIN", "TWICE.BIN", "DIR/mine.ini", "DIR/new.ini", "NONE.BIN", "PAST.BIN", "LOOP.BIN"] {
                    assert!(!asks::put(&s.at(&format!("PSP/SAVEDATA/X/{name}")), mode, b"new"), "{name} mode {mode}");
                }
                assert!(!asks::put(&own.join("mine.ini"), mode, b"new"), "by its own name, mode {mode}");
            }
            assert!(!asks::delete(&s.at("PSP/SAVEDATA/X/DIR/mine.ini")) && !asks::move_to(&s.at("PSP/SAVEDATA/X/DIR/mine.ini"), &s.at("PSP/SAVEDATA/X/GONE")));
            let other = s.at("PSP/SAVEDATA/X/OTHER.BIN");
            std::fs::write(&other, b"other").unwrap();
            assert!(!asks::delete(&own.join("mine.ini")) && !asks::move_to(&other, &own.join("mine.ini")) && !asks::move_to(&own.join("mine.ini"), &own.join("moved")));
            assert_eq!(std::fs::read(own.join("mine.ini")).unwrap(), OWN);
            assert_eq!(std::fs::read_dir(&own).unwrap().count(), 1, "nothing new beside it");
            assert!(asks::delete(&s.at("PSP/SAVEDATA/X/PAST.BIN")), "a link of the saves goes, not what it leads to");
            // A link of the saves that has nothing to do with cheats is followed as ever, also to a file that isn't there yet.
            symlink("../../../elsewhere/save.bin", save.join("CARD.BIN")).unwrap();
            for bytes in [&b"first"[..], b"second"] {
                assert!(asks::put(&s.at("PSP/SAVEDATA/X/CARD.BIN"), WRITE, bytes));
                assert_eq!(std::fs::read(own.join("save.bin")).unwrap(), bytes);
            }
        }
    }

    /// The cheat file leads to the player's bytes over other links and folders: none of them can be taken away either, or the
    /// bytes would be a file like any other.
    #[test]
    fn what_a_linked_psp_cheat_file_leads_over_stays_too() {
        use std::os::unix::fs::symlink;
        for redirected in [false, true] {
            let s = Saves::new("psp-link-chain");
            let (cheats, save, own) = (s.dir.join("PSP/Cheats"), s.dir.join("PSP/SAVEDATA/X"), s.dir.join("elsewhere"));
            std::fs::create_dir(&own).unwrap();
            for name in ["mine.ini", "yours.ini"] {
                std::fs::write(own.join(name), OWN).unwrap();
            }
            // One over a link in the saves and a second one, one over a link to a folder.
            symlink("../SAVEDATA/X/ALIAS", cheats.join("ULES00003.ini")).unwrap();
            symlink("NEXT", save.join("ALIAS")).unwrap();
            symlink(own.join("mine.ini"), save.join("NEXT")).unwrap();
            symlink(save.join("DIR/yours.ini"), cheats.join("ULES00004.ini")).unwrap();
            symlink(&own, save.join("DIR")).unwrap();
            if redirected {
                assert!(redirect_cheats());
            }
            let other = s.at("PSP/SAVEDATA/X/OTHER.BIN");
            std::fs::write(&other, b"other").unwrap();
            let bytes = || ["ULES00003.ini", "ULES00004.ini"].map(|n| std::fs::read(cheats.join(n)).unwrap_or_default());
            for name in ["PSP/SAVEDATA/X/ALIAS", "PSP/SAVEDATA/X/NEXT", "PSP/SAVEDATA/X/DIR", "elsewhere", "PSP/SAVEDATA/X"] {
                assert!(!asks::delete(&s.at(name)), "{name} removed");
                assert!(!asks::move_to(&s.at(name), &s.at("AWAY")), "{name} moved");
                assert!(!asks::move_to(&other, &s.at(name)), "{name} replaced");
                assert_eq!(bytes(), [OWN, OWN], "{name}");
            }
            for name in ["PSP/SAVEDATA/X/ALIAS", "PSP/SAVEDATA/X/NEXT", "elsewhere/mine.ini", "elsewhere/yours.ini"] {
                assert!(!asks::put(&s.at(name), WRITE, b"new"), "{name}");
            }
            assert_eq!(bytes(), [OWN, OWN]);
            assert!(asks::move_to(&other, &s.at("PSP/SAVEDATA/X/DONE.BIN")) && asks::delete(&s.at("PSP/SAVEDATA/X/DONE.BIN")), "a save beside them moves and goes as ever");
        }
    }

    /// A file that is open when a cheat file becomes a link to it.
    #[test]
    fn an_open_psp_file_that_a_cheat_file_comes_to_link_to_is_not_written_any_more() {
        let s = Saves::new("psp-late-link");
        let data = s.at("PSP/SAVEDATA/X/DATA.BIN");
        std::fs::write(&data, b"found here").unwrap();
        let f = asks::open_file(&data, READ | WRITE | UPDATE_EXISTING).unwrap();
        assert_eq!(unsafe { write(f, b"OVER".as_ptr().cast(), 4) }, 4);
        std::os::unix::fs::symlink(&data, s.dir.join("PSP/Cheats/ULES00001.ini")).unwrap();
        let refused = cheat_refusals();
        unsafe {
            assert_ne!(flush(f), 0);
            assert_eq!((write(f, b"more".as_ptr().cast(), 4), truncate(f, 0)), (-1, -1));
            assert_ne!(close(f), 0);
        }
        assert!(cheat_refusals() > refused);
        assert_eq!(std::fs::read(&data).unwrap(), b"found here");
    }

    /// A cheat file that can't be written or cut counts like a refusal: what is in it isn't what the core was told.
    #[test]
    fn a_psp_cheat_file_that_fails_counts_as_refused() {
        let s = Saves::new("psp-failing");
        assert!(redirect_cheats());
        let step: [fn(*mut File) -> bool; 2] = [
            |f| unsafe { write(f, b"text".as_ptr().cast(), 4) == 4 && close(f) == 0 },
            |f| unsafe {
                let cut = truncate(f, 0) == 0;
                close(f) == 0 && cut
            },
        ];
        for (i, step) in step.into_iter().enumerate() {
            let f = asks::open_file(&s.ini(), WRITE).unwrap();
            // The file's own descriptor, from now on one that takes no writes.
            let (fd, path) = std::fs::read_dir("/proc/self/fd").unwrap().flatten()
                .filter_map(|e| Some((e.file_name().to_str()?.parse::<c_int>().ok()?, std::fs::read_link(e.path()).ok()?)))
                .find(|(_, to)| to.to_string_lossy().contains("pocket-core-cheats-") && to.ends_with("ULUS10000.ini")).unwrap();
            let closed = std::fs::File::open(path).unwrap();
            assert_eq!(unsafe { libc::dup2(std::os::fd::AsRawFd::as_raw_fd(&closed), fd) }, fd);
            let refused = cheat_refusals();
            assert!(!step(f), "step {i}");
            assert!(cheat_refusals() > refused, "step {i}");
        }
        s.untouched("failures");
    }

    /// A second name that comes while the file is open: nothing of what is written later leaves, whichever call would send it.
    #[test]
    fn an_open_psp_file_that_gets_a_second_name_is_not_written_any_more() {
        type Step = (&'static str, fn(*mut File) -> bool);
        let steps: [Step; 5] = [
            ("flush", |f| unsafe { flush(f) == 0 }),
            ("seek", |f| unsafe { seek(f, 0, 0) == 0 }),
            ("size", |f| unsafe { size(f) >= 0 }),
            ("truncate", |f| unsafe { truncate(f, 0) == 0 }),
            ("close", |_| false),
        ];
        for (name, step) in steps {
            let s = Saves::new("psp-second-name");
            let data = s.at("PSP/SAVEDATA/X/DATA.BIN");
            std::fs::write(&data, b"found here").unwrap();
            let f = asks::open_file(&data, READ | WRITE | UPDATE_EXISTING).unwrap();
            assert_eq!(unsafe { write(f, b"OVER".as_ptr().cast(), 4) }, 4, "collected, not on the card yet");
            std::fs::hard_link(&data, s.dir.join("PSP/Cheats/ULES00001.ini")).unwrap();
            assert!(!step(f), "{name}");
            if name != "close" {
                assert_eq!(unsafe { write(f, b"more".as_ptr().cast(), 4) }, -1, "{name}");
            }
            assert_ne!(unsafe { close(f) }, 0, "{name}: the core learns of it");
            assert_eq!(std::fs::read(s.dir.join("PSP/Cheats/ULES00001.ini")).unwrap(), b"found here", "{name}");
        }
    }

    #[test]
    fn a_psp_cheat_file_the_core_made_itself_only_grows_and_holds_the_redirect_off() {
        let s = Saves::new("psp-own-new-file");
        let new = s.at("PSP/Cheats/ULES00002.ini");
        let f = asks::open_file(&new, WRITE).expect("no such file yet: the core may make its own");
        assert!(!redirect_cheats(), "it could still write into the player's folder");
        unsafe {
            assert_eq!(write(f, b"head".as_ptr().cast(), 4), 4);
            assert_eq!(truncate(f, 0), -1);
            assert_eq!(seek(f, 0, 0), 0);
            assert_eq!(write(f, b"tail".as_ptr().cast(), 4), 4);
            assert_eq!(close(f), 0);
        }
        assert_eq!(std::fs::read(&new).unwrap(), b"headtail");
        assert!(!asks::put(&new, WRITE, b"again"), "from now on it is a file that was found");
        assert!(redirect_cheats());
        assert!(!asks::there(&new));
    }

    #[test]
    fn redirected_psp_cheats_stay_in_the_private_folder() {
        let s = Saves::new("psp-redirect");
        assert!(redirect_cheats());
        assert!(!asks::there(&s.ini()), "the core starts with an empty folder");
        assert_eq!(asks::make(&s.at("PSP/Cheats")), -2);
        for name in ["PSP/Cheats/ULUS10000.ini", "psp/CHEATS//./ULUS10000.ini"] {
            assert!(asks::put(&s.at(name), WRITE, name.as_bytes()));
            assert!(asks::there(&s.ini()) && asks::lists(&s.at("PSP/Cheats")));
            assert_eq!(asks::get(&s.ini()).unwrap(), name.as_bytes(), "every spelling is the same file");
        }
        assert!(asks::move_to(&s.ini(), &s.at("PSP/Cheats/B.ini")) && asks::delete(&s.at("PSP/Cheats/B.ini")));
        s.untouched("private changes");

        std::fs::write(s.dir.join("victim"), b"victim").unwrap();
        let whole = |s: &Saves| (s.cheats(), std::fs::read(s.dir.join("victim")).unwrap(), std::fs::read_dir(s.dir.join("PSP/SAVEDATA/X")).unwrap().count(), std::fs::read_dir(&*s.dir).unwrap().count());
        let before = whole(&s);
        let long = "L".repeat(300);
        for id in ["../Cheats/ULUS10000", "../../victim", "../SAVEDATA/X/NEW", "..", "a/b", "/etc/x/y", &long] {
            for tail in ["", ".ini"] {
                let path = s.at(&format!("PSP/Cheats/{id}{tail}"));
                if format!("{id}{tail}") == "...ini" {
                    continue;
                }
                let refused = cheat_refusals();
                assert!(!asks::put(&path, WRITE, b"x") && asks::get(&path).is_none() && !asks::there(&path), "{path:?}");
                assert!(!asks::delete(&path) && !asks::lists(&path) && asks::make(&path) == -1, "{path:?}");
                assert_eq!(cheat_refusals() - refused, 6, "each one counts: {path:?}");
                assert_eq!(whole(&s), before, "{path:?}");
            }
        }
        // Out of the private folder or into it: nothing moves.
        assert!(asks::put(&s.ini(), WRITE, b"private"));
        assert!(!asks::move_to(&s.ini(), &s.at("PSP/SAVEDATA/X/OUT")) && !asks::move_to(&s.at("victim"), &s.ini()));
        assert_eq!(asks::get(&s.ini()).unwrap(), b"private");
        assert_eq!(whole(&s), before);
        let refused = cheat_refusals();
        assert!(asks::put(&s.at("PSP/SAVEDATA/X/DATA.BIN"), WRITE, b"save"));
        assert!(!asks::there(&s.at("PSP/Cheats/none.ini")));
        assert_eq!(cheat_refusals(), refused, "a save and a file that isn't there are no refusals");
    }

    #[test]
    fn other_cores_write_through_links_as_before() {
        let _l = crate::libretro::core_test_globals();
        guard_ppsspp(None);
        let dir = TestDir::new("vfs-other-core-links");
        std::fs::create_dir_all(dir.join("PSP/Cheats")).unwrap();
        std::fs::write(dir.join("PSP/Cheats/a.ini"), b"a").unwrap();
        std::fs::hard_link(dir.join("PSP/Cheats/a.ini"), dir.join("card.bin")).unwrap();
        assert!(!redirect_cheats());
        assert!(asks::put(&dir.join("card.bin"), WRITE, b"card"));
        assert_eq!(std::fs::read(dir.join("PSP/Cheats/a.ini")).unwrap(), b"card");
    }
}
