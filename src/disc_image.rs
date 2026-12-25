//! Opening a disc image of any format pocket-ui lists, far enough to read its header (`disc_serial`): never the whole
//! image, a few KB of it, through `background_io` so a game that starts stops the read.
//!
//! - **Sheets** are followed to the file that holds the disc's data: an `.m3u` to its first entry, a `.cue` to its
//!   first data track (not an audio track before it) and that track's start in its file (`INDEX 01`), a `.gdi` to its
//!   track 3 (a Dreamcast's high-density area) or else its first data track.
//! - **Tracks** come out as a stream whose sector 0 is the track's first sector: a plain `.iso`/`.bin`/`.img`, a track
//!   inside a `.bin`, a CHD's data track (`chd`, 2048-byte user data), a PSP/PS2 `.cso` (CISO v1, deflate blocks).
//!   `disc_serial`'s layout detection tells 2048, 2352 and 2336-byte sectors apart.
//! - **GameCube and Wii** containers keep the disc's first bytes as they are: `.iso`/`.gcm` at 0, `.rvz`/`.wia` at
//!   0x58, `.wbfs` at its first HD sector, a GameCube `.ciso` at 0x8000, a `.gcz` in its first block (zlib).
//! - **A `.pbp`** (PSP, PlayStation classics) has its `PARAM.SFO` in plain sight, with the disc's id.
//!
//! What can't be opened so (`.cdi`, `.zso`, a CHD hunk in zstd or FLAC, `.nkit.gcz` and friends) is `None`: the game is
//! then looked up by its name.

use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// A `.cue`, `.gdi` or `.m3u` bigger than this is not a sheet.
const SHEET_MAX_BYTES: u64 = 1 << 20;
/// How many sheets deep an `.m3u` → `.cue` → `.bin` chain is followed.
const SHEETS_MAX: u8 = 3;
/// A `PARAM.SFO` is a few hundred bytes; more than this is not one.
const SFO_MAX: u64 = 64 << 10;

/// Read + Seek, boxed.
pub trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

/// Where a disc's data is, once its sheets are followed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// The file the data is in (its size and time say whether a cached serial is still the file's).
    pub path: PathBuf,
    /// Where the data track starts in it (a `.cue` track inside a `.bin` of several), in bytes.
    pub start: u64,
}

impl Source {
    fn ext(&self) -> String {
        ext_of(&self.path)
    }

    /// A raw image whose size is the disc's or card's own (`.iso`, `.bin`, `.img`, `.gcm`, `.3ds`, `.cci`, `.cxi`,
    /// `.nds`, `.dsi`), not a container's: the size a ScreenScraper look-up by name and size may send.
    pub fn raw(&self) -> bool {
        matches!(self.ext().as_str(), "iso" | "bin" | "img" | "gcm" | "3ds" | "cci" | "cxi" | "nds" | "dsi")
    }
}

/// A verified, already-opened regular data file paired with `fstat` metadata from the same handle.
/// Keeping metadata (`len`, `mtime`) and header/track reads on this single handle closes TOCTOU re-opens.
pub struct ResolvedSource {
    pub source: Source,
    file: std::fs::File,
    meta: std::fs::Metadata,
}

impl ResolvedSource {
    /// File metadata captured via `fstat` on the verified open handle.
    pub fn metadata(&self) -> &std::fs::Metadata {
        &self.meta
    }
}

fn ext_of(p: &Path) -> String {
    p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default()
}

/// Normalizes a relative sheet reference against `current_rel`'s directory, rejecting absolute paths and prefixes.
fn join_sheet_rel(current_rel: &Path, reference: &str) -> Option<PathBuf> {
    let norm = reference.replace('\\', "/");
    if norm.is_empty() || norm.starts_with('/') {
        return None;
    }
    let rel = Path::new(&norm);
    if rel.is_absolute() || rel.components().any(|c| matches!(c, std::path::Component::RootDir | std::path::Component::Prefix(_))) {
        return None;
    }
    let base = current_rel.parent().unwrap_or(Path::new(""));
    Some(base.join(rel))
}

/// Collapses `.` and `..` in a relative path while rejecting any traversal that escapes above the root directory.
fn clean_relative(rel: &Path) -> Option<Vec<std::ffi::OsString>> {
    let mut parts: Vec<std::ffi::OsString> = Vec::new();
    for c in rel.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::Normal(name) => parts.push(name.to_os_string()),
            std::path::Component::ParentDir => {
                parts.pop()?;
            }
            std::path::Component::RootDir | std::path::Component::Prefix(_) => return None,
        }
    }
    (!parts.is_empty()).then_some(parts)
}

#[cfg(unix)]
fn cstring_os(s: &std::ffi::OsStr) -> Option<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(s.as_bytes()).ok()
}

