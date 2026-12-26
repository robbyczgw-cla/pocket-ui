//! Resolve RetroArch profiles for identity and read-only automatic previews.
//! The built-in player stores its battery, clock and state slots privately.
//! A writer checks both battery roles against their last known digests, keeps
//! originals and submits the whole pair to the save journal.

//! **Writes** ([`write_atomic`]): the bytes go to a fresh temporary file beside their place, created exclusively (never
//! an existing file or link), written, synced (a failed sync stops there and the old file stays), renamed over the
//! place and the folder synced. After a power cut the file is the old one or the new one, never half of either.
//!
//! **Battery saves are never lost** ([`Sram`]): a save the player could not read whole (a read error, a size other than
//! the core's memory) is kept as it is for the whole session: the game gets what could be read, nothing is written
//! over the file, and the pause menu says so. Before the first write over an existing save, a copy of it is kept once
//! as `<file>.bak` (never replacing a `.bak` already there); when that copy cannot be made, the save is not written
//! either. After a state went into the core (its battery memory may be older than the file), the file as it was is
//! kept as `<file>.prev` before the first write that follows.
//!
//! States RetroArch 1.17 and later wrote (`RASTATE`, a header and blocks) are read too: their `MEM ` block is the
//! core's state.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::video::Frame;
pub use pocket_ui::fsutil::FlockGuard;

/// How many state slots the pause menu offers.
pub const SLOTS: u8 = 4;

/// The largest battery save or clock file read (the largest real ones are 128 KiB to 1 MiB).
pub const MAX_SAVE_FILE: u64 = 8 << 20;
/// The largest state file read into memory.
pub const MAX_STATE_FILE: u64 = 8 << 20;
/// The largest slot picture file read.
pub const MAX_THUMB_FILE: u64 = 512 << 10;
/// A slot picture is decoded to at most this many pixels a side (256 KiB of pixels at most).
pub const MAX_THUMB_SIDE: usize = 256;

/// Where one game's files go.
#[derive(Clone, Debug)]
pub struct Paths {
    pub saves: PathBuf,
    pub states: PathBuf,
    pub stem: String,
    pub private: Option<Private>,
    /// Whether RetroArch actually appended a core folder to the battery path.
    pub profile_by_core: bool,
}

#[derive(Clone, Debug)]
pub struct Private {
    pub sd: PathBuf,
    pub profile: PathBuf,
    pub data: PathBuf,
    pub rom: PathBuf,
    pub library: String,
    pub auto: PathBuf,
}

impl Paths {
    /// The system's convention: `root` is the profile folder (`Saves/CurrentProfile`), `library` the core's library
    /// name (its folder there).
    pub fn new(root: &Path, library: &str, rom: &Path) -> Paths {
        let folder = sanitize(library, "core");
        Paths { saves: root.join("saves").join(&folder), states: root.join("states").join(&folder), stem: stem_of(rom), profile_by_core: true, private: None }
    }

    /// Where RetroArch on this card keeps `rom`'s files with the core `library`: its `retroarch.cfg` and overrides
    /// ([`RaSaveCfg`]), else the system's convention. Also what was found, for the log.
    #[cfg(test)]
    pub fn for_game(sd: &Path, library: &str, rom: &Path) -> (Paths, String) {
        Self::configured(sd, library, rom, RaSaveCfg::read(sd, library, rom))
    }

    pub fn configured(sd: &Path, library: &str, rom: &Path, cfg: RaSaveCfg) -> (Paths, String) {
        let conv = Paths::new(&crate::knows::saves_root(sd), library, rom);
        let content = rom.parent().map(Path::to_path_buf).unwrap_or_default();
        let content_name = content.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let folder = sanitize(library, "core");
        let pick = |dir: &Option<RaDir>, conv_base: PathBuf, sort: Option<bool>, by_content: Option<bool>, in_content: Option<bool>| {
            let base = match dir {
                _ if in_content == Some(true) => return (content.clone(), false),
                Some(RaDir::Path(p)) => p.clone(),
                // `savefile_directory = "default"` (or empty): RetroArch keeps the files beside the game.
                Some(RaDir::Default) => return (content.clone(), false),
                None => conv_base,
            };
            let mut d = base;
            if by_content == Some(true) && !content_name.is_empty() {
                d = d.join(sanitize(&content_name, "content"));
            }
            if sort.unwrap_or(true) {
                d = d.join(&folder);
            }
            (d, sort.unwrap_or(true))
        };
        let root = crate::knows::saves_root(sd);
        let (saves, profile_by_core) = pick(&cfg.savefile_directory, root.join("saves"), cfg.sort_savefiles, cfg.sort_savefiles_by_content, cfg.savefiles_in_content_dir);
        let (states, _) = pick(&cfg.savestate_directory, root.join("states"), cfg.sort_savestates, cfg.sort_savestates_by_content, cfg.savestates_in_content_dir);
        let note = if cfg.files.is_empty() {
            "no retroarch.cfg: the system's save folders".to_string()
        } else {
            format!("save folders from {}", cfg.files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", "))
        };
        (Paths { saves, states, stem: conv.stem, profile_by_core, private: None }, note)
    }

    pub fn srm(&self) -> PathBuf {
        self.saves.join(format!("{}.srm", self.stem))
    }

    pub fn rtc(&self) -> PathBuf {
        self.saves.join(format!("{}.rtc", self.stem))
    }

    /// Slot `n` (1 to 4) as RetroArch names it.
    pub fn slot(&self, n: u8) -> PathBuf {
        self.states.join(format!("{}.state{n}", self.stem))
    }

    pub fn thumb(&self, n: u8) -> PathBuf {
        self.states.join(format!("{}.state{n}.png", self.stem))
    }

    /// RetroArch's own resume point. Read by RetroArch only: the player never writes, loads or removes it (its own
    /// resume point is `core_rewind::AutoResumeStore`, bound to this game and this core build).
    pub fn auto(&self) -> PathBuf {
        self.private.as_ref().map(|p| p.auto.clone()).unwrap_or_else(|| self.states.join(format!("{}.state.auto", self.stem)))
    }
}

/// The game's file name without its extension, never empty, `.` or `..`.
fn stem_of(rom: &Path) -> String {
    let s = rom.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    sanitize(&s, "game")
}

/// A name as one folder or file name: what RetroArch uses, without the characters a card's FAT cannot hold, and never
/// empty, `.` or `..` (`fallback` then).
pub fn sanitize(name: &str, fallback: &str) -> String {
    let s: String = name.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0') { '_' } else { c }).collect();
    let t = s.trim();
    if t.is_empty() || t == "." || t == ".." {
        fallback.into()
    } else {
        s
    }
}

/// A folder setting of RetroArch's: a path, or "default" (beside the game).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RaDir {
    Path(PathBuf),
    Default,
}

