//! **Shelf props** (Settings → Look → Cozy extras → Shelf props): the player's own little pictures, figurines or
//! collectibles drawn as transparent PNG files, standing on the shelves of the Shelf and the Cabinet looks after the
//! cases and what the player earned (`room_props::deco_for`). pocket-ui ships none of them: only what the player puts
//! into a `shelf-props` folder is shown.
//!
//! - Where: `<roms>/pocket-ui/shelf-props` inside each configured games folder first (`dirs`, `current_dirs`: beside
//!   `bios` on Linux handhelds and inside each direct-storage ROMs root registered via `hostsys::set_games_roots` on
//!   Android), plus `/storage/pocket-ui/shelf-props` on Linux for SSH users, then the legacy `<roms>/shelf-props` and
//!   `<data>/shelf-props` folders as silent fallbacks. Identical filenames (case-insensitively) keep the highest-priority
//!   folder's copy without duplicates.
//! - What is read: up to [`MAX_FILES`] `.png` files in name order, each at most [`MAX_BYTES`] on the card and at most
//!   [`MAX_SIDE`] pixels a side and [`MAX_PIXELS`] in all. Symlinked folders and files are refused, each file is read
//!   bounded directly from its open descriptor, and the PNG decoder runs with a strict memory cap ([`MAX_DECODER_BYTES`])
//!   and ignored text/iCCP chunks so a small crafted PNG cannot expand huge metadata. A file that isn't a PNG, is cut
//!   short or can't be decoded, or has no visible pixel is left out without a word. Nothing here panics on a file's content.
//! - When: once in the background at the start and again when the extra is switched on (`load_in_background`), never
//!   on the UI thread; the shelves show the props from the next picture made after the read.
//! - How they stand: the clear border is cut off, so the lowest visible row stands on the board. Each is drawn at a
//!   whole number of screen pixels a picture pixel (or every n-th pixel for a big one), so pixel art stays crisp and keeps
//!   its shape: as large as fits a built-in figurine's height and a share of the shelf's room ([`fit`]). Each shelf shows
//!   up to [`PER_SHELF`], a different pair on each shelf (`for_shelf`); whatever doesn't fit whole after the cases is left
//!   out (`room_deco::place`), so a prop never stands over a case or is cut at the shelf's end.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use crate::cabinet_art::Pic;

/// The tidy non-ROM subfolder inside a games folder (`<roms>/pocket-ui/`).
pub const POCKET_UI_DIR: &str = "pocket-ui";
/// The folder's name, inside `<roms>/pocket-ui/` and in the legacy `<roms>/` and `<data>/` locations.
pub const DIR: &str = "shelf-props";
/// Linux SSH location for shelf props on the storage partition.
#[cfg(target_os = "linux")]
pub const SSH_DIR: &str = "/storage/pocket-ui/shelf-props";
/// The most files read; the rest are left out (in name order).
pub const MAX_FILES: usize = 8;
/// The largest file read, in bytes (1 MiB).
pub const MAX_BYTES: u64 = 1 << 20;
/// The largest internal allocation allowed to the PNG decoder for one prop (256 KiB).
pub const MAX_DECODER_BYTES: usize = 256 * 1024;
/// The longest side read, in pixels.
pub const MAX_SIDE: u32 = 256;
/// The most pixels in all (256 x 256): a prop decoded is at most 256 KiB.
pub const MAX_PIXELS: u32 = 256 * 256;
/// The most props on one shelf.
pub const PER_SHELF: usize = 2;

/// One prop as read: its visible part (the clear border cut off) at one picture pixel a pixel, and its file's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prop {
    pub name: String,
    pub w: i32,
    pub h: i32,
    /// 0xAARRGGBB, clear pixels 0 (`system_art::decode`: half-clear counts as clear, so edges stay crisp).
    pub px: Vec<u32>,
}

/// The folders read, in priority order: `<roms>/pocket-ui/shelf-props`, then the legacy `<roms>/shelf-props` beside
/// `bios`, then `<data>/shelf-props`.
pub fn dirs(data_dir: &Path, bios_dir: &Path) -> Vec<PathBuf> {
    dirs_for(data_dir, bios_dir, None)
}

/// The folders read, in priority order: `<root>/pocket-ui/shelf-props` inside each configured games folder in
/// `games_roots` (Android's ROMs roots) or beside `bios_dir` when `games_roots` is `None` (Linux handhelds and
/// `POCKETUI_BIOS`), then the legacy `<root>/shelf-props` folders, then `<data>/shelf-props`. Duplicate paths are
/// omitted.
pub fn dirs_for(data_dir: &Path, bios_dir: &Path, games_roots: Option<&[PathBuf]>) -> Vec<PathBuf> {
    dirs_with_ssh(data_dir, bios_dir, games_roots, None)
}

/// [`dirs_for`] with an optional Linux SSH directory inserted after the primary `<roms>/pocket-ui/shelf-props` folders
/// and before the legacy fallbacks.
pub(crate) fn dirs_with_ssh(
    data_dir: &Path,
    bios_dir: &Path,
    games_roots: Option<&[PathBuf]>,
    ssh_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut push = |dir: PathBuf| {
        if !dir.as_os_str().is_empty() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    };
    let roots: Vec<PathBuf> = match games_roots {
        Some(roots) => roots.iter().filter(|r| !r.as_os_str().is_empty()).cloned().collect(),
        None => bios_dir.parent().filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf).into_iter().collect(),
    };
    // Primary tidy locations first.
    for root in &roots {
        push(root.join(POCKET_UI_DIR).join(DIR));
    }
    // Optional Linux SSH folder.
    if let Some(ssh) = ssh_dir {
        push(ssh.to_path_buf());
    }
    // Legacy locations kept as silent fallbacks.
    for root in &roots {
        push(root.join(DIR));
    }
    push(data_dir.join(DIR));
    dirs
}