#[cfg(unix)]
fn open_dir_fd(path: &Path) -> Option<std::os::unix::io::OwnedFd> {
    use std::os::unix::io::FromRawFd;
    let cpath = cstring_os(path.as_os_str())?;
    loop {
        // SAFETY: `cpath` is a valid NUL-terminated path string; flags open a directory fd only.
        let fd = unsafe { libc::open(cpath.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
        if fd >= 0 {
            // SAFETY: `fd` is a freshly opened owned file descriptor.
            return Some(unsafe { std::os::unix::io::OwnedFd::from_raw_fd(fd) });
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return None;
        }
    }
}

/// Pinned sheet root directory used to open the entry sheet and every referenced sheet/track relative to one root,
/// enforcing regular files without blocking on FIFOs/special files and blocking symlink escapes outside the root.
struct ConfinedRoot {
    canon: PathBuf,
    #[cfg(unix)]
    dir_fd: std::os::unix::io::OwnedFd,
}

impl ConfinedRoot {
    fn open(parent: &Path) -> Option<Self> {
        crate::background_io::check().ok()?;
        let canon = std::fs::canonicalize(parent).ok()?;
        #[cfg(unix)]
        {
            let dir_fd = open_dir_fd(&canon)?;
            Some(Self { canon, dir_fd })
        }
        #[cfg(not(unix))]
        {
            Some(Self { canon })
        }
    }

    fn resolve_internal_symlink(&self, rel: &Path) -> Option<PathBuf> {
        let candidate = self.canon.join(rel);
        let target = std::fs::canonicalize(&candidate).ok()?;
        if !target.starts_with(&self.canon) {
            return None;
        }
        target.strip_prefix(&self.canon).ok().map(Path::to_path_buf)
    }

    fn open_regular(&self, rel: &Path, stop: &impl Fn() -> bool) -> Option<(PathBuf, std::fs::File, std::fs::Metadata)> {
        crate::background_io::check().ok()?;
        if stop() {
            return None;
        }
        let mut cur_rel = rel.to_path_buf();
        #[cfg(unix)]
        {
            use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};
            'hop: for _ in 0..4 {
                crate::background_io::check().ok()?;
                if stop() {
                    return None;
                }
                let parts = clean_relative(&cur_rel)?;
                let mut owned_dir: Option<OwnedFd> = None;
                for comp in &parts[..parts.len() - 1] {
                    let parent_fd = owned_dir.as_ref().map_or(self.dir_fd.as_raw_fd(), AsRawFd::as_raw_fd);
                    let cname = cstring_os(comp)?;
                    let fd = loop {
                        // SAFETY: `parent_fd` is a live directory fd and `cname` is NUL-terminated.
                        let res = unsafe {
                            libc::openat(
                                parent_fd,
                                cname.as_ptr(),
                                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                            )
                        };
                        if res >= 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                            break res;
                        }
                    };
                    if fd < 0 {
                        let raw = io::Error::last_os_error().raw_os_error();
                        if raw == Some(libc::ELOOP) || raw == Some(libc::ENOTDIR) {
                            cur_rel = self.resolve_internal_symlink(&cur_rel)?;
                            continue 'hop;
                        }
                        return None;
                    }
                    // SAFETY: `fd` is a newly opened directory descriptor.
                    owned_dir = Some(unsafe { OwnedFd::from_raw_fd(fd) });
                }

                let dir_fd = owned_dir.as_ref().map_or(self.dir_fd.as_raw_fd(), AsRawFd::as_raw_fd);
                let leaf = parts.last()?;
                let cleaf = cstring_os(leaf)?;
                // Inspect the leaf without following symlinks so FIFOs/devices are rejected BEFORE openat.
                let mut st: libc::stat = unsafe { std::mem::zeroed() };
                // SAFETY: `dir_fd` is a valid directory fd, `cleaf` is NUL-terminated, `st` is valid writable memory.
                if unsafe { libc::fstatat(dir_fd, cleaf.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
                    return None;
                }
                let kind = st.st_mode & libc::S_IFMT;
                if kind == libc::S_IFLNK {
                    cur_rel = self.resolve_internal_symlink(&cur_rel)?;
                    continue 'hop;
                }
                if kind != libc::S_IFREG {
                    return None;
                }

                let fd = loop {
                    // SAFETY: `dir_fd` is a live directory fd and `cleaf` is NUL-terminated.
                    let res = unsafe {
                        libc::openat(
                            dir_fd,
                            cleaf.as_ptr(),
                            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
                        )
                    };
                    if res >= 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                        break res;
                    }
                };
                if fd < 0 {
                    if io::Error::last_os_error().raw_os_error() == Some(libc::ELOOP) {
                        cur_rel = self.resolve_internal_symlink(&cur_rel)?;
                        continue 'hop;
                    }
                    return None;
                }
                // SAFETY: `fd` is a freshly opened regular file descriptor owned solely by `file`.
                let file = unsafe { std::fs::File::from_raw_fd(fd) };
                let meta = file.metadata().ok()?;
                if !meta.is_file() {
                    return None;
                }
                let mut full = self.canon.clone();
                for p in &parts {
                    full.push(p);
                }
                return Some((full, file, meta));
            }
            None
        }
        #[cfg(not(unix))]
        {
            let parts = clean_relative(&cur_rel)?;
            let mut candidate = self.canon.clone();
            for p in &parts {
                candidate.push(p);
            }
            let canon = std::fs::canonicalize(&candidate).ok()?;
            if !canon.starts_with(&self.canon) {
                return None;
            }
            let reader = crate::background_io::open_regular_until(&canon, false, stop).ok()??;
            let file = reader.into_inner();
            let meta = file.metadata().ok()?;
            meta.is_file().then_some((canon, file, meta))
        }
    }
}

/// Reads the text of an already-opened, verified regular sheet handle, rejecting oversized sheets.
fn sheet_text(file: std::fs::File, meta: &std::fs::Metadata, stop: &impl Fn() -> bool) -> Option<String> {
    if !meta.is_file() || meta.len() > SHEET_MAX_BYTES {
        return None;
    }
    let reader = crate::background_io::Reader::new(file, stop);
    let mut bytes = Vec::new();
    reader.take(SHEET_MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > SHEET_MAX_BYTES {
        return None;
    }
    Some(crate::library::sheet_text(bytes))
}

/// A direct regular file whose extension is in `allowed_exts` (no sheet parsing, for loose card/cartridge ROMs),
/// returned as a verified open handle paired with its `fstat` metadata.
pub fn resolve_direct(rom: &Path, allowed_exts: &[&str], stop: &impl Fn() -> bool) -> io::Result<Option<ResolvedSource>> {
    let ext = ext_of(rom);
    if !allowed_exts.iter().any(|e| *e == ext) {
        return Ok(None);
    }
    let Some(reader) = crate::background_io::open_regular_until(rom, false, stop)? else {
        return Ok(None);
    };
    let file = reader.into_inner();
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Ok(None);
    }
    Ok(Some(ResolvedSource { source: Source { path: rom.to_path_buf(), start: 0 }, file, meta }))
}