/// The save settings of RetroArch's `retroarch.cfg` on the card, with its core (`config/<core>/<core>.cfg`), content
/// folder (`config/<core>/<folder>.cfg`) and game (`config/<core>/<game>.cfg`) overrides on top, as RetroArch applies
/// them. Unset: the system's convention.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RaSaveCfg {
    pub savefile_directory: Option<RaDir>,
    pub savestate_directory: Option<RaDir>,
    pub sort_savefiles: Option<bool>,
    pub sort_savestates: Option<bool>,
    pub sort_savefiles_by_content: Option<bool>,
    pub sort_savestates_by_content: Option<bool>,
    pub savefiles_in_content_dir: Option<bool>,
    pub savestates_in_content_dir: Option<bool>,
    /// The files read.
    pub files: Vec<PathBuf>,
    pub invalid: bool,
}

impl RaSaveCfg {
    pub fn read(sd: &Path, library: &str, rom: &Path) -> RaSaveCfg {
        let ra = sd.join("RetroArch/.retroarch");
        let dir = ra.join("config").join(library);
        let content = rom.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let stem = rom.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let mut cfg = RaSaveCfg::default();
        let mut files = vec![ra.join("retroarch.cfg")];
        if !library.is_empty() && !library.contains('/') {
            files.push(dir.join(format!("{library}.cfg")));
            if !content.is_empty() {
                files.push(dir.join(format!("{content}.cfg")));
            }
            if !stem.is_empty() {
                files.push(dir.join(format!("{stem}.cfg")));
            }
        }
        for f in files {
            if vacant(&f) {
                continue;
            }
            let Ok(text) = read_bounded(&f, 256 << 10).and_then(|b| String::from_utf8(b).map_err(std::io::Error::other)) else {
                cfg.invalid = true;
                continue;
            };
            cfg.apply(&text, sd);
            cfg.files.push(f);
        }
        cfg
    }

    /// One file's lines (`key = "value"`) over what earlier files set.
    pub fn apply(&mut self, text: &str, sd: &Path) {
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with("#include") {
                self.invalid = true;
            }
            if line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                if line.starts_with("savefile") || line.starts_with("savestate") || line.starts_with("sort_save") {
                    self.invalid = true;
                }
                continue;
            };
            let v = v.trim();
            let v = v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(v);
            let flag = || match v {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            };
            if matches!(k.trim(), "savefile_directory" | "savestate_directory") && ra_dir(v, sd).is_none() {
                self.invalid = true;
            }
            if k.trim().starts_with("sort_save") || k.trim().ends_with("_in_content_dir") {
                self.invalid |= flag().is_none();
            }
            match k.trim() {
                "savefile_directory" => self.savefile_directory = ra_dir(v, sd),
                "savestate_directory" => self.savestate_directory = ra_dir(v, sd),
                "sort_savefiles_enable" => self.sort_savefiles = flag().or(self.sort_savefiles),
                "sort_savestates_enable" => self.sort_savestates = flag().or(self.sort_savestates),
                "sort_savefiles_by_content_enable" => self.sort_savefiles_by_content = flag().or(self.sort_savefiles_by_content),
                "sort_savestates_by_content_enable" => self.sort_savestates_by_content = flag().or(self.sort_savestates_by_content),
                "savefiles_in_content_dir" => self.savefiles_in_content_dir = flag().or(self.savefiles_in_content_dir),
                "savestates_in_content_dir" => self.savestates_in_content_dir = flag().or(self.savestates_in_content_dir),
                _ => {}
            }
        }
    }
}

/// A folder value of RetroArch's as a place on this card: an absolute path (`/mnt/SDCARD/…` on the card the player
/// was given), `~` and `:` (RetroArch's home and its own folder, both `<card>/RetroArch` on these systems), "default"
/// or empty (beside the game). Anything else is left to the convention (None).
fn ra_dir(v: &str, sd: &Path) -> Option<RaDir> {
    if v.is_empty() || v == "default" {
        return Some(RaDir::Default);
    }
    let ra_home = sd.join("RetroArch");
    let p = if let Some(rest) = v.strip_prefix("~/").or_else(|| v.strip_prefix(":/")) {
        ra_home.join(rest)
    } else if v == "~" || v == ":" {
        ra_home
    } else if v == "/mnt/SDCARD" {
        sd.to_owned()
    } else if let Some(rest) = v.strip_prefix("/mnt/SDCARD/") {
        sd.join(rest.trim_start_matches('/'))
    } else if v.starts_with('/') {
        PathBuf::from(v)
    } else {
        return None;
    };
    Some(RaDir::Path(lexical(&p)))
}

/// `..` and `.` taken out of a path by its words alone.
fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// `path` created for writing only when nothing is there yet: never an existing file, never through a link.
pub fn create_exclusive(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().write(true).create_new(true).mode(0o644).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(path)
}

/// A temporary file of our own beside `path`: a name no other writer uses (this process, a counter), created
/// exclusively.
pub(crate) fn exclusive_temp(dir: &Path, path: &Path) -> std::io::Result<(PathBuf, File)> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    for _ in 0..64 {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(".{name}.tmp-{}-{seq}", std::process::id()));
        match create_exclusive(&tmp) {
            Ok(f) => return Ok((tmp, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "no free temporary name"))
}

/// The folder's entries made durable.
pub fn sync_dir(dir: &Path) -> std::io::Result<()> {
    let d = File::open(dir)?;
    d.sync_all()
}

#[cfg(test)]
thread_local! {
    /// Tests: the step of the next atomic write on this thread that fails as a full or broken card would.
    pub static FAIL_STEP: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

fn fault(step: &'static str) -> std::io::Result<()> {
    #[cfg(test)]
    if FAIL_STEP.with(|f| f.get() == Some(step)) {
        FAIL_STEP.with(|f| f.set(None));
        return Err(std::io::Error::other(format!("test: {step} failed")));
    }
    let _ = step;
    Ok(())
}

/// `bytes` to `path` whole: an exclusive temporary file beside it written and synced (any failure there: the temporary
/// file removed, `path` untouched), renamed over `path`, the folder and any newly created parents synced.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let created = create_dir_chain_no_follow(dir)?;
    let (tmp, mut f) = exclusive_temp(dir, path)?;
    let done = (|| {
        fault("write")?;
        f.write_all(bytes)?;
        fault("sync")?;
        f.sync_all()?;
        Ok(())
    })();
    drop(f);
    if let Err(e) = done.and_then(|_| {
        fault("rename")?;
        std::fs::rename(&tmp, path)
    }) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    fault("dirsync")?;
    sync_dir(dir)?;
    for p in created.iter().rev() {
        sync_dir(p)?;
    }
    Ok(())
}