/// The folders read for the running device: `<roms>/pocket-ui/shelf-props` in every configured games folder
/// (`hostsys::games_roots_now` on Android, or `hostsys::bios_dir()`'s parent on Linux / with `POCKETUI_BIOS`),
/// `/storage/pocket-ui/shelf-props` on Linux for SSH users, then the legacy `shelf-props` folders beside `bios` and in
/// `data_dir`.
pub fn current_dirs(data_dir: &Path) -> Vec<PathBuf> {
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    {
        let roots = crate::hostsys::games_roots_now();
        #[cfg(target_os = "linux")]
        let ssh = if roots.is_none() { Some(Path::new(SSH_DIR)) } else { None };
        #[cfg(not(target_os = "linux"))]
        let ssh: Option<&Path> = None;
        dirs_with_ssh(data_dir, &crate::hostsys::bios_dir(), roots.as_deref(), ssh)
    }
    #[cfg(all(target_os = "android", not(feature = "handheld")))]
    {
        vec![data_dir.join(DIR)]
    }
}

/// Makes `<data>/shelf-props`, so a player who opens the card on a computer sees where props go. A card that can't be
/// written just has no folder.
pub fn make_dir(data_dir: &Path) {
    let _ = std::fs::create_dir_all(data_dir.join(DIR));
}