/// A direct regular file whose extension is in `allowed_exts` (no sheet parsing, for loose card/cartridge ROMs).
pub fn direct_source(rom: &Path, allowed_exts: &[&str]) -> Option<Source> {
    resolve_direct(rom, allowed_exts, &|| false).ok().flatten().map(|r| r.source)
}

/// Resolves and opens the verified regular data file a game holds (confining both the entry sheet and every sheet
/// reference to the entry sheet's directory via a pinned root, rejecting special files/FIFOs without blocking).
/// Returns the opened handle and its `fstat` metadata so callers read size, mtime, and headers from the same handle.
pub fn resolve_of(rom: &Path, track3: bool, stop: &impl Fn() -> bool) -> io::Result<Option<ResolvedSource>> {
    match ext_of(rom).as_str() {
        "m3u" | "cue" | "gdi" => {
            let parent = rom.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
            let Some(name) = rom.file_name() else { return Ok(None) };
            let Some(root) = ConfinedRoot::open(parent) else { return Ok(None) };
            Ok(resolve_sheet_at(&root, Path::new(name), track3, 0, stop))
        }
        _ => {
            let Some(reader) = crate::background_io::open_regular_until(rom, false, stop)? else {
                return Ok(None);
            };
            let file = reader.into_inner();
            let meta = file.metadata()?;
            if !meta.is_file() {
                return Ok(None);
            }
            Ok(Some(ResolvedSource { source: Source { path: rom.to_path_buf(), start: 0 }, file, meta }))
        }
    }
}

/// The data a game file holds: the file itself, or what its sheets lead to (strictly confined to the entry sheet's
/// directory after symlink resolution, regular files only). `track3`: a Dreamcast, whose header is on the
/// high-density area's first track.
pub fn source_of(rom: &Path, track3: bool, stop: &impl Fn() -> bool) -> Option<Source> {
    resolve_of(rom, track3, stop).ok().flatten().map(|r| r.source)
}

/// The file name of the first disc an `.m3u` lists ("Some Game (Disc 1).chd"), whether or not that disc can be read;
/// None for any other file, an empty list, or a first entry that leaves the playlist's folder.
pub fn first_disc_name(rom: &Path, stop: &impl Fn() -> bool) -> Option<String> {
    if ext_of(rom) != "m3u" {
        return None;
    }
    let parent = rom.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let (_, file, meta) = ConfinedRoot::open(parent)?.open_regular(Path::new(rom.file_name()?), stop)?;
    let first = crate::library::sheet_references("m3u", &sheet_text(file, &meta, stop)?).into_iter().next()?;
    clean_relative(&join_sheet_rel(Path::new(""), &first)?)?.pop()?.into_string().ok()
}

fn resolve_sheet_at(root: &ConfinedRoot, rel: &Path, track3: bool, depth: u8, stop: &impl Fn() -> bool) -> Option<ResolvedSource> {
    let (full_path, file, meta) = root.open_regular(rel, stop)?;
    let resolved_rel = full_path.strip_prefix(&root.canon).ok()?;
    match ext_of(&full_path).as_str() {
        "m3u" if depth < SHEETS_MAX => {
            let text = sheet_text(file, &meta, stop)?;
            let first = crate::library::sheet_references("m3u", &text).into_iter().next()?;
            let next_rel = join_sheet_rel(resolved_rel, &first)?;
            resolve_sheet_at(root, &next_rel, track3, depth + 1, stop)
        }
        "cue" if depth < SHEETS_MAX => {
            let text = sheet_text(file, &meta, stop)?;
            let (target, start) = cue_data_track(&text)?;
            let next_rel = join_sheet_rel(resolved_rel, &target)?;
            let (path, target_file, target_meta) = root.open_regular(&next_rel, stop)?;
            Some(ResolvedSource { source: Source { path, start }, file: target_file, meta: target_meta })
        }
        "gdi" if depth < SHEETS_MAX => {
            let text = sheet_text(file, &meta, stop)?;
            let (target, _) = gdi_data_track(&text, track3)?;
            let next_rel = join_sheet_rel(resolved_rel, &target)?;
            let (path, target_file, target_meta) = root.open_regular(&next_rel, stop)?;
            Some(ResolvedSource { source: Source { path, start: 0 }, file: target_file, meta: target_meta })
        }
        "m3u" | "cue" | "gdi" => None,
        _ => Some(ResolvedSource { source: Source { path: full_path, start: 0 }, file, meta }),
    }
}