/// `bytes` as a new file at `path` only when nothing is there: never replaces a file another write already left.
/// `Ok(false)`: something was there, untouched.
pub fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<bool> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let created = create_dir_chain_no_follow(dir)?;
    match std::fs::symlink_metadata(path) {
        Ok(_) => return Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let (tmp, mut f) = exclusive_temp(dir, path)?;
    let done = (|| {
        fault("write")?;
        f.write_all(bytes)?;
        fault("sync")?;
        f.sync_all()
    })();
    drop(f);
    let placed = done.and_then(|_| fault("rename")).and_then(|_| rename_noreplace(&tmp, path));
    match placed {
        Ok(()) => {
            fault("dirsync")?;
            sync_dir(dir)?;
            for p in created.iter().rev() {
                sync_dir(p)?;
            }
            Ok(true)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                Ok(false)
            } else {
                Err(e)
            }
        }
    }
}

/// Ensures `dir` exists and returns newly created directories and their immediate parents so callers
/// can durably sync the entire newly created directory chain.
fn create_dir_chain_no_follow(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    if std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink()) {
        return Ok(Vec::new());
    }
    let mut missing = Vec::new();
    let mut cur = dir;
    while !cur.as_os_str().is_empty() {
        match std::fs::symlink_metadata(cur) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "symlinked directory ancestor"));
            }
            Ok(m) if m.is_dir() => break,
            Ok(_) => return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "ancestor is not a directory")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                missing.push(cur.to_path_buf());
                match cur.parent() {
                    Some(p) if !p.as_os_str().is_empty() => cur = p,
                    _ => break,
                }
            }
            Err(e) => return Err(e),
        }
    }
    missing.reverse();
    let mut to_sync = Vec::new();
    for p in missing {
        if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
            to_sync.push(parent.to_path_buf());
        }
        match std::fs::create_dir(&p) {
            Ok(()) => to_sync.push(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Ok(to_sync)
}

/// `path` opened (created when missing) and locked exclusively with `flock`, without waiting: another holder means an
/// error at once. The lock lasts until the returned guard is dropped (and ends with the process).
pub fn lock_exclusive(path: &Path) -> std::io::Result<FlockGuard> {
    let f = OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o644).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(path)?;
    FlockGuard::try_lock(f)?.ok_or_else(|| std::io::Error::new(std::io::ErrorKind::WouldBlock, "held by another writer"))
}

/// `from` renamed to `to` only when `to` is not there (`renameat2` with `RENAME_NOREPLACE`; a kernel or file system
/// without it: create exclusively, never rename over a later arrival).
fn rename_noreplace(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(std::io::Error::other);
    let (a, b) = (c(from)?, c(to)?);
    // SAFETY: two NUL-terminated paths that live through the call.
    let r = unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), libc::RENAME_NOREPLACE) };
    if r == 0 {
        return Ok(());
    }
    let e = std::io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::EINVAL) | Some(libc::ENOSYS) => {
            // Older FAT kernels have neither no-replace rename nor hard links.
            // A partial exclusive copy stays protected by slot verification.
            let mut input = open_plain(from)?;
            let mut out = create_exclusive(to)?;
            std::io::copy(&mut input, &mut out)?;
            out.sync_all()?;
            std::fs::remove_file(from)
        }
        _ => Err(e),
    }
}

/// A regular file opened for reading with `O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK`, checked on the open descriptor.
pub fn open_plain(path: &Path) -> std::io::Result<File> {
    let f = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC).open(path)?;
    if !f.metadata()?.is_file() {
        return Err(std::io::Error::other("Expected a regular file"));
    }
    Ok(f)
}

/// The whole of a regular file of at most `max` bytes, read through a bounded reader (a file that grows meanwhile
/// is refused, never read past `max`).
pub fn read_bounded(path: &Path, max: u64) -> std::io::Result<Vec<u8>> {
    let f = open_plain(path)?;
    let m = f.metadata()?;
    if !m.is_file() {
        return Err(std::io::Error::other(format!("{} is not a file", path.display())));
    }
    if m.len() > max {
        return Err(std::io::Error::other(format!("{} has {} bytes, more than {max}", path.display(), m.len())));
    }
    let mut out = Vec::with_capacity(m.len() as usize);
    f.take(max + 1).read_to_end(&mut out)?;
    if out.len() as u64 > max {
        return Err(std::io::Error::other(format!("{} grew past {max} bytes", path.display())));
    }
    Ok(out)
}

/// A battery save or clock file as the player found it.
#[derive(Debug, PartialEq, Eq)]
pub enum Found {
    /// No file: the game starts with the core's own memory.
    Missing,
    /// Read whole, the core's size.
    Exact(Vec<u8>),
    /// Read whole, but not the core's size.
    OtherSize(Vec<u8>),
    /// There, but not readable (a read error, too big, not a file).
    Unreadable(String),
}

pub fn find(file: &Path, core_len: usize) -> Found {
    match std::fs::symlink_metadata(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Found::Missing,
        Err(e) => return Found::Unreadable(e.to_string()),
        Ok(_) => {}
    }
    match read_bounded(file, MAX_SAVE_FILE) {
        Ok(b) if b.len() == core_len => Found::Exact(b),
        Ok(b) => Found::OtherSize(b),
        Err(e) => Found::Unreadable(e.to_string()),
    }
}

/// One of the core's memories (battery save or clock) and its file, as last read or written.
#[derive(Default, Debug)]
struct Memo {
    last: Option<Stamp>,
    next: Option<Stamp>,
    /// The core's memory size when its file was read (None: the core had no such memory at the start, nothing was
    /// imported). A size other than this at a write: the file is kept as it is.
    imported_len: Option<usize>,
    /// Why the file is kept as it is (never written) this session.
    locked: Option<String>,
    /// The file as it was before this session's first write is kept (`<file>.bak`).
    backed_up: bool,
    existed: bool,
    /// A state replaced this memory since it was last written.
    after_state: bool,
}

/// The battery save and the clock: what was read, what was written, and which files are kept as they are.
#[derive(Default, Debug)]
pub struct Sram {
    srm: Memo,
    rtc: Memo,
    retry: bool,
}

type Stamp = (u64, u32, [u8; 32]);

fn stamp(bytes: &[u8]) -> Stamp {
    use sha2::Digest;
    (bytes.len() as u64, crate::core_rewind::crc32(bytes), sha2::Sha256::digest(bytes).into())
}