/// A PNG's width and height from its header (the signature and the IHDR chunk, the first 24 bytes); None when the bytes
/// are not a PNG's start.
pub fn png_size(head: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    if head.len() < 24 || head[..8] != SIGNATURE || &head[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(head[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(head[20..24].try_into().ok()?);
    Some((w, h))
}

/// Whether a picture of `w` x `h` is within the caps.
pub fn size_ok(w: u32, h: u32) -> bool {
    w > 0 && h > 0 && w <= MAX_SIDE && h <= MAX_SIDE && w.saturating_mul(h) <= MAX_PIXELS
}

/// Bounded PNG reader for a shelf prop: strict decoder memory cap and ignored text/iCCP chunks.
fn png_reader(bytes: &[u8]) -> Option<png::Reader<std::io::Cursor<&[u8]>>> {
    crate::image::png_reader_with_limits(std::io::Cursor::new(bytes), MAX_DECODER_BYTES)
}

/// The prop in `bytes` (a PNG file's content) named `name`, or None: too big on the card or in pixels, not a PNG,
/// damaged, or nothing visible in it.
pub fn decode(name: &str, bytes: &[u8]) -> Option<Prop> {
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let (w, h) = png_size(bytes)?;
    if !size_ok(w, h) {
        return None;
    }
    // Bounded decoder: strict internal limit and ignored text/iCCP chunks prevent crafted small PNGs from expanding
    // huge metadata payloads. The catch keeps a decoder fault on a strange file from taking the shelf down with it.
    let sprite = std::panic::catch_unwind(|| {
        let reader = png_reader(bytes)?;
        let info = reader.info();
        if info.width != w || info.height != h || reader.output_buffer_size() > (MAX_PIXELS as usize) * 4 {
            return None;
        }
        crate::system_art::decode_reader(reader)
    })
    .ok()
    .flatten()?;
    if sprite.w != w || sprite.h != h || sprite.px.len() != (w * h) as usize {
        return None;
    }
    trimmed(name, sprite.w as i32, sprite.h as i32, &sprite.px)
}

/// The visible part of a `w` x `h` picture: the rows and columns between its first and last visible pixel.
fn trimmed(name: &str, w: i32, h: i32, px: &[u32]) -> Option<Prop> {
    let seen = |x: i32, y: i32| px[(y * w + x) as usize] >> 24 != 0;
    let rows: Vec<i32> = (0..h).filter(|&y| (0..w).any(|x| seen(x, y))).collect();
    let cols: Vec<i32> = (0..w).filter(|&x| (0..h).any(|y| seen(x, y))).collect();
    let (&y0, &y1, &x0, &x1) = (rows.first()?, rows.last()?, cols.first()?, cols.last()?);
    let (tw, th) = (x1 - x0 + 1, y1 - y0 + 1);
    let mut out = Vec::with_capacity((tw * th) as usize);
    for y in y0..=y1 {
        out.extend_from_slice(&px[(y * w + x0) as usize..(y * w + x1 + 1) as usize]);
    }
    Some(Prop { name: name.to_string(), w: tw, h: th, px: out })
}

/// Opens `name` directly inside the pinned non-symlink directory descriptor `dir_fd` on Unix (refusing symlinks via
/// `O_NOFOLLOW`, non-blocking so a FIFO never stalls, and immune to swapping `shelf-props` for a symlink mid-scan),
/// checks its open descriptor (`is_file()` and `len() <= MAX_BYTES`), and reads at most `MAX_BYTES` bytes.
#[cfg(unix)]
fn read_file_in_dir(dir_fd: &std::fs::File, name: &std::ffi::OsStr) -> Option<Vec<u8>> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::io::{AsRawFd, FromRawFd};
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.contains(&b'/') {
        return None;
    }
    let cname = CString::new(bytes).ok()?;
    let fd = unsafe {
        libc::openat(
            dir_fd.as_raw_fd(),
            cname.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return None;
    }
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    read_limited(file, meta.len() as usize)
}

/// Opens `path` through its pinned non-symlink parent descriptor on Unix (refusing symlinks on both folder and file,
/// non-blocking so a FIFO never stalls), checks its open descriptor (`is_file()` and `len() <= MAX_BYTES`), and reads
/// at most `MAX_BYTES` bytes.
#[cfg(any(not(unix), test))]
fn read_file_bounded(path: &Path) -> Option<Vec<u8>> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let dir = path.parent()?;
        let name = path.file_name()?;
        let dir_fd = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(dir)
            .ok()?;
        read_file_in_dir(&dir_fd, name)
    }
    #[cfg(not(unix))]
    {
        let file = std::fs::OpenOptions::new().read(true).open(path).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.len() > MAX_BYTES {
            return None;
        }
        read_limited(file, meta.len() as usize)
    }
}

/// Reads from `r`, returning `None` if it yields more than `MAX_BYTES` bytes without allocating past `MAX_BYTES + 1`.
fn read_limited<R: std::io::Read>(r: R, hint: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut buf = Vec::with_capacity(hint.min(MAX_BYTES as usize));
    if r.take(MAX_BYTES + 1).read_to_end(&mut buf).is_err() || buf.len() as u64 > MAX_BYTES {
        return None;
    }
    Some(buf)
}

/// Opens `dir` as a pinned non-symlink directory descriptor on Unix. When `dir` ends with `pocket-ui/shelf-props`,
/// opens `pocket-ui` with `O_NOFOLLOW` first and then `openat("shelf-props", O_NOFOLLOW)` so neither component can
/// traverse a symlink.
#[cfg(unix)]
fn open_prop_dir(dir: &Path) -> Option<std::fs::File> {
    use std::ffi::{CString, OsStr};
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::{AsRawFd, FromRawFd};

    if dir.file_name() == Some(OsStr::new(DIR))
        && dir.parent().and_then(|p| p.file_name()) == Some(OsStr::new(POCKET_UI_DIR))
    {
        let parent = dir.parent()?;
        let parent_fd = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(parent)
            .ok()?;
        let cname = CString::new(DIR.as_bytes()).ok()?;
        // SAFETY: parent_fd is an open directory FD; O_DIRECTORY | O_NOFOLLOW refuses symlinked `shelf-props`.
        let fd = unsafe {
            libc::openat(
                parent_fd.as_raw_fd(),
                cname.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return None;
        }
        // SAFETY: fd is a newly opened owned descriptor.
        return Some(unsafe { std::fs::File::from_raw_fd(fd) });
    }

    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(dir)
        .ok()
}

/// Lists `.png` candidate entry names directly from the pinned directory descriptor `dir_fd`, sorted by name.
#[cfg(unix)]
fn list_png_names_in_dir(dir_fd: &std::fs::File) -> Option<Vec<(String, std::ffi::OsString)>> {
    use std::ffi::{CStr, OsString};
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::io::AsRawFd;

    // SAFETY: dup clones dir_fd so fdopendir/closedir owns its own descriptor without closing dir_fd.
    let dup_fd = unsafe { libc::fcntl(dir_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if dup_fd < 0 {
        return None;
    }
    // SAFETY: dup_fd is a valid open directory descriptor owned exclusively by this call.
    let raw_dir = unsafe { libc::fdopendir(dup_fd) };
    if raw_dir.is_null() {
        // SAFETY: fdopendir failed so dup_fd is still owned by us.
        unsafe { libc::close(dup_fd) };
        return None;
    }
    // Reset offset in case the open file description was previously read.
    unsafe { libc::rewinddir(raw_dir) };
    let mut files = Vec::new();
    loop {
        // SAFETY: raw_dir is a valid DIR* stream.
        let entry = unsafe { libc::readdir(raw_dir) };
        if entry.is_null() {
            break;
        }
        // SAFETY: d_name is NUL-terminated within the dirent buffer returned by readdir.
        let raw_bytes = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()).to_bytes().to_vec() };
        if raw_bytes == b"." || raw_bytes == b".." {
            continue;
        }
        let raw = OsString::from_vec(raw_bytes);
        let name = raw.to_string_lossy().into_owned();
        let png = Path::new(&name).extension().is_some_and(|x| x.eq_ignore_ascii_case("png"));
        // Files a Mac leaves on the card ("._figure.png") are not pictures.
        if png && !name.starts_with('.') {
            files.push((name, raw));
        }
    }
    // SAFETY: closes both raw_dir and dup_fd.
    unsafe { libc::closedir(raw_dir) };
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Some(files)
}

/// The props in `dirs`: the `.png` files of each folder in name order (the first folder's first), at most
/// [`MAX_FILES`] read, each one checked by [`decode`]. Identical filenames (case-insensitively) keep the first
/// folder's valid prop without duplicates. A missing folder, a symlinked folder (including a symlinked `pocket-ui`
/// parent) or file, a file that can't be read or one over a cap is passed over.
pub fn scan(dirs: &[PathBuf]) -> Vec<Prop> {
    let mut out = Vec::new();
    let mut seen_names = std::collections::HashSet::new();
    for dir in dirs {
        #[cfg(unix)]
        let (dir_fd, files) = {
            let Some(fd) = open_prop_dir(dir) else { continue };
            let Some(files) = list_png_names_in_dir(&fd) else { continue };
            (fd, files)
        };
        #[cfg(not(unix))]
        let files: Vec<(String, std::ffi::OsString, PathBuf)> = {
            let Ok(dir_meta) = std::fs::symlink_metadata(dir) else { continue };
            if !dir_meta.file_type().is_dir() {
                continue;
            }
            if dir.file_name() == Some(std::ffi::OsStr::new(DIR))
                && dir.parent().and_then(|p| p.file_name()) == Some(std::ffi::OsStr::new(POCKET_UI_DIR))
            {
                if dir.parent().and_then(|p| std::fs::symlink_metadata(p).ok()).is_some_and(|m| m.file_type().is_symlink()) {
                    continue;
                }
            }
            let Ok(list) = std::fs::read_dir(dir) else { continue };
            let mut files: Vec<(String, std::ffi::OsString, PathBuf)> = list
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .filter_map(|e| {
                    let raw = e.file_name();
                    let name = raw.to_string_lossy().into_owned();
                    let png = Path::new(&name).extension().is_some_and(|x| x.eq_ignore_ascii_case("png"));
                    (png && !name.starts_with('.')).then(|| (name, raw, e.path()))
                })
                .collect();
            files.sort_by(|a, b| a.0.cmp(&b.0));
            files
        };
        #[cfg(unix)]
        for (name, raw) in files {
            if out.len() >= MAX_FILES {
                return out;
            }
            let key = name.to_lowercase();
            if seen_names.contains(&key) {
                continue;
            }
            if let Some(p) = read_file_in_dir(&dir_fd, &raw).and_then(|b| decode(&name, &b)) {
                seen_names.insert(key);
                out.push(p);
            }
        }
        #[cfg(not(unix))]
        for (name, _raw, path) in files {
            if out.len() >= MAX_FILES {
                return out;
            }
            let key = name.to_lowercase();
            if seen_names.contains(&key) {
                continue;
            }
            if let Some(p) = read_file_bounded(&path).and_then(|b| decode(&name, &b)) {
                seen_names.insert(key);
                out.push(p);
            }
        }
    }
    out
}

/// The scale a prop `w` x `h` is drawn at to fit `max_w` x `max_h`: `(k, 1)` is k screen pixels a picture pixel, as
/// large as fits; `(1, n)` keeps every n-th pixel, for a picture larger than the box. Whole numbers only, so pixel art
/// stays crisp and the prop keeps its shape. None when nothing fits (a box under one pixel).
pub fn fit(w: i32, h: i32, max_w: i32, max_h: i32) -> Option<(i32, i32)> {
    if w <= 0 || h <= 0 || max_w <= 0 || max_h <= 0 {
        return None;
    }
    let k = (max_w / w).min(max_h / h);
    if k >= 1 {
        return Some((k, 1));
    }
    let n = ((w + max_w - 1) / max_w).max((h + max_h - 1) / max_h);
    Some((1, n))
}

/// `prop` at the scale `fit` gives for `max_w` x `max_h`: each picture pixel a k x k block, or every n-th pixel.
pub fn pic(prop: &Prop, max_w: i32, max_h: i32) -> Option<Pic> {
    let (k, n) = fit(prop.w, prop.h, max_w, max_h)?;
    let (w, h) = (prop.w * k / n, prop.h * k / n);
    if w <= 0 || h <= 0 {
        return None;
    }
    let mut px = vec![0u32; (w * h) as usize];
    for y in 0..h {
        let sy = y * n / k;
        for x in 0..w {
            px[(y * w + x) as usize] = prop.px[(sy * prop.w + x * n / k) as usize];
        }
    }
    Some(Pic::of(w, h, px))
}

/// Which of `count` props a shelf with the number `seed` shows (`PER_SHELF` at most, each once): neighbouring
/// shelves start at different props, so the player's set spreads over the Cabinet.
pub fn for_shelf(seed: u32, count: usize) -> Vec<usize> {
    if count == 0 {
        return Vec::new();
    }
    let start = (seed.wrapping_mul(2_654_435_761) >> 7) as usize % count;
    (0..PER_SHELF.min(count)).map(|i| (start + i) % count).collect()
}

/// The props as last read (None before the first read has finished), and a number that changes with every read that
/// made the shelf look different (for the caches of shelf pictures). Under one lock, so they always belong together.
#[derive(Default)]
struct Kept {
    props: Option<Arc<Vec<Prop>>>,
    generation: u64,
}

impl Kept {
    const fn new() -> Kept {
        Kept { props: None, generation: 0 }
    }

    /// Keeps `props`; true when the shelf looks different. A first read that found nothing changes nothing: the
    /// shelves were made without props already.
    fn keep(&mut self, props: Vec<Prop>) -> bool {
        let before = self.props.as_deref().map_or(&[][..], Vec::as_slice);
        if before == props.as_slice() {
            return false;
        }
        self.props = Some(Arc::new(props));
        self.generation += 1;
        true
    }
}

static KEPT: Mutex<Kept> = Mutex::new(Kept::new());

/// The props and the number that belongs to them, taken together.
struct Read {
    props: Arc<Vec<Prop>>,
    generation: u64,
}

fn read(kept: &Mutex<Kept>) -> Read {
    let read = {
        let kept = kept.lock().unwrap_or_else(|e| e.into_inner());
        Read { props: kept.props.clone().unwrap_or_default(), generation: kept.generation }
    };
    #[cfg(test)]
    tests::handed_out();
    read
}

/// Whether no prop was read so far (none before the first read has finished): the hint in Settings.
pub fn is_empty() -> bool {
    read(&KEPT).props.is_empty()
}

/// Changes with every finished read that found a different set.
pub fn generation() -> u64 {
    read(&KEPT).generation
}

/// The props as drawn, per (prop, largest width, largest height, number of the read they came from), made once.
#[derive(Default)]
pub struct Pics(HashMap<(usize, i32, i32, u64), Rc<Pic>>);

impl Pics {
    /// The pictures for the shelf with the number `seed` ([`for_shelf`]), each as large as fits `max_w` x `max_h` at a
    /// whole scale ([`pic`]).
    pub fn on_shelf(&mut self, seed: u32, max_w: i32, max_h: i32) -> Vec<Rc<Pic>> {
        self.on_shelf_of(&KEPT, seed, max_w, max_h)
    }

    /// Props and number come from one [`read`]: a set that arrives in between never has its number on older pictures,
    /// which would stay in here.
    fn on_shelf_of(&mut self, kept: &Mutex<Kept>, seed: u32, max_w: i32, max_h: i32) -> Vec<Rc<Pic>> {
        let Read { props, generation } = read(kept);
        for_shelf(seed, props.len())
            .into_iter()
            .filter_map(|i| {
                let key = (i, max_w, max_h, generation);
                if let Some(p) = self.0.get(&key) {
                    return Some(p.clone());
                }
                let made = Rc::new(pic(&props[i], max_w, max_h)?);
                if self.0.len() > 32 {
                    self.0.clear();
                }
                self.0.insert(key, made.clone());
                Some(made)
            })
            .collect()
    }
}

/// Keeps `props` as the ones read; `true` when the shelf looks different from before.
fn keep(props: Vec<Prop>) -> bool {
    KEPT.lock().unwrap_or_else(|e| e.into_inner()).keep(props)
}

/// Reads `dirs` on a thread of its own and keeps what it found; `done` is called when the set changed (the app asks
/// for a frame then).
pub fn load_in_background(dirs: Vec<PathBuf>, done: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name("shelf-props".into()).spawn(move || {
        if keep(scan(&dirs)) {
            done();
        }
    });
}

/// Resolves `current_dirs(data_dir)`, scans them and updates the loaded set; `true` when the set changed. On this
/// thread: what [`load_for_data_dir`] runs on its own (a snapshot reads them before its picture).
pub fn reload_from(data_dir: &Path) -> bool {
    keep(scan(&current_dirs(data_dir)))
}

/// Resolves the device's `shelf-props` folders ([`current_dirs`]) and scans them off the UI thread; `done` is called
/// when the loaded set changed.
pub fn load_for_data_dir(data_dir: PathBuf, done: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name("shelf-props".into()).spawn(move || {
        if reload_from(&data_dir) {
            done();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    thread_local! {
        /// Runs once, on this thread, when props were handed out and the lock is free again.
        static HANDED_OUT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn handed_out() {
        if let Some(then) = HANDED_OUT.with(|h| h.borrow_mut().take()) {
            then();
        }
    }

    fn block(name: &str, colour: u32) -> Prop {
        Prop { name: name.into(), w: 4, h: 4, px: vec![colour; 16] }
    }

    #[test]
    fn a_first_read_that_found_nothing_changes_nothing() {
        let (red, blue) = (block("a.png", 0xffff_0000), block("a.png", 0xff00_00ff));
        let kept = Mutex::new(Kept::new());
        let mut last = 0;
        for (step, set, changes) in [
            ("nothing found at the start", vec![], false),
            ("a first picture", vec![red.clone()], true),
            ("the same again", vec![red.clone()], false),
            ("other pixels under the same name", vec![blue], true),
            ("the last one taken away", vec![], true),
            ("still nothing", vec![], false),
        ] {
            assert_eq!(kept.lock().unwrap().keep(set.clone()), changes, "{step}");
            let now = read(&kept);
            assert_eq!(*now.props, set, "{step}: the number comes with its set");
            assert_eq!(now.generation, last + u64::from(changes), "{step}");
            last = now.generation;
        }
        assert_eq!(last, 3);
    }

    /// A new set that arrives between taking the props and keeping their picture: this picture may still show the old
    /// ones, the next one never does.
    #[test]
    fn a_set_that_comes_while_a_picture_is_made_shows_next() {
        const MAGENTA: u32 = 0xffff_00ff;
        const CYAN: u32 = 0xff00_ffff;
        let kept: &'static Mutex<Kept> = Box::leak(Box::new(Mutex::new(Kept::new())));
        assert!(kept.lock().unwrap().keep(vec![block("a.png", MAGENTA)]));
        HANDED_OUT.with(|h| {
            *h.borrow_mut() = Some(Box::new(move || {
                assert!(kept.try_lock().expect("the lock is free").keep(vec![block("a.png", CYAN)]));
            }))
        });
        let mut pics = Pics::default();
        let mut colours = || {
            let made = pics.on_shelf_of(kept, 7, 8, 8);
            assert_eq!(made.len(), 1);
            assert_eq!((made[0].w, made[0].h), (8, 8));
            let mut seen: Vec<u32> = made[0].px.iter().copied().filter(|c| c >> 24 != 0).map(|c| c | 0xff00_0000).collect();
            seen.sort_unstable();
            seen.dedup();
            seen
        };
        assert_eq!(colours(), [MAGENTA], "the set as it was when the picture was begun");
        assert_eq!(colours(), [CYAN], "the new set with the next picture");
        assert_eq!(colours(), [CYAN], "and from the cache");
    }

    /// A small test sprite drawn here (no third-party art): a little potted plant-like figure, 12 x 16, in a clear
    /// 16 x 20 picture so the trim has something to cut.
    pub(crate) fn sprite_png() -> Vec<u8> {
        let (w, h) = (16u32, 20u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        let mut put = |x: u32, y: u32, c: u32| {
            let i = ((y * w + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(&[(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]);
        };
        for y in 2..18 {
            for x in 2..14 {
                let c = if y >= 12 { 0xb0603a } else if (x + y) % 3 == 0 { 0x3f8a4a } else { 0x5fb35a };
                put(x, y, c);
            }
        }
        encode(w, h, &rgba)
    }

    pub(crate) fn encode(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(rgba).unwrap();
        }
        out
    }

    #[test]
    fn a_prop_is_read_trimmed_to_what_is_seen() {
        let p = decode("plant.png", &sprite_png()).expect("a small clear PNG is a prop");
        assert_eq!((p.w, p.h), (12, 16), "the clear border is cut off, so its foot stands on the board");
        assert!(p.px[0] >> 24 != 0 && p.px[p.px.len() - 1] >> 24 != 0);
    }

    /// Files a player may copy by mistake are left out, never a crash: not a PNG, cut short, a PNG too large in pixels
    /// (read from its header before decoding), a file over 1 MiB, a picture with nothing visible.
    #[test]
    fn wrong_damaged_or_oversized_files_are_left_out() {
        let good = sprite_png();
        assert!(decode("a.png", b"not a picture at all").is_none());
        assert!(decode("a.png", &good[..good.len() / 2]).is_none(), "cut short");
        let mut broken = good.clone();
        for b in broken.iter_mut().skip(40).step_by(7) {
            *b ^= 0x5a;
        }
        assert!(decode("a.png", &broken).is_none(), "damaged inside");
        // A header that says 30000 x 30000: refused before any memory is taken for it.
        let mut huge = good.clone();
        huge[16..20].copy_from_slice(&30_000u32.to_be_bytes());
        huge[20..24].copy_from_slice(&30_000u32.to_be_bytes());
        assert!(decode("a.png", &huge).is_none());
        assert!(!size_ok(257, 10) && !size_ok(10, 257) && size_ok(256, 256) && !size_ok(0, 5));
        let wide = encode(300, 2, &vec![255u8; 300 * 2 * 4]);
        assert!(decode("a.png", &wide).is_none(), "over the side cap");
        let clear = encode(8, 8, &[0u8; 8 * 8 * 4]);
        assert!(decode("a.png", &clear).is_none(), "nothing to see");
        let mut big = good.clone();
        big.resize(MAX_BYTES as usize + 1, 0);
        assert!(decode("a.png", &big).is_none(), "over 1 MiB");
    }

    #[test]
    fn the_folders_are_read_in_name_order_up_to_the_cap_and_nothing_else() {
        let root = TestDir::new("shelf-props-scan");
        let (data, games) = (root.join("data"), root.join("roms"));
        make_dir(&data);
        std::fs::create_dir_all(games.join("bios")).unwrap();
        std::fs::create_dir_all(games.join(DIR)).unwrap();
        let ds = dirs(&data, &games.join("bios"));
        assert_eq!(ds, vec![games.join(POCKET_UI_DIR).join(DIR), games.join(DIR), data.join(DIR)]);
        let png = sprite_png();
        std::fs::create_dir_all(games.join(POCKET_UI_DIR).join(DIR)).unwrap();
        std::fs::write(games.join(POCKET_UI_DIR).join(DIR).join("b.png"), &png).unwrap();
        std::fs::write(games.join(POCKET_UI_DIR).join(DIR).join("A.PNG"), &png).unwrap();
        std::fs::write(games.join(POCKET_UI_DIR).join(DIR).join("._b.png"), &png).unwrap();
        std::fs::write(games.join(POCKET_UI_DIR).join(DIR).join("notes.txt"), b"hi").unwrap();
        std::fs::write(games.join(POCKET_UI_DIR).join(DIR).join("broken.png"), b"\x89PNG").unwrap();
        std::fs::create_dir_all(games.join(POCKET_UI_DIR).join(DIR).join("folder.png")).unwrap();
        for i in 0..10 {
            std::fs::write(games.join(DIR).join(format!("z{i}.png")), &png).unwrap();
        }
        let got: Vec<String> = scan(&ds).into_iter().map(|p| p.name).collect();
        assert_eq!(got.len(), MAX_FILES);
        assert_eq!(&got[..3], ["A.PNG", "b.png", "z0.png"]);
        assert!(scan(&[root.join("missing")]).is_empty());
    }

    #[test]
    fn props_scale_by_whole_numbers_and_keep_their_shape() {
        assert_eq!(fit(16, 32, 200, 72), Some((2, 1)), "small pixel art grows by whole pixels");
        assert_eq!(fit(200, 200, 100, 72), Some((1, 3)), "a big picture keeps every third pixel");
        assert_eq!(fit(10, 10, 0, 72), None);
        let p = decode("plant.png", &sprite_png()).unwrap();
        let big = pic(&p, 400, 70).unwrap();
        assert_eq!((big.w, big.h), (p.w * 4, p.h * 4));
        // Each picture pixel is a 4 x 4 block: crisp.
        for y in 0..4 {
            for x in 0..4 {
                assert_eq!(big.px[(y * big.w + x) as usize], p.px[0]);
            }
        }
        let small = pic(&p, 400, 6).unwrap();
        assert_eq!((small.w, small.h), (p.w / 3, p.h / 3), "every third pixel: smaller, the same shape");
    }

    #[test]
    fn each_shelf_shows_a_few_and_shelves_differ() {
        assert!(for_shelf(5, 0).is_empty());
        assert_eq!(for_shelf(5, 1), vec![0]);
        for seed in 0..50 {
            let got = for_shelf(seed, 5);
            assert_eq!(got.len(), PER_SHELF);
            assert!(got[0] != got[1] && got.iter().all(|i| *i < 5));
        }
        let firsts: std::collections::BTreeSet<_> = (0..20).map(|s| for_shelf(s, 5)[0]).collect();
        assert!(firsts.len() >= 3, "the set spreads over the shelves: {firsts:?}");
    }

    /// Inserts a valid CRC-checked PNG chunk right after IHDR (byte 33).
    fn inject_chunk(png: &[u8], kind: [u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(png.len() + payload.len() + 12);
        out.extend_from_slice(&png[..33]);
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(&kind);
        out.extend_from_slice(payload);
        let mut crc = crc32fast::Hasher::new();
        crc.update(&kind);
        crc.update(payload);
        out.extend_from_slice(&crc.finalize().to_be_bytes());
        out.extend_from_slice(&png[33..]);
        out
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_folder_and_symlinked_file_are_refused() {
        use std::os::unix::fs::symlink;

        let root = TestDir::new("shelf-props-symlinks");
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let secret = outside.join("secret.png");
        let png = sprite_png();
        std::fs::write(&secret, &png).unwrap();

        // A symlinked `shelf-props` folder must not be traversed.
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let linked_dir = data.join(DIR);
        symlink(&outside, &linked_dir).unwrap();
        assert!(scan(&[linked_dir]).is_empty(), "a symlinked shelf-props folder is refused");

        // Inside a real folder, a symlinked PNG is skipped both during scanning and on direct open (TOCTOU swap).
        let real_dir = root.join("roms").join(DIR);
        std::fs::create_dir_all(&real_dir).unwrap();
        let linked_file = real_dir.join("escape.png");
        let real_file = real_dir.join("plant.png");
        symlink(&secret, &linked_file).unwrap();
        std::fs::write(&real_file, &png).unwrap();

        assert!(read_file_bounded(&linked_file).is_none(), "O_NOFOLLOW refuses a symlinked file on open");
        assert!(read_file_bounded(&real_file).is_some(), "a regular file opens cleanly");
        let got: Vec<String> = scan(&[real_dir]).into_iter().map(|p| p.name).collect();
        assert_eq!(got, vec!["plant.png"]);
    }

    #[test]
    fn oversized_files_bounded_reads_and_decoder_limits_reject_crafted_pngs() {
        struct CountingRepeat {
            byte: u8,
            read: usize,
        }
        impl std::io::Read for CountingRepeat {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = buf.len().min(4096);
                buf[..n].fill(self.byte);
                self.read += n;
                Ok(n)
            }
        }

        // Bounded stream read never consumes past MAX_BYTES + 1 even if the source never ends.
        let mut infinite = CountingRepeat { byte: b'A', read: 0 };
        assert!(read_limited(&mut infinite, 0).is_none(), "stream over MAX_BYTES is refused");
        assert_eq!(infinite.read as u64, MAX_BYTES + 1, "read stops immediately at MAX_BYTES + 1");

        // On-disk file over MAX_BYTES is rejected before decoding while a normal sibling still loads.
        let root = TestDir::new("shelf-props-limits");
        let dir = root.join(DIR);
        std::fs::create_dir_all(&dir).unwrap();
        let good = sprite_png();
        let mut huge_file = good.clone();
        huge_file.resize(MAX_BYTES as usize + 1, 0);
        let huge_path = dir.join("huge.png");
        std::fs::write(&huge_path, &huge_file).unwrap();
        std::fs::write(dir.join("good.png"), &good).unwrap();
        assert!(read_file_bounded(&huge_path).is_none(), "file over MAX_BYTES is rejected by FD metadata");
        let scanned: Vec<String> = scan(&[dir]).into_iter().map(|p| p.name).collect();
        assert_eq!(scanned, vec!["good.png"]);

        // Decoder limit: a PNG smaller than MAX_BYTES carrying a chunk larger than MAX_DECODER_BYTES is rejected.
        let big_chunk = vec![b'x'; MAX_DECODER_BYTES + 64 * 1024];
        let crafted = inject_chunk(&good, *b"prOp", &big_chunk);
        assert!((crafted.len() as u64) <= MAX_BYTES, "file size stays under MAX_BYTES");
        assert!(decode("bigchunk.png", &crafted).is_none(), "decoder memory cap rejects oversized chunk");

        // Small crafted PNG with a 10 MiB compressed iCCP bomb plus a tEXt chunk: both are ignored without inflating.
        let compressed_bomb = miniz_oxide::deflate::compress_to_vec_zlib(&vec![0u8; 10 * 1024 * 1024], 9);
        let mut iccp = b"bomb\0\0".to_vec();
        iccp.extend_from_slice(&compressed_bomb);
        let with_iccp = inject_chunk(&good, *b"iCCP", &iccp);
        let with_iccp_and_text = inject_chunk(&with_iccp, *b"tEXt", b"Comment\0payload");
        assert!(with_iccp_and_text.len() < 64 * 1024, "compressed iCCP bomb file is small: {}", with_iccp_and_text.len());
        let reader = png_reader(&with_iccp_and_text).expect("valid PNG with ignored iCCP/tEXt still reads");
        assert!(reader.info().icc_profile.is_none(), "iCCP chunk must be ignored, never inflated");
        assert!(reader.info().uncompressed_latin1_text.is_empty(), "tEXt chunk must be ignored");
        assert!(decode("iccp.png", &with_iccp_and_text).is_some(), "pixels decode cleanly without expanding iCCP");
    }

    #[test]
    fn android_configured_roms_roots_resolve_shelf_props_at_start_and_reenable() {
        struct ResetLoaded;
        impl Drop for ResetLoaded {
            fn drop(&mut self) {
                keep(Vec::new());
            }
        }
        let _reset = ResetLoaded;
        keep(Vec::new());

        let root = TestDir::new("shelf-props-android");
        let data = root.join("app-data");
        let linux_bios = root.join("linux/roms/bios");
        let internal_roms = root.join("storage/emulated/0/ROMs");
        let sd_roms = root.join("storage/card/ROMs");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&linux_bios).unwrap();
        std::fs::create_dir_all(internal_roms.join("bios")).unwrap();
        std::fs::create_dir_all(internal_roms.join(DIR)).unwrap();
        // Second ROM root has shelf-props even when it has no bios folder yet.
        std::fs::create_dir_all(sd_roms.join(DIR)).unwrap();

        let resolved = dirs_for(&data, &linux_bios, Some(&[internal_roms.clone(), sd_roms.clone(), internal_roms.clone()]));
        assert_eq!(
            resolved,
            vec![
                internal_roms.join(POCKET_UI_DIR).join(DIR),
                sd_roms.join(POCKET_UI_DIR).join(DIR),
                internal_roms.join(DIR),
                sd_roms.join(DIR),
                data.join(DIR),
            ],
            "configured Android ROM roots resolve primary pocket-ui/shelf-props first, then legacy fallbacks, deduplicated"
        );

        let png = sprite_png();
        std::fs::write(internal_roms.join(DIR).join("plant.png"), &png).unwrap();
        std::fs::write(sd_roms.join(DIR).join("card.png"), &png).unwrap();

        crate::hostsys::with_test_games_roots(vec![internal_roms.clone(), sd_roms.clone()], || {
            let dirs = current_dirs(&data);
            assert_eq!(
                dirs,
                vec![
                    internal_roms.join(POCKET_UI_DIR).join(DIR),
                    sd_roms.join(POCKET_UI_DIR).join(DIR),
                    internal_roms.join(DIR),
                    sd_roms.join(DIR),
                    data.join(DIR),
                ]
            );

            // Startup scan finds props in legacy shelf-props beside bios in both Android ROM roots.
            assert!(reload_from(&data));
            let gen1 = generation();
            let names: Vec<String> = read(&KEPT).props.iter().map(|p| p.name.clone()).collect();
            assert_eq!(names, vec!["plant.png", "card.png"]);

            // Player adds another prop in the primary pocket-ui/shelf-props folder and switches Shelf props off and back on.
            std::fs::create_dir_all(internal_roms.join(POCKET_UI_DIR).join(DIR)).unwrap();
            std::fs::write(internal_roms.join(POCKET_UI_DIR).join(DIR).join("lantern.png"), &png).unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            load_in_background(current_dirs(&data), move || {
                let _ = tx.send(());
            });
            rx.recv_timeout(std::time::Duration::from_secs(5)).expect("background reload notifies on change");
            assert!(generation() > gen1, "generation advances on re-enable reload");
            let after: Vec<String> = read(&KEPT).props.iter().map(|p| p.name.clone()).collect();
            assert_eq!(after, vec!["lantern.png", "plant.png", "card.png"]);
        });
    }

    fn solid_png(r: u8, g: u8, b: u8) -> Vec<u8> {
        let mut rgba = Vec::with_capacity(4 * 4 * 4);
        for _ in 0..(4 * 4) {
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
        encode(4, 4, &rgba)
    }

    #[test]
    fn roms_pocket_ui_shelf_props_takes_priority_over_ssh_and_legacy_without_duplicates() {
        let root = TestDir::new("shelf-props-priority");
        let data = root.join("data");
        let roms = root.join("roms");
        let ssh = root.join("storage-pocket-ui").join(DIR);
        let primary = roms.join(POCKET_UI_DIR).join(DIR);
        let legacy_roms = roms.join(DIR);
        let legacy_data = data.join(DIR);
        for d in [&primary, &ssh, &legacy_roms, &legacy_data, &roms.join("bios")] {
            std::fs::create_dir_all(d).unwrap();
        }

        let red = solid_png(220, 20, 20);
        let green = solid_png(20, 200, 40);
        let blue = solid_png(20, 40, 220);
        let yellow = solid_png(230, 210, 20);

        // Identical filename across primary, SSH, legacy roms, and legacy data (including ASCII & Unicode case
        // differences): primary must win and produce exactly one entry.
        std::fs::write(primary.join("hero.png"), &red).unwrap();
        std::fs::write(ssh.join("Hero.PNG"), &green).unwrap();
        std::fs::write(legacy_roms.join("HERO.png"), &blue).unwrap();
        std::fs::write(legacy_data.join("hero.png"), &yellow).unwrap();
        std::fs::write(primary.join("Éclair.png"), &red).unwrap();
        std::fs::write(legacy_roms.join("éclair.png"), &blue).unwrap();

        // Unique files in each fallback tier still load cleanly.
        std::fs::write(ssh.join("ssh_prop.png"), &green).unwrap();
        std::fs::write(legacy_roms.join("roms_legacy.png"), &blue).unwrap();
        std::fs::write(legacy_data.join("data_legacy.png"), &yellow).unwrap();

        let ds = dirs_with_ssh(&data, &roms.join("bios"), None, Some(&ssh));
        assert_eq!(ds, vec![primary.clone(), ssh.clone(), legacy_roms.clone(), legacy_data.clone()]);

        let props = scan(&ds);
        let names: Vec<&str> = props.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["hero.png", "Éclair.png", "ssh_prop.png", "roms_legacy.png", "data_legacy.png"]);
        // Verify pixel colour of hero.png and Éclair.png came from primary (red: 0xFFDC1414), not SSH/legacy.
        assert_eq!(props[0].px[0], 0xFFDC_1414, "primary roms/pocket-ui/shelf-props must win on duplicate name");
        assert_eq!(props[1].px[0], 0xFFDC_1414, "primary roms/pocket-ui/shelf-props must win on Unicode case duplicate");
        assert_eq!(props[2].px[0], 0xFF14_C828, "SSH folder prop loads cleanly");
        assert_eq!(props[3].px[0], 0xFF14_28DC, "legacy roms/shelf-props loads cleanly");
        assert_eq!(props[4].px[0], 0xFFE6_D214, "legacy data/shelf-props loads cleanly");

        #[cfg(target_os = "linux")]
        {
            let live = current_dirs(&data);
            assert!(live.contains(&PathBuf::from(SSH_DIR)), "Linux current_dirs includes SSH dir: {live:?}");
            let ssh_idx = live.iter().position(|p| p == Path::new(SSH_DIR)).unwrap();
            let data_idx = live.iter().position(|p| p == &legacy_data).unwrap();
            assert!(ssh_idx < data_idx, "SSH dir takes priority over data fallback: {live:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_pocket_ui_parent_or_shelf_props_is_refused() {
        use std::os::unix::fs::symlink;

        let root = TestDir::new("shelf-props-pocket-ui-symlinks");
        let outside = root.join("outside");
        let outside_props = outside.join(DIR);
        std::fs::create_dir_all(&outside_props).unwrap();
        let png = sprite_png();
        std::fs::write(outside_props.join("secret.png"), &png).unwrap();

        // 1. Symlinked `<roms>/pocket-ui` pointing outside (with real `shelf-props` inside outside) MUST be refused.
        let roms1 = root.join("roms1");
        std::fs::create_dir_all(&roms1).unwrap();
        symlink(&outside, roms1.join(POCKET_UI_DIR)).unwrap();
        assert!(
            scan(&[roms1.join(POCKET_UI_DIR).join(DIR)]).is_empty(),
            "a symlinked pocket-ui parent folder must not be traversed"
        );

        // 2. Real `<roms>/pocket-ui` with symlinked `shelf-props` MUST be refused.
        let roms2 = root.join("roms2");
        std::fs::create_dir_all(roms2.join(POCKET_UI_DIR)).unwrap();
        symlink(&outside_props, roms2.join(POCKET_UI_DIR).join(DIR)).unwrap();
        assert!(
            scan(&[roms2.join(POCKET_UI_DIR).join(DIR)]).is_empty(),
            "a symlinked pocket-ui/shelf-props folder must not be traversed"
        );

        // 3. Real `<roms>/pocket-ui/shelf-props` with symlinked PNG skips the symlink and keeps regular PNGs.
        let roms3 = root.join("roms3");
        let real_props = roms3.join(POCKET_UI_DIR).join(DIR);
        std::fs::create_dir_all(&real_props).unwrap();
        symlink(outside_props.join("secret.png"), real_props.join("escape.png")).unwrap();
        std::fs::write(real_props.join("ok.png"), &png).unwrap();
        let got: Vec<String> = scan(&[real_props]).into_iter().map(|p| p.name).collect();
        assert_eq!(got, vec!["ok.png"]);
    }
}