/// The first data track of a cue sheet: its file and where it starts in that file. `INDEX 01` counts sectors from the
/// file's start; each earlier track in the same file takes its own sector size (2352 for audio and raw data, 2048 for
/// `MODE1/2048`), so the byte offset is summed track by track.
pub fn cue_data_track(text: &str) -> Option<(String, u64)> {
    let mut file: Option<String> = None;
    // The sector size of the track being read and whether it is data.
    let mut size: u64 = 2352;
    let mut data = false;
    // Where the last track started in this file: in sectors and in bytes.
    let (mut last_sector, mut last_byte, mut last_size) = (0u64, 0u64, 2352u64);
    for line in text.lines() {
        let line = line.trim().trim_start_matches('\u{feff}');
        let upper = line.to_ascii_uppercase();
        if upper.starts_with("FILE ") {
            file = crate::library::sheet_references("cue", line).into_iter().next();
            (last_sector, last_byte, last_size) = (0, 0, 2352);
            data = false;
        } else if let Some(rest) = upper.strip_prefix("TRACK ") {
            let mode = rest.split_whitespace().nth(1).unwrap_or("");
            (size, data) = match mode {
                "MODE1/2048" => (2048, true),
                "MODE1/2352" | "MODE2/2352" | "CDI/2352" => (2352, true),
                "MODE2/2336" | "CDI/2336" => (2336, true),
                _ => (2352, false),
            };
        } else if let Some(rest) = upper.strip_prefix("INDEX 00 ") {
            // A track's own pregap: what comes before it is the track before's, from here on in this track's size.
            let sector = msf(rest.trim())?;
            let byte = last_byte.checked_add(sector.checked_sub(last_sector)?.checked_mul(last_size)?)?;
            (last_sector, last_byte, last_size) = (sector, byte, size);
        } else if let Some(rest) = upper.strip_prefix("INDEX 01 ") {
            let sector = msf(rest.trim())?;
            let byte = last_byte.checked_add(sector.checked_sub(last_sector)?.checked_mul(last_size)?)?;
            if data {
                return Some((file?, byte));
            }
            (last_sector, last_byte, last_size) = (sector, byte, size);
        }
    }
    None
}

/// "mm:ss:ff" in frames (at most 99 minutes, as a CD's).
fn msf(s: &str) -> Option<u64> {
    let mut parts = s.split(':').map(|p| p.trim().parse::<u64>().ok());
    let (m, sec, f) = (parts.next()??, parts.next()??, parts.next()??);
    (m < 100 && sec < 60 && f < 75).then(|| (m * 60 + sec) * 75 + f)
}

/// A `.gdi`'s data track: track 3 (lba 45000, the high-density area) when `track3` and it is data, else its first data
/// track. Lines are "<track> <lba> <type 0 audio, 4 data> <sector size> <file> <offset>".
pub fn gdi_data_track(text: &str, track3: bool) -> Option<(String, u64)> {
    let names = crate::library::sheet_references("gdi", text);
    let mut tracks: Vec<(u32, bool, String)> = Vec::new();
    for (line, name) in text.lines().map(str::trim).filter(|l| !l.is_empty()).skip(1).zip(names) {
        let mut w = line.split_whitespace();
        let (Some(n), Some(_lba), Some(kind)) = (w.next().and_then(|n| n.parse().ok()), w.next(), w.next()) else { continue };
        tracks.push((n, kind == "4", name));
    }
    let pick = tracks.iter().find(|(n, data, _)| track3 && *n == 3 && *data).or_else(|| tracks.iter().find(|(_, data, _)| *data))?;
    Some((pick.2.clone(), 0))
}

/// What a disc image opens as.
pub enum Opened<'a> {
    /// The data track, its sector 0 first (raw or plain sectors).
    Track(Box<dyn ReadSeek + 'a>),
    /// The first bytes of a GameCube or Wii disc (at least 0x80).
    Header(Vec<u8>),
    /// The `PARAM.SFO` of a `.pbp`.
    Sfo(Vec<u8>),
}

/// A file read from `start` on, as if it began there.
struct Window<R> {
    inner: R,
    start: u64,
}

impl<R: Read> Read for Window<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl<R: Seek> Seek for Window<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(n) => self.inner.seek(SeekFrom::Start(self.start + n))?,
            other => self.inner.seek(other)?,
        };
        Ok(at.saturating_sub(self.start))
    }
}

fn le32(b: &[u8]) -> u64 {
    u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn le64(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap_or([0; 8]))
}

fn read_at(f: &mut (impl Read + Seek), at: u64, buf: &mut [u8]) -> io::Result<usize> {
    f.seek(SeekFrom::Start(at))?;
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// Opens what an already-verified [`ResolvedSource`] holds directly on its open file handle (no path-based re-open).
pub fn open_resolved<'a, F: Fn() -> bool + 'a>(resolved: ResolvedSource, track3: bool, stop: F) -> io::Result<Option<Opened<'a>>> {
    let f = crate::background_io::Reader::new(resolved.file, stop);
    open_reader(&resolved.source, f, track3)
}

/// Opens what `source` holds. `Ok(None)`: a format this reader doesn't open, or not a disc of that kind (the game goes
/// by its name); an error: a file that couldn't be read now (tried again later).
pub fn open<'a, F: Fn() -> bool + 'a>(source: &Source, track3: bool, stop: F) -> io::Result<Option<Opened<'a>>> {
    let Some(f) = crate::background_io::open_regular_until(&source.path, false, stop)? else {
        return Ok(None);
    };
    open_reader(source, f, track3)
}