fn memo_load(core: &mut super::host::Core, id: u32, file: &Path) -> Memo {
    let size = core.memory_size(id);
    let Some(mem) = core.memory(id) else {
        return Memo { locked: (size != 0 || !vacant(file)).then(|| "Cannot import battery memory".into()), ..Memo::default() };
    };
    let mut m = Memo { imported_len: Some(mem.len()), ..Memo::default() };
    match find(file, mem.len()) {
        Found::Missing => {}
        Found::Exact(b) => {
            m.existed = true;
            mem.copy_from_slice(&b);
        }
        Found::OtherSize(b) => {
            // The game gets what is there; the file stays exactly as it is (its rest may be data this core does not
            // know, a shorter one another core's).
            let n = b.len().min(mem.len());
            mem[..n].copy_from_slice(&b[..n]);
            m.locked = Some(format!("{} has {} bytes, the core {}: kept as it is", file.display(), b.len(), mem.len()));
        }
        Found::Unreadable(e) => m.locked = Some(format!("{} could not be read ({e}): kept as it is", file.display())),
    }
    m.last = Some(stamp(mem));
    m
}

/// `file` as it is now, kept before it is first replaced this session: once as `<file>.bak` (the very first original,
/// never replaced). A `.bak` already there counts as the copy only when it holds exactly these bytes and is a real
/// backup (a plain file, no link, no folder, that can be read). A real `.bak` of an older save stays as it is and the
/// file as this session found it goes to `<file>.bak-last` (renewed each session that writes, so the card does not
/// fill with copies); anything odd at either name is left alone and the copy goes to a name of its own
/// (`<file>.bak-<time>-<pid>-<n>`), never over it. The copy's path, or why none could be made (the caller then does
/// not write the save).
pub fn keep_original(file: &Path) -> std::io::Result<PathBuf> {
    let bak = with_suffix(file, ".bak");
    let bytes = read_bounded(file, MAX_SAVE_FILE)?;
    let plain = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file());
    if std::fs::symlink_metadata(&bak).is_err() && write_new(&bak, &bytes)? {
        return Ok(bak);
    }
    if plain(&bak) && read_bounded(&bak, MAX_SAVE_FILE).is_ok_and(|b| b == bytes) {
        return Ok(bak);
    }
    if plain(&bak) {
        let last = with_suffix(file, ".bak-last");
        if (std::fs::symlink_metadata(&last).is_err() || plain(&last)) && write_atomic(&last, &bytes).is_ok() {
            return Ok(last);
        }
    }
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    for n in 0..16u32 {
        let own = with_suffix(file, &format!(".bak-{secs}-{}-{n}", std::process::id()));
        if write_new(&own, &bytes)? {
            return Ok(own);
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "no free name for the copy"))
}