fn open_reader<'a, F: Fn() -> bool + 'a>(
    source: &Source,
    mut f: crate::background_io::Reader<std::fs::File, F>,
    track3: bool,
) -> io::Result<Option<Opened<'a>>> {
    if !f.metadata()?.is_file() {
        return Ok(None);
    }
    let mut head = [0u8; 0x60];
    let n = read_at(&mut f, 0, &mut head)?;
    let head = &head[..n];
    if crate::chd::is_chd(head) {
        let Ok(chd) = crate::chd::Chd::open(f) else { return Ok(None) };
        let third = track3 && chd.tracks.iter().any(|t| t.number == 3 && t.is_data());
        return Ok(chd.track_view(third.then_some(3)).map(|v| Opened::Track(Box::new(v))));
    }
    if head.starts_with(b"CISO") && head.len() >= 0x18 && le32(&head[0x10..]) == 2048 && head[0x14] <= 1 {
        return Ok(Cso::open(f)?.map(|c| Opened::Track(Box::new(c))));
    }
    if head.starts_with(b"CISO") {
        // A GameCube/Wii CISO: a block map, then the first block at 0x8000 when it is there.
        let mut map0 = [0u8; 1];
        read_at(&mut f, 8, &mut map0)?;
        return Ok((map0[0] == 1).then(|| header_at(&mut f, 0x8000)).transpose()?.flatten().map(Opened::Header));
    }
    if head.starts_with(b"RVZ\x01") || head.starts_with(b"WIA\x01") {
        return Ok(header_at(&mut f, 0x58)?.map(Opened::Header));
    }
    if head.starts_with(b"WBFS") && head.len() > 8 {
        let shift = head[8];
        return Ok(if (9..=16).contains(&shift) { header_at(&mut f, 1 << shift)?.map(Opened::Header) } else { None });
    }
    if head.len() >= 4 && le32(head) == 0xB10B_C001 {
        return Ok(gcz_header(&mut f)?.map(Opened::Header));
    }
    if head.starts_with(b"\0PBP") && head.len() >= 0x10 {
        let (at, end) = (le32(&head[0x08..]), le32(&head[0x0C..]));
        if end <= at || end - at > SFO_MAX {
            return Ok(None);
        }
        let mut sfo = vec![0u8; (end - at) as usize];
        let n = read_at(&mut f, at, &mut sfo)?;
        sfo.truncate(n);
        return Ok(Some(Opened::Sfo(sfo)));
    }
    match source.ext().as_str() {
        "iso" | "bin" | "img" | "gcm" | "3ds" | "cci" | "cxi" | "app" | "nds" | "dsi" => {
            if source.start == 0 {
                f.seek(SeekFrom::Start(0))?;
                Ok(Some(Opened::Track(Box::new(f))))
            } else {
                f.seek(SeekFrom::Start(source.start))?;
                Ok(Some(Opened::Track(Box::new(Window { inner: f, start: source.start }))))
            }
        }
        _ => Ok(None),
    }
}

/// 0x80 bytes at `at`, None when the file ends before.
fn header_at(f: &mut (impl Read + Seek), at: u64) -> io::Result<Option<Vec<u8>>> {
    let mut h = vec![0u8; 0x80];
    Ok((read_at(f, at, &mut h)? == h.len()).then_some(h))
}

/// A `.gcz`'s first block (Dolphin's compressed GameCube/Wii image): 32 bytes of header, a 64-bit offset and a 32-bit
/// hash per block, then the blocks, each zlib-compressed unless its offset's top bit says it is stored.
fn gcz_header(f: &mut (impl Read + Seek)) -> io::Result<Option<Vec<u8>>> {
    let mut h = [0u8; 32];
    if read_at(f, 0, &mut h)? < 32 {
        return Ok(None);
    }
    let (packed_size, block_size, blocks) = (le64(&h[8..]), le32(&h[24..]), le32(&h[28..]));
    // Dolphin's blocks are 16 to 128 KB; a first block bigger than 1 MB is not read.
    if blocks == 0 || !(0x80..=(1 << 20)).contains(&block_size) || blocks > (1 << 26) {
        return Ok(None);
    }
    let mut offs = [0u8; 16];
    let want = if blocks > 1 { 16 } else { 8 };
    if read_at(f, 32, &mut offs[..want])? < want {
        return Ok(None);
    }
    let first = le64(&offs);
    let stored = first & (1 << 63) != 0;
    let first = first & !(1 << 63);
    let next = if blocks > 1 { le64(&offs[8..]) & !(1 << 63) } else { packed_size };
    let data_at = 32 + blocks * 12;
    let len = next.saturating_sub(first).min(u64::from(block_size) + 1024);
    let mut block = vec![0u8; len as usize];
    let n = read_at(f, data_at + first, &mut block)?;
    block.truncate(n);
    let out = if stored { block } else { miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&block, block_size as usize).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "gcz"))? };
    Ok((out.len() >= 0x80).then(|| out[..0x80].to_vec()))
}

/// A CISO v1 image (`.cso`, PSP and PS2): 24 bytes of header, then a 32-bit index entry per block (its place shifted by
/// `align`, the top bit for a block stored as it is), then the blocks, raw deflate. Read as the plain image it holds;
/// the index is read entry by entry, never whole (a UMD has nearly a million blocks).
struct Cso<R> {
    f: R,
    total: u64,
    block: u64,
    align: u32,
    pos: u64,
    cache: Option<(u64, Vec<u8>)>,
}

impl<R: Read + Seek> Cso<R> {
    fn open(mut f: R) -> io::Result<Option<Cso<R>>> {
        let mut h = [0u8; 24];
        if read_at(&mut f, 0, &mut h)? < 24 {
            return Ok(None);
        }
        let (total, block, align) = (le64(&h[8..]), le32(&h[16..]), u32::from(h[21]));
        if block != 2048 || align > 16 || total == 0 {
            return Ok(None);
        }
        Ok(Some(Cso { f, total, block, align, pos: 0, cache: None }))
    }

    fn block(&mut self, n: u64) -> io::Result<Vec<u8>> {
        if let Some((at, data)) = &self.cache {
            if *at == n {
                return Ok(data.clone());
            }
        }
        let mut idx = [0u8; 8];
        if read_at(&mut self.f, 24 + n * 4, &mut idx)? < 8 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "cso index"));
        }
        let (a, b) = (le32(&idx), le32(&idx[4..]));
        let stored = a & 0x8000_0000 != 0;
        let (from, to) = ((a & 0x7fff_ffff) << self.align, (b & 0x7fff_ffff) << self.align);
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "cso block");
        // A block starts past the index and ends after it starts; never bigger than twice a sector.
        let index_end = 24 + (self.total.div_ceil(self.block) + 1) * 4;
        if from < index_end || to < from || to - from > self.block * 2 {
            return Err(bad());
        }
        let mut raw = vec![0u8; (to - from) as usize];
        let got = read_at(&mut self.f, from, &mut raw)?;
        raw.truncate(got);
        let mut out = if stored { raw } else { miniz_oxide::inflate::decompress_to_vec_with_limit(&raw, self.block as usize).map_err(|_| bad())? };
        // Only the image's last block may be short; any other is damaged, never padded into bytes that look read.
        let last = (n + 1) * self.block >= self.total;
        if out.len() > self.block as usize || (out.len() < self.block as usize && !last) {
            return Err(bad());
        }
        out.resize(self.block as usize, 0);
        self.cache = Some((n, out.clone()));
        Ok(out)
    }
}

impl<R: Read + Seek> Read for Cso<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.total || buf.is_empty() {
            return Ok(0);
        }
        let block = self.block(self.pos / self.block)?;
        let inside = (self.pos % self.block) as usize;
        let take = (buf.len() as u64).min((block.len() - inside) as u64).min(self.total - self.pos) as usize;
        buf[..take].copy_from_slice(&block[inside..inside + take]);
        self.pos += take as u64;
        Ok(take)
    }
}

impl<R: Read + Seek> Seek for Cso<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let new = match to {
            SeekFrom::Start(n) => n as i128,
            SeekFrom::End(d) => self.total as i128 + d as i128,
            SeekFrom::Current(d) => self.pos as i128 + d as i128,
        };
        if new < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"));
        }
        self.pos = new as u64;
        Ok(self.pos)
    }
}

/// A `PARAM.SFO`'s text value of `key` (`DISC_ID`, `TITLE`).
pub fn sfo_value(sfo: &[u8], key: &str) -> Option<String> {
    if !sfo.starts_with(b"\0PSF") || sfo.len() < 0x14 {
        return None;
    }
    // Every offset checked against the table's own length (it is at most `SFO_MAX`), never wrapped.
    let (keys, data, count) = (le32(&sfo[0x08..]), le32(&sfo[0x0C..]), le32(&sfo[0x10..]));
    for i in 0..count.min(256) as usize {
        let e = sfo.get(0x14 + i * 16..0x14 + i * 16 + 16)?;
        let key_at = usize::try_from(keys.checked_add(u64::from(u16::from_le_bytes([e[0], e[1]])))?).ok()?;
        let len = usize::try_from(le32(&e[4..])).ok()?;
        let at = usize::try_from(data.checked_add(le32(&e[12..]))?).ok()?;
        let name = sfo.get(key_at..)?.split(|b| *b == 0).next()?;
        if name == key.as_bytes() {
            let v = sfo.get(at..at.checked_add(len)?)?;
            let v = v.split(|b| *b == 0).next().unwrap_or_default();
            return Some(String::from_utf8_lossy(v).trim().to_string());
        }
    }
    None
}

// ---- building images: the fixtures of the tests here and in `disc_serial` -----------------------------------------

/// A CISO v1 (`.cso`) of `image` (2048-byte blocks): every other block stored, the rest deflated.
#[cfg(test)]
pub(crate) fn test_cso(image: &[u8]) -> Vec<u8> {
    let blocks: Vec<&[u8]> = image.chunks(2048).collect();
    let mut out = vec![0u8; 24];
    out[..4].copy_from_slice(b"CISO");
    out[4..8].copy_from_slice(&24u32.to_le_bytes());
    out[8..16].copy_from_slice(&(image.len() as u64).to_le_bytes());
    out[16..20].copy_from_slice(&2048u32.to_le_bytes());
    out[20] = 1;
    let index_at = out.len();
    out.resize(index_at + (blocks.len() + 1) * 4, 0);
    let mut entries = Vec::new();
    for (i, b) in blocks.iter().enumerate() {
        let at = out.len() as u32;
        if i % 2 == 0 {
            out.extend_from_slice(b);
            entries.push(at | 0x8000_0000);
        } else {
            out.extend_from_slice(&miniz_oxide::deflate::compress_to_vec(b, 6));
            entries.push(at);
        }
    }
    entries.push(out.len() as u32);
    for (i, e) in entries.iter().enumerate() {
        out[index_at + i * 4..index_at + i * 4 + 4].copy_from_slice(&e.to_le_bytes());
    }
    out
}

/// A `PARAM.SFO` with these text values.
#[cfg(test)]
pub(crate) fn test_sfo(values: &[(&str, &str)]) -> Vec<u8> {
    let mut keys = Vec::new();
    let mut data = Vec::new();
    let mut index = Vec::new();
    for (k, v) in values {
        let (key_at, data_at) = (keys.len() as u16, data.len() as u32);
        keys.extend_from_slice(k.as_bytes());
        keys.push(0);
        let mut val = v.as_bytes().to_vec();
        val.push(0);
        let len = val.len() as u32;
        data.extend_from_slice(&val);
        let mut e = Vec::new();
        e.extend_from_slice(&key_at.to_le_bytes());
        e.extend_from_slice(&0x0204u16.to_le_bytes());
        e.extend_from_slice(&len.to_le_bytes());
        e.extend_from_slice(&len.to_le_bytes());
        e.extend_from_slice(&data_at.to_le_bytes());
        index.extend_from_slice(&e);
    }
    let keys_at = 0x14 + index.len();
    let data_at = keys_at + keys.len();
    let mut out = Vec::new();
    out.extend_from_slice(b"\0PSF");
    out.extend_from_slice(&0x0101u32.to_le_bytes());
    out.extend_from_slice(&(keys_at as u32).to_le_bytes());
    out.extend_from_slice(&(data_at as u32).to_le_bytes());
    out.extend_from_slice(&(values.len() as u32).to_le_bytes());
    out.extend_from_slice(&index);
    out.extend_from_slice(&keys);
    out.extend_from_slice(&data);
    out
}