pub fn with_suffix(file: &Path, suffix: &str) -> PathBuf {
    let mut s = file.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

impl Sram {
    /// The files into the core's memory (right after the game was loaded, as RetroArch does).
    pub fn load(core: &mut super::host::Core, paths: &Paths) -> Sram {
        let srm = memo_load(core, super::host::MEMORY_SAVE_RAM, &paths.srm());
        let rtc = memo_load(core, super::host::MEMORY_RTC, &paths.rtc());
        Sram { srm, rtc, retry: false }
    }

    /// Why files are kept as they are this session (for the log and the pause menu); empty: all writable.
    pub fn locked(&self) -> Vec<String> {
        [&self.srm, &self.rtc].iter().filter_map(|m| m.locked.clone()).collect()
    }

    /// Nothing is written to the battery save or the clock for the rest of the session.
    pub fn lock_all(&mut self, why: &str) {
        for m in [&mut self.srm, &mut self.rtc] {
            if m.locked.is_none() {
                m.locked = Some(why.to_string());
            }
        }
    }

    /// A state went into the core: its memories may be older than the files.
    pub fn state_loaded(&mut self) {
        self.srm.after_state = true;
        self.rtc.after_state = true;
    }

    /// Bind an automatic state to what this player actually loaded or wrote.
    /// A separate editor may have changed a file even if core memory stayed still.
    pub fn confirmed(&self, paths: &Paths) -> Result<crate::core_rewind::BatteryStamp, String> {
        let stamp = crate::core_rewind::BatteryStamp::read(paths)?;
        for (memo, (_, actual)) in [&self.srm, &self.rtc].iter().zip(&stamp.files) {
            let expected = memo
                .last
                .as_ref()
                .filter(|_| memo.existed)
                .map(|b| (b.0, b.1));
            if memo.imported_len.is_some() && expected != *actual {
                return Err("Save changed outside the player".into());
            }
        }
        Ok(stamp)
    }

    /// Validate both memories and keep all required backups before publishing either.
    pub fn flush(&mut self, core: &mut super::host::Core, paths: &Paths, force: bool) -> std::io::Result<Vec<PathBuf>> {
        use crate::savecare::{self, Input};
        let ctx = paths.private.as_ref().ok_or_else(|| std::io::Error::other("Missing private paths"))?;
        let files = [paths.srm(), paths.rtc()];
        if self.retry {
            savecare::recover_locked(&ctx.sd, &ctx.data).map_err(std::io::Error::other)?;
            sync_dir(&ctx.data)?;
            // Only our committed generation, or the unchanged previous one, may be retried.
            for (i, m) in [&mut self.srm, &mut self.rtc].into_iter().enumerate() {
                if let Some(next) = m.next.take() {
                    if read_bounded(&files[i], MAX_SAVE_FILE).is_ok_and(|v| stamp(&v) == next) {
                        m.last = Some(next);
                        m.existed = true;
                        m.after_state = false;
                    }
                }
            }
            self.retry = false;
        }
        if !self.locked().is_empty() { return Ok(Vec::new()); }
        let ids = [super::host::MEMORY_SAVE_RAM, super::host::MEMORY_RTC];
        let largest = ids.map(|id| core.memory_size(id)).into_iter().max().unwrap_or_default();
        if largest > super::host::MAX_CORE_MEMORY || !crate::memory::room(3 * largest as u64 + (4 << 20)) {
            return Err(std::io::Error::other("Low memory for save pair"));
        }
        let mut dirty = force;
        for (i, m) in [&mut self.srm, &mut self.rtc].into_iter().enumerate() {
            let Some(mem) = core.memory(ids[i]) else {
                if m.imported_len.is_some() || !vacant(&files[i]) {
                    m.locked = Some("Missing battery memory".into());
                    return Ok(Vec::new());
                }
                continue;
            };
            if m.imported_len.is_some_and(|len| len != mem.len()) || mem.len() as u64 > MAX_SAVE_FILE {
                m.locked = Some("Battery memory size changed".into());
                return Ok(Vec::new());
            }
            dirty |= m.last != Some(stamp(mem)) || (!m.existed && mem.iter().any(|v| *v != 0));
        }
        if !dirty { return Ok(Vec::new()); }
        savecare::directory(&ctx.sd, &paths.saves, true).map_err(std::io::Error::other)?;
        let mut bytes = [None, None];
        for (i, m) in [&mut self.srm, &mut self.rtc].into_iter().enumerate() {
            let file = &files[i];
            if m.existed != !vacant(file) || (m.existed && !read_bounded(file, MAX_SAVE_FILE).is_ok_and(|b| Some(stamp(&b)) == m.last)) {
                m.locked = Some(format!("{} changed outside the player", file.display()));
                return Ok(Vec::new());
            }
            if m.existed && !m.backed_up {
                if let Err(e) = keep_original(file) {
                    m.locked = Some(format!("No backup: {e}"));
                    return Ok(Vec::new());
                }
                m.backed_up = true;
            }
            if let Some(mem) = core.memory(ids[i]) {
                if m.existed && m.after_state && Some(stamp(mem)) != m.last {
                    write_atomic(&with_suffix(file, ".prev"), &read_bounded(file, MAX_SAVE_FILE)?)?;
                }
                m.imported_len = Some(mem.len());
                bytes[i] = Some(mem.to_vec());
            }
        }
        let inputs = bytes.each_ref().map(|b| b.as_deref().map(Input::Bytes));
        if let Err(e) = savecare::commit_pair(paths, inputs, None) {
            self.retry = true;
            self.srm.next = bytes[0].as_deref().map(stamp);
            self.rtc.next = bytes[1].as_deref().map(stamp);
            return Err(std::io::Error::other(e));
        }
        let mut wrote = Vec::new();
        for (i, m) in [&mut self.srm, &mut self.rtc].into_iter().enumerate() {
            if let Some(b) = &bytes[i] {
                m.last = Some(stamp(b));
                m.existed = true;
                m.after_state = false;
                wrote.push(files[i].clone());
            }
        }
        Ok(wrote)
    }
}

/// The core's state in a state file: the file itself, or the `MEM ` block of RetroArch's `RASTATE` format.
pub fn state_bytes(file: &[u8]) -> Option<&[u8]> {
    if !file.starts_with(b"RASTATE") {
        return (!file.is_empty()).then_some(file);
    }
    // "RASTATE" and a version byte, then blocks: 4 bytes id, 4 bytes size (LE), the data padded to 8 bytes.
    let mut at: usize = 8;
    while at.checked_add(8).is_some_and(|e| e <= file.len()) {
        let id = &file[at..at + 4];
        let size = u32::from_le_bytes(file[at + 4..at + 8].try_into().ok()?) as usize;
        let start = at + 8;
        let end = start.checked_add(size)?;
        if end > file.len() {
            return None;
        }
        if id == b"MEM " {
            return Some(&file[start..end]);
        }
        if id == b"END " {
            return None;
        }
        at = start.checked_add(size.div_ceil(8).checked_mul(8)?)?;
    }
    None
}

/// Encodes a 0RGB/XRGB8888 picture as an 8-bit RGB PNG in memory.
pub fn encode_thumb_png(w: u32, h: u32, px: &[u32]) -> std::io::Result<Vec<u8>> {
    if w == 0 || h == 0 || px.len() < (w as usize) * (h as usize) {
        return Ok(Vec::new());
    }
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for p in &px[..(w as usize) * (h as usize)] {
        rgb.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().map_err(std::io::Error::other)?;
        wr.write_image_data(&rgb).map_err(std::io::Error::other)?;
    }
    Ok(out)
}

/// Builds a save-state thumbnail from the core's latest [`RawFrame`] using [`crate::core_video::make_thumbnail_ex`].
/// Small frames (up to 320 x 240) keep their exact native pixel size; larger frames are box-downsampled to fit 320 x 240.
pub fn encode_raw_thumb_png(raw: &super::video::RawFrame, gba_lcd: bool) -> std::io::Result<Vec<u8>> {
    if raw.w == 0 || raw.h == 0 || raw.bytes.is_empty() {
        return Ok(Vec::new());
    }
    let rot = raw.rotation_enum();
    let (eff_w, eff_h) = if rot.swaps_axes() { (raw.h, raw.w) } else { (raw.w, raw.h) };
    let (out_w, out_h) = if eff_w <= 320 && eff_h <= 240 {
        (eff_w, eff_h)
    } else if eff_w * 240 >= eff_h * 320 {
        (320, ((eff_h * 320) / eff_w).max(1))
    } else {
        (((eff_w * 240) / eff_h).max(1), 240)
    };
    let px = crate::core_video::make_thumbnail_ex(
        &raw.bytes,
        raw.pitch,
        raw.pixel_format(),
        raw.w,
        raw.h,
        out_w,
        out_h,
        rot,
        gba_lcd,
    );
    encode_thumb_png(out_w, out_h, &px)
}

/// A slot's picture as RetroArch writes it: the game's frame at its own size, an RGB PNG.
#[cfg(test)]
pub fn write_thumb(path: &Path, frame: &Frame) -> std::io::Result<()> {
    if frame.w == 0 || frame.h == 0 {
        return Ok(());
    }
    let out = encode_thumb_png(frame.w as u32, frame.h as u32, &frame.px)?;
    write_atomic(path, &out)
}

/// The size a `w` x `h` picture is shown at: itself when it fits [`MAX_THUMB_SIDE`] square, else shrunk to fit.
pub fn thumb_fit(w: usize, h: usize) -> (usize, usize) {
    let m = MAX_THUMB_SIDE;
    if w <= m && h <= m {
        (w, h)
    } else if w >= h {
        (m, (h * m / w).max(1))
    } else {
        ((w * m / h).max(1), m)
    }
}

/// A slot's picture read back as 0RGB: a file of at most [`MAX_THUMB_FILE`], at most 1024 x 1024, decoded row by row
/// into at most [`MAX_THUMB_SIDE`] square (nearest pixel); 8-bit RGB, RGBA, grey or grey with alpha.
pub fn read_thumb(path: &Path) -> Option<Frame> {
    let m = std::fs::metadata(path).ok()?;
    if !m.is_file() || m.len() > MAX_THUMB_FILE {
        return None;
    }
    let f = File::open(path).ok()?.take(MAX_THUMB_FILE);
    let mut dec = png::Decoder::new_with_limits(std::io::BufReader::new(f), png::Limits { bytes: 1 << 20 });
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut rd = dec.read_info().ok()?;
    let (w, h) = (rd.info().width as usize, rd.info().height as usize);
    if w == 0 || h == 0 || w > 1024 || h > 1024 {
        return None;
    }
    let n = match rd.output_color_type().0 {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        _ => return None,
    };
    let (ow, oh) = thumb_fit(w, h);
    let mut px = vec![0u32; ow * oh];
    let put = |px: &mut [u32], oy: usize, row: &[u8]| {
        if row.len() < w * n {
            return false;
        }
        for ox in 0..ow {
            let c = &row[(ox * w / ow) * n..];
            px[oy * ow + ox] = if n >= 3 { (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32 } else { (c[0] as u32) * 0x010101 };
        }
        true
    };
    if rd.info().interlaced {
        // Interlaced pictures come whole: only small ones.
        if rd.output_buffer_size() > MAX_THUMB_SIDE * MAX_THUMB_SIDE * 4 {
            return None;
        }
        let mut buf = vec![0u8; rd.output_buffer_size()];
        let info = rd.next_frame(&mut buf).ok()?;
        for oy in 0..oh {
            let sy = oy * h / oh;
            let row = buf.get(sy * info.line_size..(sy + 1) * info.line_size)?;
            if !put(&mut px, oy, row) {
                return None;
            }
        }
    } else {
        let mut oy = 0;
        let mut sy = 0;
        while oy < oh {
            let row = rd.next_row().ok()??;
            while oy < oh && oy * h / oh == sy {
                if !put(&mut px, oy, row.data()) {
                    return None;
                }
                oy += 1;
            }
            sy += 1;
        }
    }
    Some(Frame { w: ow, h: oh, px })
}

/// What a slot holds, for the pause menu.
#[derive(Clone, Debug, Default)]
pub struct Slot {
    pub n: u8,
    pub protected: bool,
    /// A missing time is only empty on an unprotected slot.
    pub checksum: Option<u32>,
    pub when: Option<std::time::SystemTime>,
    pub thumb: Option<Frame>,
}

/// Only ENOENT on all three files means a free slot.
pub fn vacant(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

pub fn inspect(paths: &Paths, n: u8, id: &crate::core_rewind::AutoIdentity, picture: bool) -> Slot {
    let path = paths.slot(n);
    let meta = super::play::slot_meta_path(&path);
    let thumb = paths.thumb(n);
    let mut slot = Slot { n, ..Default::default() };
    if vacant(&path) && vacant(&meta) && vacant(&thumb) {
        return slot;
    }
    slot.protected = true;
    let plain = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file());
    if !plain(&path) || !plain(&meta) || !(vacant(&thumb) || plain(&thumb)) {
        return slot;
    }
    if !crate::memory::room(MAX_STATE_FILE + (1 << 20)) { return slot; }
    let Ok(bytes) = read_bounded(&path, MAX_STATE_FILE) else { return slot };
    let Some(state) = state_bytes(&bytes) else { return slot };
    if super::play::slot_fits(&path, &bytes, state, id, id.state_size).is_err() {
        return slot;
    }
    if !vacant(&thumb) {
        use sha2::Digest;
        let Some(m) = read_bounded(&meta, 64 << 10).ok()
            .and_then(|b| serde_json::from_slice::<super::play::SlotMeta>(&b).ok()) else { return slot };
        let Ok(png) = read_bounded(&thumb, MAX_THUMB_FILE) else { return slot };
        let hash = Some(sha2::Sha256::digest(png).into());
        let stamp = (bytes.len(), crate::core_rewind::crc32(&bytes));
        let current = stamp == (m.file_len, m.file_crc32) && hash == m.thumbnail;
        let previous = Some(stamp) == m.previous && hash == m.previous_thumbnail;
        if !current && !previous { return slot; }
    }
    let Ok(when) = std::fs::metadata(path).and_then(|m| m.modified()) else {
        return slot;
    };
    slot.when = Some(when);
    slot.checksum = Some(crate::core_rewind::crc32(&bytes));
    slot.protected = false;
    if picture {
        slot.thumb = read_thumb(&thumb);
    }
    slot
}

pub fn slots(paths: &Paths, id: &crate::core_rewind::AutoIdentity) -> Vec<Slot> {
    (1..=SLOTS).map(|n| inspect(paths, n, id, true)).collect()
}

/// A time as the pause menu writes it, in the handheld's own time zone: "2026-12-11 · 14:32".
pub fn when_text(t: std::time::SystemTime) -> String {
    let secs = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as libc::time_t).unwrap_or(0);
    // SAFETY: localtime_r fills our own struct.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&secs, &mut tm) }.is_null() {
        return String::new();
    }
    format!("{:04}-{:02}-{:02} · {:02}:{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mini-saves-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A lock let go of is free at once, though a program started meanwhile (a Wi-Fi script) still holds the open file.
    #[test]
    fn a_lock_ends_with_its_guard() {
        let d = tmp("lock");
        let path = d.join("player.lock");
        let held = lock_exclusive(&path).unwrap();
        assert_eq!(lock_exclusive(&path).unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        let inherited = held.try_clone().unwrap();
        drop(held);
        assert!(lock_exclusive(&path).is_ok(), "free again");
        drop(inherited);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn files_go_where_retroarch_keeps_them() {
        let p = Paths::new(Path::new("/mnt/SDCARD/Saves/CurrentProfile"), "gpSP", Path::new("/mnt/SDCARD/Roms/GBA/Golden Sun (USA, Europe).zip"));
        assert_eq!(p.srm(), Path::new("/mnt/SDCARD/Saves/CurrentProfile/saves/gpSP/Golden Sun (USA, Europe).srm"));
        assert_eq!(p.rtc(), Path::new("/mnt/SDCARD/Saves/CurrentProfile/saves/gpSP/Golden Sun (USA, Europe).rtc"));
        assert_eq!(p.slot(1), Path::new("/mnt/SDCARD/Saves/CurrentProfile/states/gpSP/Golden Sun (USA, Europe).state1"));
        assert_eq!(p.thumb(4), Path::new("/mnt/SDCARD/Saves/CurrentProfile/states/gpSP/Golden Sun (USA, Europe).state4.png"));
        assert_eq!(p.auto(), Path::new("/mnt/SDCARD/Saves/CurrentProfile/states/gpSP/Golden Sun (USA, Europe).state.auto"));
        assert_eq!(Paths::new(Path::new("/s"), "a/b:c", Path::new("x.gb")).saves, Path::new("/s/saves/a_b_c"));
    }

    /// A core named `.`, `..` or nothing, and a game with no name, never climb out of the save folder.
    #[test]
    fn dot_and_dot_dot_names_stay_inside_the_save_folder() {
        for bad in ["..", ".", "", "  ", " .. "] {
            let p = Paths::new(Path::new("/s"), bad, Path::new("/r/x.gb"));
            assert_eq!(p.saves, Path::new("/s/saves/core"), "{bad:?}");
            assert_eq!(p.states, Path::new("/s/states/core"), "{bad:?}");
        }
        assert_eq!(sanitize("..", "core"), "core");
        assert_eq!(sanitize("gpSP", "core"), "gpSP");
        let p = Paths::new(Path::new("/s"), "gpSP", Path::new("/r/.."));
        assert_eq!(p.srm(), Path::new("/s/saves/gpSP/game.srm"));
        for p in [p.srm(), p.rtc(), p.slot(1), p.auto()] {
            assert!(!p.components().any(|c| c == Component::ParentDir), "{}", p.display());
        }
    }

    /// RetroArch's own settings on the card decide the folders: the main file, then core, folder and game overrides.
    #[test]
    fn save_folders_follow_the_cards_retroarch_cfg_and_its_overrides() {
        let sd = tmp("racfg");
        let rom = sd.join("Roms/GBA/Golden Sun.gba");
        let lib = "gpSP";
        // No retroarch.cfg: the system's convention.
        let (p, note) = Paths::for_game(&sd, lib, &rom);
        assert_eq!(p.saves, sd.join("Saves/CurrentProfile/saves/gpSP"));
        assert_eq!(p.states, sd.join("Saves/CurrentProfile/states/gpSP"));
        assert!(note.contains("no retroarch.cfg"), "{note}");
        let ra = sd.join("RetroArch/.retroarch");
        std::fs::create_dir_all(ra.join("config/gpSP")).unwrap();
        // The file names other folders, sorted by content folder and not by core; ~ is RetroArch's home.
        std::fs::write(
            ra.join("retroarch.cfg"),
            "# comment\nsavefile_directory = \"/mnt/SDCARD/MySaves\"\nsavestate_directory = \"~/../MyStates\"\nsort_savefiles_enable = \"false\"\nsort_savefiles_by_content_enable = \"true\"\nsort_savestates_enable = \"true\"\n",
        )
        .unwrap();
        let (p, note) = Paths::for_game(&sd, lib, &rom);
        assert_eq!(p.saves, sd.join("MySaves/GBA"));
        assert_eq!(p.states, sd.join("MyStates/gpSP"));
        assert!(note.contains("retroarch.cfg"), "{note}");
        // The core's override wins over the main file, the game's over the core's.
        std::fs::write(ra.join("config/gpSP/gpSP.cfg"), "savefile_directory = \"/mnt/SDCARD/CoreSaves\"\nsort_savefiles_by_content_enable = \"false\"\n").unwrap();
        assert_eq!(Paths::for_game(&sd, lib, &rom).0.saves, sd.join("CoreSaves"));
        std::fs::write(ra.join("config/gpSP/Golden Sun.cfg"), "savefiles_in_content_dir = \"true\"\n").unwrap();
        assert_eq!(Paths::for_game(&sd, lib, &rom).0.saves, sd.join("Roms/GBA"));
        // "default": beside the game, as RetroArch does.
        std::fs::remove_file(ra.join("config/gpSP/Golden Sun.cfg")).unwrap();
        std::fs::write(ra.join("config/gpSP/gpSP.cfg"), "savestate_directory = \"default\"\n").unwrap();
        assert_eq!(Paths::for_game(&sd, lib, &rom).0.states, sd.join("Roms/GBA"));
        // A value it cannot place (relative): the convention.
        std::fs::write(ra.join("retroarch.cfg"), "savefile_directory = \"saves\"\n").unwrap();
        std::fs::remove_file(ra.join("config/gpSP/gpSP.cfg")).unwrap();
        assert_eq!(Paths::for_game(&sd, lib, &rom).0.saves, sd.join("Saves/CurrentProfile/saves/gpSP"));
        std::fs::remove_dir_all(&sd).unwrap();
    }

    #[test]
    fn a_retroarch_1_17_state_gives_its_mem_block_and_a_plain_state_is_itself() {
        let mut f = b"RASTATE\x01".to_vec();
        f.extend_from_slice(b"ACHV");
        f.extend_from_slice(&3u32.to_le_bytes());
        f.extend_from_slice(b"abc\0\0\0\0\0");
        f.extend_from_slice(b"MEM ");
        f.extend_from_slice(&5u32.to_le_bytes());
        f.extend_from_slice(b"state\0\0\0");
        f.extend_from_slice(b"END \0\0\0\0");
        assert_eq!(state_bytes(&f), Some(&b"state"[..]));
        assert_eq!(state_bytes(b"raw"), Some(&b"raw"[..]));
        assert_eq!(state_bytes(b""), None);
        // Cut off in the middle of its block: nothing (never half a state into the core).
        assert_eq!(state_bytes(&f[..30]), None);
        // A block size near the top of the range: refused, no overflow.
        let mut g = b"RASTATE\x01ACHV".to_vec();
        g.extend_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(state_bytes(&g), None);
    }

    #[test]
    fn an_atomic_write_leaves_no_temporary_file_and_replaces_whole() {
        let d = tmp("atomic");
        let f = d.join("deep/Game.srm");
        write_atomic(&f, b"one").unwrap();
        write_atomic(&f, b"two!").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"two!");
        let left: Vec<_> = std::fs::read_dir(d.join("deep")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, vec![std::ffi::OsString::from("Game.srm")]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A write or sync that fails (a full or broken card) leaves the old file byte for byte and no temporary file.
    #[test]
    fn a_failed_write_or_sync_leaves_the_old_file_and_no_temporary_file() {
        let d = tmp("atomic-fail");
        let f = d.join("Game.srm");
        write_atomic(&f, b"kept save").unwrap();
        for step in ["write", "sync", "rename"] {
            FAIL_STEP.with(|s| s.set(Some(step)));
            assert!(write_atomic(&f, b"new bytes that must not land").is_err(), "{step}");
            assert_eq!(std::fs::read(&f).unwrap(), b"kept save", "{step}");
            let n = std::fs::read_dir(&d).unwrap().count();
            assert_eq!(n, 1, "{step}: no temporary file left");
        }
        // A folder sync that fails is reported (the new file is in place, its durability unknown).
        FAIL_STEP.with(|s| s.set(Some("dirsync")));
        assert!(write_atomic(&f, b"new").is_err());
        assert_eq!(std::fs::read(&f).unwrap(), b"new");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A link waiting where the old writer's temporary file went (`<file>.tmp`), or any link at a temporary name, is
    /// never written through: its target stays as it is.
    #[test]
    fn a_link_at_a_temporary_name_is_never_written_through() {
        let d = tmp("atomic-link");
        let victim = d.join("victim.bin");
        std::fs::write(&victim, b"precious").unwrap();
        let f = d.join("Game.srm");
        std::os::unix::fs::symlink(&victim, d.join("Game.srm.tmp")).unwrap();
        write_atomic(&f, b"save").unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"precious");
        assert_eq!(std::fs::read(&f).unwrap(), b"save");
        // The exclusive create itself refuses a link and an existing file.
        let link = d.join("link");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        assert!(create_exclusive(&link).is_err());
        assert!(create_exclusive(&victim).is_err());
        assert_eq!(std::fs::read(&victim).unwrap(), b"precious");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// `.bak` is made once and never replaced; `write_new` never replaces anything.
    #[test]
    fn the_first_backup_is_never_replaced() {
        let d = tmp("bak");
        let f = d.join("Game.srm");
        std::fs::write(&f, b"original").unwrap();
        keep_original(&f).unwrap();
        assert_eq!(std::fs::read(with_suffix(&f, ".bak")).unwrap(), b"original");
        std::fs::write(&f, b"second").unwrap();
        keep_original(&f).unwrap();
        assert_eq!(std::fs::read(with_suffix(&f, ".bak")).unwrap(), b"original", "an existing .bak stays");
        assert!(!write_new(&with_suffix(&f, ".bak"), b"x").unwrap());
        assert_eq!(std::fs::read(with_suffix(&f, ".bak")).unwrap(), b"original");
        // A backup that cannot be made is an error (the caller then does not write the save).
        let g = d.join("Other.srm");
        std::fs::write(&g, b"other").unwrap();
        FAIL_STEP.with(|s| s.set(Some("sync")));
        assert!(keep_original(&g).is_err());
        assert!(!with_suffix(&g, ".bak").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A `.bak` that is no real backup (a link, a folder, an empty file for a save that is not) is left as it is and
    /// the copy goes to a name of its own; a real one is the copy only with exactly the save's bytes (else the save as
    /// found goes to `.bak-last`, renewed each session).
    #[test]
    fn a_bak_that_is_no_real_backup_is_never_trusted_or_replaced() {
        let d = tmp("bak-odd");
        let f = d.join("Game.srm");
        std::fs::write(&f, b"original").unwrap();
        let bak = with_suffix(&f, ".bak");
        let victim = d.join("victim");
        std::fs::write(&victim, b"elsewhere").unwrap();
        let cases: [(&str, Box<dyn Fn()>); 3] = [
            ("link", Box::new(|| std::os::unix::fs::symlink(&victim, &bak).unwrap())),
            ("folder", Box::new(|| std::fs::create_dir(&bak).unwrap())),
            ("empty", Box::new(|| std::fs::write(&bak, b"").unwrap())),
        ];
        for (what, make) in cases {
            let _ = std::fs::remove_file(&bak);
            let _ = std::fs::remove_dir(&bak);
            make();
            let copy = keep_original(&f).unwrap();
            assert_ne!(copy, bak, "{what}");
            assert_eq!(std::fs::read(&copy).unwrap(), b"original", "{what}");
            assert!(copy.file_name().unwrap().to_string_lossy().starts_with("Game.srm.bak-"), "{what}");
            std::fs::remove_file(&copy).unwrap();
        }
        assert_eq!(std::fs::read(&victim).unwrap(), b"elsewhere");
        assert_eq!(std::fs::read(&bak).unwrap(), b"", "the odd .bak itself is left as it was");
        // A real .bak of an older save is no copy of this one: it stays, and the save as found goes to .bak-last.
        std::fs::write(&bak, b"older").unwrap();
        let last = with_suffix(&f, ".bak-last");
        assert_eq!(keep_original(&f).unwrap(), last);
        assert_eq!(std::fs::read(&bak).unwrap(), b"older");
        assert_eq!(std::fs::read(&last).unwrap(), b"original");
        // The next session renews .bak-last (one file, not one per session); a .bak with exactly the bytes is the copy.
        std::fs::write(&f, b"third").unwrap();
        assert_eq!(keep_original(&f).unwrap(), last);
        assert_eq!(std::fs::read(&last).unwrap(), b"third");
        std::fs::write(&bak, b"third").unwrap();
        std::fs::remove_file(&last).unwrap();
        assert_eq!(keep_original(&f).unwrap(), bak);
        assert!(!last.exists(), "an exact .bak needs no other copy");
        // Something odd at .bak-last (a folder): left alone, the copy under a name of its own.
        std::fs::write(&bak, b"older").unwrap();
        std::fs::create_dir(&last).unwrap();
        let own = keep_original(&f).unwrap();
        let name = own.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("Game.srm.bak-") && name != "Game.srm.bak-last", "{own:?}");
        assert_eq!(std::fs::read(&own).unwrap(), b"third");
        assert!(last.is_dir());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_save_is_found_whole_of_another_size_or_unreadable() {
        let d = tmp("find");
        assert_eq!(find(&d.join("none.srm"), 8), Found::Missing);
        std::fs::write(d.join("a.srm"), [1u8; 8]).unwrap();
        assert_eq!(find(&d.join("a.srm"), 8), Found::Exact(vec![1; 8]));
        assert_eq!(find(&d.join("a.srm"), 16), Found::OtherSize(vec![1; 8]));
        std::fs::create_dir(d.join("dir.srm")).unwrap();
        assert!(matches!(find(&d.join("dir.srm"), 8), Found::Unreadable(_)));
        let big = d.join("big.srm");
        File::create(&big).unwrap().set_len(MAX_SAVE_FILE + 1).unwrap();
        assert!(matches!(find(&big, 8), Found::Unreadable(_)));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_thumbnail_comes_back_as_it_was_written() {
        let d = tmp("thumb");
        let fr = Frame { w: 3, h: 2, px: vec![0xff0000, 0x00ff00, 0x0000ff, 0x123456, 0xffffff, 0] };
        write_thumb(&d.join("t.png"), &fr).unwrap();
        let back = read_thumb(&d.join("t.png")).unwrap();
        assert_eq!((back.w, back.h, back.px), (3, 2, fr.px));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A big picture is decoded into at most 256 x 256 pixels (nearest pixel), a file over 512 KiB not at all.
    #[test]
    fn a_big_thumbnail_is_decoded_small_and_an_oversized_file_not_at_all() {
        let d = tmp("thumb-big");
        let (w, h) = (640usize, 480usize);
        let px: Vec<u32> = (0..w * h).map(|i| ((i % w) as u32 & 0xff) << 16 | ((i / w) as u32 & 0xff)).collect();
        write_thumb(&d.join("big.png"), &Frame { w, h, px: px.clone() }).unwrap();
        let back = read_thumb(&d.join("big.png")).unwrap();
        assert_eq!((back.w, back.h), (256, 192));
        assert!(back.px.len() * 4 <= 256 << 10);
        for (ox, oy) in [(0, 0), (255, 191), (100, 50)] {
            let (sx, sy) = (ox * w / 256, oy * h / 192);
            assert_eq!(back.px[oy * 256 + ox], px[sy * w + sx], "({ox}, {oy})");
        }
        let junk = d.join("huge.png");
        let mut bytes = std::fs::read(d.join("big.png")).unwrap();
        bytes.resize((MAX_THUMB_FILE + 1) as usize, 0);
        std::fs::write(&junk, bytes).unwrap();
        assert!(read_thumb(&junk).is_none());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