/// A `.pbp` around `sfo` (and a few bytes of an encrypted data part after it).
#[cfg(test)]
pub(crate) fn test_pbp(sfo: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; 0x28];
    out[..4].copy_from_slice(b"\0PBP");
    out[4..8].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    let end = 0x28 + sfo.len() as u32;
    out[8..12].copy_from_slice(&0x28u32.to_le_bytes());
    for i in 0..7 {
        out[12 + i * 4..16 + i * 4].copy_from_slice(&end.to_le_bytes());
    }
    out.extend_from_slice(sfo);
    out.extend_from_slice(&[0xA5; 64]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cue_sheet_leads_to_its_first_data_track_past_an_audio_one() {
        let one_file = "FILE \"Game.bin\" BINARY\r\n  TRACK 01 AUDIO\r\n    INDEX 01 00:00:00\r\n  TRACK 02 MODE1/2352\r\n    INDEX 00 00:30:00\r\n    INDEX 01 00:32:00\r\n";
        assert_eq!(cue_data_track(one_file), Some(("Game.bin".to_string(), 32 * 75 * 2352)));
        // A cooked data track after audio in the same file: the audio's sectors at 2352, the data's own at 2048.
        let mixed = "FILE \"Game.bin\" BINARY\n TRACK 01 AUDIO\n INDEX 01 00:00:00\n TRACK 02 MODE1/2048\n INDEX 01 00:02:00\n";
        assert_eq!(cue_data_track(mixed), Some(("Game.bin".to_string(), 150 * 2352)));
        assert_eq!(cue_data_track("FILE \"a.bin\" BINARY\n TRACK 01 MODE1/2352\n INDEX 01 99999999999999:00:00\n"), None);
        assert_eq!(cue_data_track("FILE \"a.bin\" BINARY\n TRACK 01 AUDIO\n INDEX 01 18446744073709551615:00:00\n TRACK 02 MODE1/2352\n INDEX 01 00:00:00\n"), None);
        // A data track with its own pregap: the pregap is in the track's own sector size.
        let pregap = "FILE \"Game.iso\" BINARY\n TRACK 01 MODE1/2048\n INDEX 00 00:00:00\n INDEX 01 00:02:00\n";
        assert_eq!(cue_data_track(pregap), Some(("Game.iso".to_string(), 150 * 2048)));
        let split = "FILE \"Game (Track 1).bin\" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\nFILE \"Game (Track 2).bin\" BINARY\n  TRACK 02 MODE2/2352\n    INDEX 01 00:00:00\n";
        assert_eq!(cue_data_track(split), Some(("Game (Track 2).bin".to_string(), 0)));
        let plain = "FILE \"Game.iso\" BINARY\n TRACK 01 MODE1/2048\n INDEX 01 00:00:00\n";
        assert_eq!(cue_data_track(plain), Some(("Game.iso".to_string(), 0)));
        // Only audio, or nothing a cue sheet has: no data track.
        assert_eq!(cue_data_track("FILE \"a.bin\" BINARY\n TRACK 01 AUDIO\n INDEX 01 00:00:00\n"), None);
        assert_eq!(cue_data_track("not a sheet"), None);
        assert_eq!(cue_data_track("FILE \"a.bin\" BINARY\n TRACK 01 MODE1/2352\n INDEX 01 00:99:00\n"), None);
    }

    #[test]
    fn a_gdi_leads_to_track_three_for_a_dreamcast_and_to_its_first_data_track_else() {
        let gdi = "3\n1 0 4 2352 track01.bin 0\n2 450 0 2352 track02.raw 0\n3 45000 4 2352 \"track 03.bin\" 0\n";
        assert_eq!(gdi_data_track(gdi, true), Some(("track 03.bin".to_string(), 0)));
        assert_eq!(gdi_data_track(gdi, false), Some(("track01.bin".to_string(), 0)));
        assert_eq!(gdi_data_track("1\n1 0 0 2352 a.raw 0\n", true), None);
    }

    #[test]
    fn a_cso_reads_as_the_image_it_holds() {
        let image: Vec<u8> = (0..5 * 2048).map(|i| (i * 7 % 251) as u8).collect();
        let cso = test_cso(&image);
        let mut c = Cso::open(io::Cursor::new(cso)).unwrap().unwrap();
        let mut all = Vec::new();
        c.read_to_end(&mut all).unwrap();
        assert_eq!(all, image);
        let mut part = [0u8; 100];
        c.seek(SeekFrom::Start(3 * 2048 + 10)).unwrap();
        c.read_exact(&mut part).unwrap();
        assert_eq!(&part[..], &image[3 * 2048 + 10..3 * 2048 + 110]);
    }

    #[test]
    fn a_damaged_cso_is_an_error_never_padded_bytes() {
        let image: Vec<u8> = (0..3 * 2048).map(|i| (i % 13) as u8).collect();
        let mut cso = test_cso(&image);
        // The second block's index entry pointing into the index itself.
        cso[24 + 4..24 + 8].copy_from_slice(&8u32.to_le_bytes());
        let mut c = Cso::open(io::Cursor::new(cso)).unwrap().unwrap();
        let mut b = vec![0u8; 2048];
        c.seek(SeekFrom::Start(2048)).unwrap();
        assert!(c.read_exact(&mut b).is_err());
    }

    #[test]
    fn a_param_sfo_gives_its_disc_id() {
        let sfo = test_sfo(&[("CATEGORY", "UG"), ("DISC_ID", "ULUS10041"), ("TITLE", "Lumines")]);
        assert_eq!(sfo_value(&sfo, "DISC_ID").as_deref(), Some("ULUS10041"));
        assert_eq!(sfo_value(&sfo, "TITLE").as_deref(), Some("Lumines"));
        assert_eq!(sfo_value(&sfo, "NOPE"), None);
        assert_eq!(sfo_value(b"\0PSF", "DISC_ID"), None);
        let mut cut = sfo.clone();
        cut.truncate(30);
        assert_eq!(sfo_value(&cut, "DISC_ID"), None);
        // A data table said to start near the end of the address space.
        let mut far = sfo.clone();
        far[0x0C..0x10].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
        assert_eq!(sfo_value(&far, "DISC_ID"), None);
    }

    #[test]
    fn sheet_references_cannot_escape_directory_or_follow_external_symlinks() {
        let dir = crate::testutil::TestDir::new("disc-sheet-bounds");
        let outside = dir.join("outside/secret.bin");
        std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
        std::fs::write(&outside, b"secret-data").unwrap();

        let roms = dir.join("roms/psx");
        std::fs::create_dir_all(roms.join("sub")).unwrap();
        let inside = roms.join("sub/disc1.bin");
        std::fs::write(&inside, b"inside-data").unwrap();
        let sub_cue = roms.join("sub/disc1.cue");
        std::fs::write(&sub_cue, "FILE \"disc1.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n").unwrap();
        let ok_m3u = roms.join("ok.m3u");
        std::fs::write(&ok_m3u, "sub/disc1.cue\n").unwrap();

        // Legitimate nested sheet within the sheet's directory resolves to the canonicalized file.
        let resolved = source_of(&ok_m3u, false, &|| false).expect("valid in-tree m3u resolves");
        assert_eq!(resolved.path, std::fs::canonicalize(&inside).unwrap());

        // Parent traversal (`..`) outside the sheet's directory is rejected.
        let rel_escape = roms.join("escape.cue");
        std::fs::write(&rel_escape, "FILE \"../../outside/secret.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n").unwrap();
        assert_eq!(source_of(&rel_escape, false, &|| false), None);

        // Absolute path reference is rejected.
        let abs_escape = roms.join("abs.cue");
        std::fs::write(&abs_escape, format!("FILE \"{}\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n", outside.display())).unwrap();
        assert_eq!(source_of(&abs_escape, false, &|| false), None);

        // Non-regular file (directory) target is rejected.
        let dir_cue = roms.join("dir.cue");
        std::fs::write(&dir_cue, "FILE \"sub\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n").unwrap();
        assert_eq!(source_of(&dir_cue, false, &|| false), None);

        // Symlink inside the ROM folder pointing outside is rejected after canonicalization.
        #[cfg(unix)]
        {
            let link = roms.join("link.bin");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            let sym_cue = roms.join("sym.cue");
            std::fs::write(&sym_cue, "FILE \"link.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n").unwrap();
            assert_eq!(source_of(&sym_cue, false, &|| false), None);

            // Symlink ENTRY sheet pointing outside the ROM folder is ALSO rejected before reading it!
            let outside_cue = dir.join("outside/secret.cue");
            std::fs::write(&outside_cue, "FILE \"secret.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n").unwrap();
            let entry_escape = roms.join("entry_escape.cue");
            std::os::unix::fs::symlink(&outside_cue, &entry_escape).unwrap();
            assert_eq!(source_of(&entry_escape, false, &|| false), None, "entry sheet symlink outside root must be blocked");

            // Entry sheet symlink pointing INSIDE the ROM folder still resolves cleanly.
            let entry_internal = roms.join("entry_internal.cue");
            std::os::unix::fs::symlink(&sub_cue, &entry_internal).unwrap();
            let internal_res = resolve_of(&entry_internal, false, &|| false).unwrap().expect("in-tree entry symlink resolves");
            assert_eq!(internal_res.source.path, std::fs::canonicalize(&inside).unwrap());
            assert_eq!(internal_res.metadata().len(), b"inside-data".len() as u64);

            // FIFO entry sheet and FIFO target track are rejected immediately without blocking!
            let fifo_sheet = roms.join("trap.cue");
            let c_fifo_sheet = cstring_os(fifo_sheet.as_os_str()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c_fifo_sheet.as_ptr(), 0o600) }, 0, "create fifo sheet");
            assert_eq!(source_of(&fifo_sheet, false, &|| false), None, "FIFO entry sheet must be rejected without blocking");

            let fifo_bin = roms.join("trap.bin");
            let c_fifo_bin = cstring_os(fifo_bin.as_os_str()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c_fifo_bin.as_ptr(), 0o600) }, 0, "create fifo bin");
            let fifo_ref_cue = roms.join("ref_fifo.cue");
            std::fs::write(&fifo_ref_cue, "FILE \"trap.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n").unwrap();
            assert_eq!(source_of(&fifo_ref_cue, false, &|| false), None, "FIFO track target must be rejected without blocking");
            assert_eq!(source_of(&fifo_bin, false, &|| false), None, "direct FIFO ROM must be rejected without blocking");

            // Same-handle TOCTOU guard: once `resolve_of` returns a verified handle, swapping the path on disk
            // with an external symlink or different file does NOT affect metadata or reads on that handle!
            let swap_bin = roms.join("swap.bin");
            std::fs::write(&swap_bin, b"ORIGINAL-VERIFIED-BYTES").unwrap();
            let swap_cue = roms.join("swap.cue");
            std::fs::write(&swap_cue, "FILE \"swap.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n").unwrap();
            let verified = resolve_of(&swap_cue, false, &|| false).unwrap().expect("resolved verified handle");
            assert_eq!(verified.metadata().len(), b"ORIGINAL-VERIFIED-BYTES".len() as u64);
            std::fs::remove_file(&swap_bin).unwrap();
            std::os::unix::fs::symlink(&outside, &swap_bin).unwrap();
            let opened = open_resolved(verified, false, || false).unwrap().expect("open_resolved uses verified handle");
            let Opened::Track(mut r) = opened else { panic!("expected track") };
            let mut got = Vec::new();
            r.read_to_end(&mut got).unwrap();
            assert_eq!(got, b"ORIGINAL-VERIFIED-BYTES", "header/track read must use the verified handle, not reopen the swapped path");
        }
    }
}
