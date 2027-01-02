//! Soft-patching (docs/user/patches-msu1.md, docs/HOST.md "Patches"): a fan translation or ROM hack as an
//! `.ips`, `.bps` or `.ups` file next to the game (`Game.sfc` and `Game.ips`) or in its `patches/` folder
//! (`patches/Game/Translation.bps`) is applied in memory when pocket-core starts the game, before the core sees it.
//! The file on the card stays as it is.
//!
//! - Which patches: beside the game (`<name>.ips`, `<name>.bps`, `<name>.ups` and stacked `<name>.ips1`…), flat under
//!   `patches/<name>.<ext>`, or named files inside `patches/<name>/` ([`find_all`]). The player picks between the
//!   original and any patch on the game card; choices live in `<data>/softpatches.json`.
//! - The formats: IPS with its run-length records and the truncate extension, BPS and UPS with their three CRC-32
//!   checks ([`ips`], [`bps`], [`ups`], [`inspect`]). A BPS or UPS made for another version of the game is refused
//!   before anything is written ([`Error::OtherVersion`]).
//! - A patch that doesn't apply stops the start with a sentence for the player ([`message`]); the game never starts
//!   unpatched without a word. pocket-ui shows it where a game that didn't start is shown (`notice`), and doesn't hand
//!   the game to RetroArch after it ([`is_refusal`], `fallback::should_retry`).
//! - Cores that take the game's bytes get the patched bytes ([`for_core`]). Cores that open the file themselves
//!   (`need_fullpath`) get a patched copy in `/tmp/pocket-core-patched-<pid>/` under the game's file name ([`TempDir`]),
//!   removed when the game ends; [`clean_stale`] removes what a killed run left. Disc images, playlists, folders and
//!   zips a core opens itself (arcade sets) are not patched: they are refused with the reason.
//! - Saves and states are isolated per patch under a deterministic key (`<stem>.patch-<8hex>`, [`patch_key`],
//!   [`save_stem`]): the unmodified game's saves and every patch's saves stay apart and never overwrite each other.
//! - RetroAchievements hashes the patched game, as RetroArch does (`achievements::hash_rom` calls [`patched_content`]):
//!   the unpatched game's hash is never sent for a patched one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::moments::outside::{Exclusion, IfTaken, MovedTo};
use crate::moments::Family;

/// Largest patched game pocket-core builds (a BPS or UPS names its size; a bigger one is refused before allocating).
pub const MAX_OUTPUT: usize = 128 << 20;
/// Largest patch file read.
pub const MAX_PATCH: u64 = 64 << 20;
/// Subfolder beside a ROM holding named patches (`patches/<rom stem>/<patch>.bps`).
pub const PATCHES_DIR: &str = "patches";
/// Persisted per-game patch choices under `<data>/softpatches.json`.
pub const CHOICES_FILE: &str = "softpatches.json";
/// Persisted one-time pre-0.10 migration markers under `<data>/softpatch-migrated.json`.
pub const MIGRATED_FILE: &str = "softpatch-migrated.json";
/// Choice value meaning play the unmodified original ROM even when patches exist.
pub const CHOICE_NONE: &str = "none";
/// Environment variable passed from pocket-ui to pocket-core to lock in the active patch choice for a launch.
pub const ENV_CHOICE: &str = "POCKET_SOFTPATCH";
/// With it: what those patches held when pocket-ui chose them ([`Edition::proof`]).
pub const ENV_PROOF: &str = "POCKET_SOFTPATCH_PROOF";
/// Maximum byte length of an isolated save stem so `.pstate.auto.z.taken.retry` always fits within 255 bytes.
const MAX_SAVE_STEM: usize = 210;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Ips,
    Bps,
    Ups,
}

impl Format {
    /// In the order RetroArch looks for them.
    pub const ALL: [Format; 3] = [Format::Ips, Format::Bps, Format::Ups];

    pub fn ext(self) -> &'static str {
        match self {
            Format::Ips => "ips",
            Format::Bps => "bps",
            Format::Ups => "ups",
        }
    }

    /// The format of a patch file by its ending, a stacked one's number left off ("ips2").
    pub fn of(path: &Path) -> Option<Format> {
        let ext = path.extension()?.to_str()?.trim_end_matches(|c: char| c.is_ascii_digit()).to_ascii_lowercase();
        Format::ALL.into_iter().find(|f| f.ext() == ext)
    }
}

/// Why a patch didn't apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// BPS, UPS: the game is not the one the patch was made for (its size or checksum differs).
    OtherVersion,
    /// Not a patch of its kind, cut short, a checksum of the patch or of the result that doesn't match, a copy from
    /// outside the game. The text is for the log.
    Damaged(&'static str),
    /// The patched game would be bigger than [`MAX_OUTPUT`].
    TooBig,
}

/// Applies `patch` of `format` to `source`.
pub fn apply(format: Format, patch: &[u8], source: &[u8]) -> Result<Vec<u8>, Error> {
    match format {
        Format::Ips => ips(patch, source),
        Format::Bps => bps(patch, source),
        Format::Ups => ups(patch, source),
    }
}

fn be(b: &[u8]) -> usize {
    b.iter().fold(0, |n, &x| n << 8 | x as usize)
}

/// IPS: "PATCH", records of a 3-byte offset, a 2-byte size and that many bytes (size 0: a 2-byte count and one byte
/// repeated, run-length), "EOF". Three more bytes after "EOF" are the size to cut the game to (Lunar IPS's truncate
/// extension). A record past the end makes the game longer, filled with zeros. IPS has no checksums.
pub fn ips(patch: &[u8], source: &[u8]) -> Result<Vec<u8>, Error> {
    let cut = Error::Damaged("the IPS patch is cut short");
    if !patch.starts_with(b"PATCH") {
        return Err(Error::Damaged("not an IPS patch"));
    }
    let mut out = source.to_vec();
    let mut at = 5;
    loop {
        let head = patch.get(at..at + 3).ok_or(cut)?;
        if head == b"EOF" {
            at += 3;
            break;
        }
        let offset = be(head);
        let size = be(patch.get(at + 3..at + 5).ok_or(cut)?);
        at += 5;
        let (len, bytes) = if size == 0 {
            let rle = patch.get(at..at + 3).ok_or(cut)?;
            at += 3;
            (be(&rle[..2]), None)
        } else {
            let bytes = patch.get(at..at + size).ok_or(cut)?;
            at += size;
            (size, Some(bytes))
        };
        let end = offset + len;
        if end > MAX_OUTPUT {
            return Err(Error::TooBig);
        }
        if end > out.len() {
            out.resize(end, 0);
        }
        match bytes {
            Some(b) => out[offset..end].copy_from_slice(b),
            None => out[offset..end].fill(patch[at - 1]),
        }
    }
    if let Some(size) = patch.get(at..at + 3).filter(|_| patch.len() == at + 3) {
        out.truncate(be(size));
    }
    Ok(out)
}

/// The variable-length numbers of BPS and UPS, read from a patch.
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn byte(&mut self) -> Result<u8, Error> {
        let b = *self.data.get(self.at).ok_or(Error::Damaged("the patch is cut short"))?;
        self.at += 1;
        Ok(b)
    }

    fn take(&mut self, n: usize) -> Result<&[u8], Error> {
        let end = self.at.checked_add(n).ok_or(Error::Damaged("the patch is cut short"))?;
        let b = self.data.get(self.at..end).ok_or(Error::Damaged("the patch is cut short"))?;
        self.at = end;
        Ok(b)
    }

    /// beat's number: 7 bits a byte, the high bit set on the last one, each further byte adding one more step.
    fn number(&mut self) -> Result<usize, Error> {
        let big = Error::Damaged("a number in the patch is too big");
        let (mut n, mut shift) = (0u64, 1u64);
        loop {
            let x = self.byte()?;
            n = ((x & 0x7f) as u64).checked_mul(shift).and_then(|v| n.checked_add(v)).ok_or(big)?;
            if x & 0x80 != 0 {
                return usize::try_from(n).map_err(|_| big);
            }
            shift = shift.checked_mul(128).ok_or(big)?;
            n = n.checked_add(shift).ok_or(big)?;
        }
    }

    /// A relative offset of BPS: the lowest bit is the sign.
    fn offset(&mut self) -> Result<(bool, usize), Error> {
        let n = self.number()?;
        Ok((n & 1 != 0, n >> 1))
    }
}

/// The three CRC-32s at the end of a BPS or UPS (game before, game after, the patch up to its own), and the part of
/// the patch before them. The patch's own checksum is checked here.
fn footer<'a>(patch: &'a [u8], magic: &[u8]) -> Result<(&'a [u8], u32, u32), Error> {
    if !patch.starts_with(magic) || patch.len() < magic.len() + 12 {
        return Err(Error::Damaged("not a patch of its kind"));
    }
    let le = |at: usize| u32::from_le_bytes(patch[at..at + 4].try_into().unwrap());
    let n = patch.len();
    if crc32fast::hash(&patch[..n - 4]) != le(n - 4) {
        return Err(Error::Damaged("the patch doesn't match its checksum"));
    }
    Ok((&patch[..n - 12], le(n - 12), le(n - 8)))
}

fn moved(at: usize, (back, by): (bool, usize)) -> Result<usize, Error> {
    if back { at.checked_sub(by) } else { at.checked_add(by) }.ok_or(Error::Damaged("the patch copies from outside the game"))
}

/// BPS (beat): sizes and metadata, then commands that copy from the game, from the patch, or from what is already
/// written; checksums of the game before and after and of the patch itself.
pub fn bps(patch: &[u8], source: &[u8]) -> Result<Vec<u8>, Error> {
    let (body, source_crc, target_crc) = footer(patch, b"BPS1")?;
    let mut r = Reader { data: body, at: 4 };
    let (source_size, target_size) = (r.number()?, r.number()?);
    let meta = r.number()?;
    r.take(meta)?;
    if source_size != source.len() || crc32fast::hash(source) != source_crc {
        return Err(Error::OtherVersion);
    }
    if target_size > MAX_OUTPUT {
        return Err(Error::TooBig);
    }
    let outside = Error::Damaged("the patch copies from outside the game");
    let mut out = Vec::with_capacity(target_size);
    let (mut from_source, mut from_target) = (0usize, 0usize);
    while r.at < body.len() {
        let n = r.number()?;
        let len = (n >> 2) + 1;
        if len > target_size - out.len() {
            return Err(Error::Damaged("the patch writes past the end of the game"));
        }
        match n & 3 {
            // SourceRead: the game's bytes where the output is.
            0 => {
                let at = out.len();
                out.extend_from_slice(source.get(at..at + len).ok_or(outside)?);
            }
            // TargetRead: bytes from the patch.
            1 => out.extend_from_slice(r.take(len)?),
            // SourceCopy: from anywhere in the game.
            2 => {
                from_source = moved(from_source, r.offset()?)?;
                let end = from_source.checked_add(len).ok_or(outside)?;
                out.extend_from_slice(source.get(from_source..end).ok_or(outside)?);
                from_source = end;
            }
            // TargetCopy: from what is written, byte by byte (it may overlap, as a run).
            _ => {
                from_target = moved(from_target, r.offset()?)?;
                for _ in 0..len {
                    let b = *out.get(from_target).ok_or(outside)?;
                    out.push(b);
                    from_target += 1;
                }
            }
        }
    }
    if out.len() != target_size || crc32fast::hash(&out) != target_crc {
        return Err(Error::Damaged("the patched game doesn't match the patch's checksum"));
    }
    Ok(out)
}

/// UPS: sizes, then runs of bytes to XOR into the game, each after a gap and ended by a zero; the same checksums as
/// BPS. Only forwards (the game the patch was made for, to the patched one), as RetroArch applies it.
pub fn ups(patch: &[u8], source: &[u8]) -> Result<Vec<u8>, Error> {
    let (body, source_crc, target_crc) = footer(patch, b"UPS1")?;
    let mut r = Reader { data: body, at: 4 };
    let (source_size, target_size) = (r.number()?, r.number()?);
    if source_size != source.len() || crc32fast::hash(source) != source_crc {
        return Err(Error::OtherVersion);
    }
    if target_size > MAX_OUTPUT {
        return Err(Error::TooBig);
    }
    let mut out = vec![0u8; target_size];
    let n = source.len().min(target_size);
    out[..n].copy_from_slice(&source[..n]);
    let mut pos = 0usize;
    while r.at < body.len() {
        pos = pos.checked_add(r.number()?).ok_or(Error::Damaged("a number in the patch is too big"))?;
        loop {
            let x = r.byte()?;
            // Bytes past the end of a game that shrinks are skipped, as in beat's reference; the checksum decides.
            if let Some(b) = out.get_mut(pos) {
                *b ^= x;
            }
            pos = pos.saturating_add(1);
            if x == 0 {
                break;
            }
        }
    }
    if crc32fast::hash(&out) != target_crc {
        return Err(Error::Damaged("the patched game doesn't match the patch's checksum"));
    }
    Ok(out)
}

/// Header and checksum metadata read from a patch file without applying it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PatchMeta {
    pub format: Format,
    pub source_size: Option<usize>,
    pub target_size: Option<usize>,
    pub source_crc: Option<u32>,
    pub target_crc: Option<u32>,
}

/// Validates a patch's structure (and checksum for BPS/UPS) and extracts source/target sizes and CRC-32s when present.
pub fn inspect(format: Format, patch: &[u8]) -> Result<PatchMeta, Error> {
    match format {
        Format::Ips => {
            if !patch.starts_with(b"PATCH") {
                return Err(Error::Damaged("not an IPS patch"));
            }
            let cut = Error::Damaged("the IPS patch is cut short");
            let mut at = 5;
            loop {
                let head = patch.get(at..at + 3).ok_or(cut)?;
                if head == b"EOF" {
                    break;
                }
                let size = be(patch.get(at + 3..at + 5).ok_or(cut)?);
                at += 5;
                if size == 0 {
                    patch.get(at..at + 3).ok_or(cut)?;
                    at += 3;
                } else {
                    patch.get(at..at + size).ok_or(cut)?;
                    at += size;
                }
            }
            Ok(PatchMeta { format, source_size: None, target_size: None, source_crc: None, target_crc: None })
        }
        Format::Bps => {
            let (body, source_crc, target_crc) = footer(patch, b"BPS1")?;
            let mut r = Reader { data: body, at: 4 };
            let (source_size, target_size) = (r.number()?, r.number()?);
            let meta = r.number()?;
            r.take(meta)?;
            if target_size > MAX_OUTPUT {
                return Err(Error::TooBig);
            }
            Ok(PatchMeta {
                format,
                source_size: Some(source_size),
                target_size: Some(target_size),
                source_crc: Some(source_crc),
                target_crc: Some(target_crc),
            })
        }
        Format::Ups => {
            let (body, source_crc, target_crc) = footer(patch, b"UPS1")?;
            let mut r = Reader { data: body, at: 4 };
            let (source_size, target_size) = (r.number()?, r.number()?);
            if target_size > MAX_OUTPUT {
                return Err(Error::TooBig);
            }
            Ok(PatchMeta {
                format,
                source_size: Some(source_size),
                target_size: Some(target_size),
                source_crc: Some(source_crc),
                target_crc: Some(target_crc),
            })
        }
    }
}

/// One selectable patch edition for a ROM (a single patch file or a numbered stack `.ips`, `.ips1`, …).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchEntry {
    /// Stable identifier saved in `<data>/softpatches.json` (e.g. `"Game.bps"` or `"patches/Game/Kaizo.bps"`).
    pub id: String,
    /// Human-readable label shown on the game card and patch picker.
    pub label: String,
    pub format: Format,
    /// Patch files applied in order.
    pub files: Vec<PathBuf>,
}

/// Collects `<dir>/<stem>.<ext>` and any consecutive `<dir>/<stem>.<ext>1`, `<dir>/<stem>.<ext>2`, …
fn collect_stack(dir: &Path, stem: &str, ext: &str) -> Option<Vec<PathBuf>> {
    let first = dir.join(format!("{stem}.{ext}"));
    if !first.is_file() {
        return None;
    }
    let mut list = vec![first];
    for i in 1.. {
        let next = dir.join(format!("{stem}.{ext}{i}"));
        if !next.is_file() {
            break;
        }
        list.push(next);
    }
    Some(list)
}

/// Every patch edition available for `rom`: beside-ROM stacks first (in RetroArch's IPS → BPS → UPS order), then flat
/// `patches/<stem>.<ext>`, then named patches inside `patches/<stem>/` sorted by name.
pub fn find_all(rom: &Path) -> Vec<PatchEntry> {
    let (Some(dir), Some(stem)) = (rom.parent(), rom.file_stem().and_then(|s| s.to_str())) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    // 1. Beside the ROM (`Game.ips`, `Game.bps`, `Game.ups` and their numbered stacks).
    for f in Format::ALL {
        for ext in [f.ext().to_string(), f.ext().to_ascii_uppercase()] {
            if let Some(files) = collect_stack(dir, stem, &ext) {
                let fname = name(&files[0]);
                out.push(PatchEntry { id: fname.clone(), label: fname, format: f, files });
                break;
            }
        }
    }
    let patches_root = dir.join(PATCHES_DIR);
    // 2. Flat inside `<dir>/patches/<stem>.<ext>`.
    if patches_root.is_dir() {
        for f in Format::ALL {
            for ext in [f.ext().to_string(), f.ext().to_ascii_uppercase()] {
                if let Some(files) = collect_stack(&patches_root, stem, &ext) {
                    let fname = name(&files[0]);
                    out.push(PatchEntry {
                        id: format!("{PATCHES_DIR}/{fname}"),
                        label: fname,
                        format: f,
                        files,
                    });
                    break;
                }
            }
        }
        // 3. Per-ROM subfolder `<dir>/patches/<stem>/*.{ips,bps,ups}`.
        let rom_patches = patches_root.join(stem);
        if rom_patches.is_dir() {
            let mut found: Vec<PathBuf> = std::fs::read_dir(&rom_patches)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file())
                .filter(|p| {
                    let fname = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    if fname.starts_with('.') {
                        return false;
                    }
                    // Base patch files only (skip numbered stack continuations like `.ips1`, collected below).
                    let Some(ext) = p.extension().and_then(|e| e.to_str()) else { return false };
                    let low = ext.to_ascii_lowercase();
                    Format::ALL.iter().any(|f| f.ext() == low)
                })
                .collect();
            found.sort_by_key(|p| name(p).to_ascii_lowercase());
            for first in found {
                let Some(f) = Format::of(&first) else { continue };
                let Some(pstem) = first.file_stem().and_then(|s| s.to_str()) else { continue };
                let Some(ext) = first.extension().and_then(|s| s.to_str()) else { continue };
                let Some(files) = collect_stack(&rom_patches, pstem, ext) else { continue };
                let fname = name(&first);
                let label = pstem.to_string();
                out.push(PatchEntry {
                    id: format!("{PATCHES_DIR}/{stem}/{fname}"),
                    label,
                    format: f,
                    files,
                });
            }
        }
    }
    out
}

/// The default patches for the game in `rom`, in the order they are applied; empty when there is none.
pub fn find(rom: &Path) -> Vec<PathBuf> {
    find_all(rom).into_iter().next().map(|e| e.files).unwrap_or_default()
}

/// Launch and edits always consult the card. Only the shelf may reuse a display snapshot.
fn load_choices(data_dir: &Path) -> Option<BTreeMap<String, String>> {
    let path = data_dir.join(CHOICES_FILE);
    match path.try_exists() {
        Ok(false) => Some(BTreeMap::new()),
        Ok(true) => crate::fsutil::read_json_or_backup(&path),
        Err(_) => None,
    }
}

pub fn launch_choice(data_dir: &Path, rom: &Path) -> Option<String> {
    Choices(std::sync::Arc::new(load_choices(data_dir)?)).get(rom).map(str::to_owned)
}

/// What tells two versions of a file apart without reading it: device, inode, size, change and modification time
/// (`None`: not there). A rewrite is a new file renamed over the old one (`fsutil::write_atomic`), a new inode.
type FileSig = Option<(u64, u64, u64, i64, i64, i64, i64)>;

#[cfg(test)]
thread_local! { static COARSE_CLOCK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

fn file_sig(path: &Path) -> FileSig {
    #[cfg(test)]
    if COARSE_CLOCK.with(|c| c.get()) {
        return std::fs::metadata(path).ok().map(|m| (1, 1, m.len(), 0, 0, 0, 0));
    }
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec()))
}

type ChoicesCache = std::collections::HashMap<PathBuf, ((FileSig, FileSig), std::time::Instant, std::sync::Arc<BTreeMap<String, String>>)>;

/// The parsed `softpatches.json` of each data folder, kept while the file and its backup are unchanged (`file_sig`).
/// The shelf asks for the choice of every spine it paints; reading and parsing the file for each one cost a frame
/// full of card reads. A change on the card shows by its signature; this process's own writes also drop the copy
/// (`forget_choices`), so a change made within one tick of a coarse card clock is never missed.
static CHOICES_CACHE: std::sync::Mutex<Option<ChoicesCache>> = std::sync::Mutex::new(None);
/// Counts `forget_choices`: what was read before one isn't kept after it.
static CHOICES_FORGOTTEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn shared_choices(data_dir: &Path) -> std::sync::Arc<BTreeMap<String, String>> {
    let file = data_dir.join(CHOICES_FILE);
    let sig = (file_sig(&file), file_sig(&crate::fsutil::backup_path(&file)));
    let forgotten = || CHOICES_FORGOTTEN.load(std::sync::atomic::Ordering::SeqCst);
    let before = forgotten();
    if let Some((seen, at, map)) = CHOICES_CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|c| c.get(data_dir)) {
        // Even a same-tick in-place edit on a coarse card eventually refreshes the display.
        if *seen == sig && at.elapsed() < std::time::Duration::from_secs(2) {
            return map.clone();
        }
    }
    // Read without the lock: the shelf never waits here for a thread whose card is slow.
    let map: std::sync::Arc<BTreeMap<String, String>> = std::sync::Arc::new(crate::fsutil::read_json_or_backup(&file).unwrap_or_default());
    note_choices_parsed();
    let mut cache = CHOICES_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if forgotten() == before {
        cache.get_or_insert_with(Default::default).insert(data_dir.to_path_buf(), (sig, std::time::Instant::now(), map.clone()));
    }
    map
}

/// Drops the kept copy of `<data>/softpatches.json` after this process wrote it or restored it.
pub fn invalidate_cache(data_dir: &Path) {
    forget_choices(data_dir);
}

/// Drops the kept copy of `<data>/softpatches.json` after this process wrote it.
fn forget_choices(data_dir: &Path) {
    let mut cache = CHOICES_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    CHOICES_FORGOTTEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    if let Some(c) = cache.as_mut() {
        c.remove(data_dir);
    }
}

#[cfg(test)]
fn note_choices_parsed() {
    CHOICES_PARSED.with(|n| n.set(n.get() + 1));
}

#[cfg(not(test))]
fn note_choices_parsed() {}

#[cfg(test)]
thread_local! {
    /// Tests: how often this thread read and parsed a `softpatches.json`.
    static CHOICES_PARSED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Portable key for `<data>/softpatches.json` and migration markers: relative to the ROM root (`roms/`,
/// `games-external/`, `games-internal/`) when present so moving an SD card between mount paths preserves patch
/// choices, falling back to the full path otherwise.
pub fn choice_key(rom: &Path) -> String {
    let comps: Vec<String> = rom
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if let Some(pos) = comps.iter().rposition(|c| {
        c.eq_ignore_ascii_case("roms")
            || c.eq_ignore_ascii_case("games-external")
            || c.eq_ignore_ascii_case("games-internal")
    }) {
        if pos + 1 < comps.len() {
            return comps[pos + 1..].join("/");
        }
    }
    rom.to_string_lossy().into_owned()
}

/// Snapshot of `<data>/softpatches.json` loaded once for batch scans (shelf/Big Shelf moment refreshes) so
/// scanning a large library never re-reads the JSON file per game.
#[derive(Clone, Debug, Default)]
pub struct Choices(std::sync::Arc<BTreeMap<String, String>>);

impl Choices {
    pub fn load(data_dir: &Path) -> Self {
        Self(shared_choices(data_dir))
    }

    pub fn get(&self, rom: &Path) -> Option<&str> {
        let portable = choice_key(rom);
        self.0
            .get(&portable)
            .or_else(|| self.0.get(rom.to_string_lossy().as_ref()))
            .map(String::as_str)
    }

    pub fn active_entry(&self, rom: &Path) -> Option<PatchEntry> {
        resolve_entry(rom, self.get(rom))
    }

    pub fn active_patches(&self, rom: &Path) -> Vec<PathBuf> {
        self.active_entry(rom).map(|e| e.files).unwrap_or_default()
    }
}

/// The saved patch choice for `rom`: `None` (automatic), `Some("none")` (original), or `Some(entry.id)`.
pub fn selected_choice(data_dir: &Path, rom: &Path) -> Option<String> {
    Choices::load(data_dir).get(rom).map(str::to_string)
}

/// Saves the player's patch choice for `rom` (`None` resets to automatic, `Some(CHOICE_NONE)` plays unpatched).
pub fn set_selected_choice(data_dir: &Path, rom: &Path, choice: Option<&str>) -> bool {
    // A separate lock survives the atomic replacement of either JSON file.
    if std::fs::create_dir_all(data_dir).is_err() { return false; }
    let Ok(lock) = std::fs::OpenOptions::new().create(true).truncate(false).write(true)
        .open(data_dir.join("softpatches.lock")) else { return false };
    if lock.lock().is_err() { return false; }
    let Some(mut map) = load_choices(data_dir) else { return false };
    let key = choice_key(rom);
    let raw = rom.to_string_lossy().into_owned();
    if raw != key {
        map.remove(&raw);
    }
    match choice {
        Some(v) if !v.is_empty() => {
            map.insert(key, v.to_string());
        }
        _ => {
            map.remove(&key);
        }
    }
    let file = data_dir.join(CHOICES_FILE);
    let ok = if map.is_empty() {
        crate::fsutil::remove_json(&file)
    } else {
        crate::fsutil::write_json(&file, &map).is_ok()
    };
    forget_choices(data_dir);
    ok
}

/// Resolves the active [`PatchEntry`] for `rom` given an explicit `choice` (`None` = auto, `Some("none")` = original,
/// `Some(id)` = that entry). A chosen patch that isn't there any more stays the choice, with a file that can't be read: its
/// saves are neither the Original's nor another patch's, and a start says so ([`gone`]).
pub fn resolve_entry(rom: &Path, choice: Option<&str>) -> Option<PatchEntry> {
    match choice {
        Some(CHOICE_NONE) => None,
        Some(id) if !id.is_empty() => find_all(rom).into_iter().find(|e| e.id == id).or_else(|| Some(missing_entry(rom, id))),
        _ => find_all(rom).into_iter().next(),
    }
}

fn missing_entry(rom: &Path, id: &str) -> PatchEntry {
    let within = Path::new(id).components().filter(|c| matches!(c, std::path::Component::Normal(_))).collect::<PathBuf>();
    let file = rom.parent().unwrap_or(Path::new("")).join(within);
    PatchEntry { id: id.into(), label: name(&file), format: Format::of(&file).unwrap_or(Format::Ips), files: vec![file] }
}

/// Active [`PatchEntry`] for `rom` according to `<data>/softpatches.json`.
pub fn active_entry(data_dir: &Path, rom: &Path) -> Option<PatchEntry> {
    let choice = selected_choice(data_dir, rom);
    resolve_entry(rom, choice.as_deref())
}

/// Active patch files for `rom` according to `<data>/softpatches.json`; while it plays, those it was started with
/// ([`Edition::hold`]).
pub fn active_patches(data_dir: &Path, rom: &Path) -> Vec<PathBuf> {
    if let Some(files) = held_files(rom) {
        return files;
    }
    resolve_entry(rom, launch_choice(data_dir, rom).as_deref()).map(|e| e.files).unwrap_or_default()
}

/// Active patch files for a `pocket-core` launch: honours [`ENV_CHOICE`] when set by `pocket-ui`, else falls back to
/// `<data>/softpatches.json`.
pub fn active_patches_for_launch(data_dir: &Path, rom: &Path) -> Vec<PathBuf> {
    if let Some(files) = held_files(rom) {
        return files;
    }
    if let Ok(env_choice) = std::env::var(ENV_CHOICE) {
        let choice = if env_choice.is_empty() { None } else { Some(env_choice.as_str()) };
        return resolve_entry(rom, choice).map(|e| e.files).unwrap_or_default();
    }
    active_patches(data_dir, rom)
}

// ---- One start, one edition -------------------------------------------------------------------------------------------

/// What a start plays: decided once, with what the patches held then. Everything of that game goes by it until the game
/// ends, whatever happens to the files or the choice meanwhile.
#[derive(Clone, Debug)]
pub struct Edition {
    rom: PathBuf,
    /// The entry's id, or [`CHOICE_NONE`].
    pub choice: String,
    /// The patch's name for the player; None for the Original.
    pub label: Option<String>,
    pub files: Vec<PathBuf>,
    held: Vec<HeldPatch>,
}

/// One patch as it was read.
#[derive(Clone, Debug)]
struct HeldPatch {
    path: PathBuf,
    id: [u8; 32],
    /// Its size and time, for the marks (`frozen::patch_stack_of`).
    stamp: Option<(u64, u64)>,
    bytes: std::sync::Arc<Vec<u8>>,
}

/// Why a start has no edition. Nothing else may play in its place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoEdition {
    /// The file with the choices can't be read.
    Choice,
    /// The chosen patch isn't there any more.
    Gone(String),
    /// It is there, and can't be read as one.
    Damaged(String),
    /// Another file by now than the one that pocket-ui chose.
    Changed(String),
}

impl NoEdition {
    /// The sentence for the player; [`is_refusal`] knows all of them.
    pub fn words(&self) -> String {
        match self {
            NoEdition::Choice => CHOICE_UNREAD.into(),
            NoEdition::Gone(patch) => gone(patch),
            NoEdition::Damaged(patch) => message(Refusal::Damaged, patch),
            NoEdition::Changed(patch) => format!("The patch {patch} changed while the game was starting. {START_AGAIN}"),
        }
    }
}

const CHOICE_UNREAD: &str = "pocket-ui can't read which patch this game plays with. Check the SD card and start the game again.";
const START_AGAIN: &str = "Start the game again.";
const CHOOSE_AGAIN: &str = "Choose another patch or the original on the game's page.";

/// The sentence for a chosen patch that isn't there any more.
pub fn gone(patch: &str) -> String {
    format!("The patch {patch} isn't on the SD card any more. {CHOOSE_AGAIN}")
}

static HELD: std::sync::Mutex<BTreeMap<PathBuf, Vec<HeldPatch>>> = std::sync::Mutex::new(BTreeMap::new());

fn held_files(rom: &Path) -> Option<Vec<PathBuf>> {
    let all = HELD.lock().unwrap_or_else(|e| e.into_inner());
    all.get(rom).map(|held| held.iter().map(|h| h.path.clone()).collect())
}

fn held_patch(patch: &Path) -> Option<HeldPatch> {
    let all = HELD.lock().unwrap_or_else(|e| e.into_inner());
    all.values().flatten().find(|h| h.path == patch).cloned()
}

/// Size and time of a patch, as it was read for the game that plays with it.
pub(crate) fn patch_stamp(patch: &Path) -> Option<(u64, u64)> {
    match held_patch(patch) {
        Some(h) => h.stamp,
        None => crate::frozen::rom_stamp(patch),
    }
}

impl HeldPatch {
    fn read(path: &Path) -> std::io::Result<HeldPatch> {
        use sha2::Digest;
        use std::io::Read;
        let bad = || std::io::Error::from(std::io::ErrorKind::InvalidData);
        let file = std::fs::File::open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() > MAX_PATCH {
            return Err(bad());
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        file.take(MAX_PATCH + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != meta.len() {
            return Err(bad());
        }
        let stamp = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|t| (meta.len(), t.as_secs()));
        Ok(HeldPatch { path: path.into(), id: sha2::Sha256::digest(&bytes).into(), stamp, bytes: std::sync::Arc::new(bytes) })
    }
}

impl Edition {
    /// The edition that `<data>/softpatches.json` has for `rom` now.
    pub fn chosen(data_dir: &Path, rom: &Path) -> Result<Edition, NoEdition> {
        let choices = load_choices(data_dir).ok_or(NoEdition::Choice)?;
        Self::of(rom, Choices(std::sync::Arc::new(choices)).get(rom))
    }

    /// The one pocket-ui started this player with; started by itself, a player chooses as pocket-ui does.
    pub fn for_player(data_dir: &Path, rom: &Path) -> Result<Edition, NoEdition> {
        Self::as_told(data_dir, rom, std::env::var(ENV_CHOICE).ok(), std::env::var(ENV_PROOF).ok())
    }

    fn as_told(data_dir: &Path, rom: &Path, choice: Option<String>, proof: Option<String>) -> Result<Edition, NoEdition> {
        let edition = match choice {
            Some(choice) => Self::of(rom, Some(choice.as_str()).filter(|c| !c.is_empty()))?,
            None => Self::chosen(data_dir, rom)?,
        };
        match proof {
            Some(proof) if proof != edition.proof() => Err(NoEdition::Changed(edition.label.unwrap_or_else(|| name(rom)))),
            _ => Ok(edition),
        }
    }

    fn of(rom: &Path, choice: Option<&str>) -> Result<Edition, NoEdition> {
        let Some(entry) = resolve_entry(rom, choice) else {
            return Ok(Edition { rom: rom.into(), choice: CHOICE_NONE.into(), label: None, files: Vec::new(), held: Vec::new() });
        };
        let read = |p: &PathBuf| {
            HeldPatch::read(p).map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => NoEdition::Gone(name(p)),
                _ => NoEdition::Damaged(name(p)),
            })
        };
        let held = entry.files.iter().map(read).collect::<Result<Vec<_>, _>>()?;
        Ok(Edition { rom: rom.into(), choice: entry.id, label: Some(entry.label), files: entry.files, held })
    }

    /// The whole content of its patches in their order, as a checksum each. Empty for the Original.
    pub fn proof(&self) -> String {
        self.held.iter().map(|h| h.id.iter().map(|b| format!("{b:02x}")).collect::<String>()).collect::<Vec<_>>().join(",")
    }

    /// For the player that gets this start.
    pub fn env(&self) -> [(&'static str, String); 2] {
        [(ENV_CHOICE, self.choice.clone()), (ENV_PROOF, self.proof())]
    }

    /// From here on this process sees the game with these patches and what they held, until [`release`]. `to_play`: also
    /// what the core gets is made from those very bytes.
    pub fn hold(&self, to_play: bool) {
        let mut held = self.held.clone();
        if !to_play {
            for h in &mut held {
                h.bytes = Default::default();
            }
        }
        HELD.lock().unwrap_or_else(|e| e.into_inner()).insert(self.rom.clone(), held);
    }
}

/// The game is over, or never started: its next start chooses again.
pub fn release(rom: &Path) {
    HELD.lock().unwrap_or_else(|e| e.into_inner()).remove(rom);
}

/// Scope prefix for a patch file path: beside the ROM (`side:`), flat under `patches/` (`dir:`), or in
/// `patches/<stem>/` (`sub:`).
fn patch_scope(p: &Path) -> &'static str {
    let parent_name = p.parent().and_then(|d| d.file_name()).and_then(|n| n.to_str()).unwrap_or("");
    let grandparent_name = p.parent().and_then(|d| d.parent()).and_then(|d| d.file_name()).and_then(|n| n.to_str()).unwrap_or("");
    if grandparent_name.eq_ignore_ascii_case(PATCHES_DIR) {
        "sub:"
    } else if parent_name.eq_ignore_ascii_case(PATCHES_DIR) {
        "dir:"
    } else {
        "side:"
    }
}

/// Deterministic, filesystem-safe save isolation key for a non-empty patch stack (`patch-<8hex>`): an edition is what its
/// patches hold, in the order they are applied. Two patches that differ (also two files whose names differ only in case,
/// or a patch replaced under the same name) never share saves; the same patches on another card, under another name or
/// in another of the patch places, are the same edition and find their saves.
pub fn patch_key(patches: &[PathBuf]) -> Option<String> {
    use sha2::Digest;
    if patches.is_empty() {
        return None;
    }
    let mut hasher = sha2::Sha256::new();
    hasher.update(b"pocket-ui edition 2\0");
    for p in patches {
        match content_id(p) {
            Some(id) => hasher.update(id),
            // A patch that can't be read can't be applied either (the start refuses it); its saves must still never
            // be the original's or another edition's.
            None => {
                hasher.update(b"unreadable\0");
                hasher.update(p.as_os_str().as_encoded_bytes());
            }
        }
        hasher.update([0u8]);
    }
    let digest = hasher.finalize();
    Some(format!("patch-{:02x}{:02x}{:02x}{:02x}", digest[0], digest[1], digest[2], digest[3]))
}

/// What a patch file holds, as a SHA-256 of its bytes; remembered per file (device, inode, size and times) so a card,
/// a list or a start reads each patch once.
fn content_id(patch: &Path) -> Option<[u8; 32]> {
    use sha2::Digest;
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;
    type Stamp = (u64, u64, u64, [i64; 4]);
    type Seen = std::collections::HashMap<PathBuf, (Stamp, [u8; 32])>;
    static SEEN: std::sync::Mutex<Option<Seen>> = std::sync::Mutex::new(None);
    if let Some(h) = held_patch(patch) {
        return Some(h.id);
    }
    let meta = std::fs::metadata(patch).ok().filter(|m| m.is_file() && m.len() <= MAX_PATCH)?;
    let stamp = (meta.dev(), meta.ino(), meta.len(), [meta.mtime(), meta.mtime_nsec(), meta.ctime(), meta.ctime_nsec()]);
    if let Some((at, id)) = SEEN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(patch)) {
        if *at == stamp {
            return Some(*id);
        }
    }
    let mut hasher = sha2::Sha256::new();
    let mut file = std::fs::File::open(patch).ok()?.take(MAX_PATCH + 1);
    let mut buf = vec![0u8; 64 << 10];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        total += n as u64;
        hasher.update(&buf[..n]);
    }
    if total != meta.len() {
        return None;
    }
    let id: [u8; 32] = hasher.finalize().into();
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let map = seen.get_or_insert_with(Default::default);
    if map.len() > 4096 {
        map.clear();
    }
    map.insert(patch.to_path_buf(), (stamp, id));
    Some(id)
}

/// Outcome of a one-time pre-0.10 beside-ROM patch migration (`migrate_legacy`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MigrateOutcome {
    pub saves_copied: usize,
    pub states_copied: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct MigratedRecord {
    #[serde(default)]
    saves: bool,
    #[serde(default)]
    states: bool,
    /// The old files' mark proved them the hack's (kept for the game, `<key>:<rom>`): the mark moves with the states, and
    /// a save folder settled later (the Android player's own) still needs the proof.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    proven: bool,
    /// What the player said about one group of old files ([`Shared`]), under the place's own key. Older versions skip it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner: Option<Owner>,
    /// Nothing is left to do for `owner`. What comes to the place from now on is the Original's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    done: bool,
    /// The start of the edition's file names. It ends the move also when the patch isn't there any more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to: Option<String>,
    /// The very files that go there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    moves: Vec<Move>,
    /// The Continue's family as it was: `moments` keeps the list of its steps itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    family: Vec<Move>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    family_done: bool,
}

/// One file of a move: what comes after the common start of the game's names, and what it held when that was written down.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Move {
    end: String,
    len: u64,
    sha256: String,
}

#[derive(serde::Deserialize)]
struct RecentMarkRow {
    path: PathBuf,
    #[serde(default)]
    frozen: Option<crate::frozen::Mark>,
}

static MIGRATE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn read_recent_mark(data_dir: &Path, rom: &Path) -> Option<crate::frozen::Mark> {
    let rows: Vec<RecentMarkRow> = crate::fsutil::read_json_or_backup(&data_dir.join("recents.json"))?;
    rows.into_iter().find(|r| r.path == rom).and_then(|r| r.frozen)
}

/// What one move of [`migrate_legacy`] came to. Only `Failed` leaves the migration open for the next start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Copied {
    Done,
    /// Nothing to take over at that name.
    NoSource,
    /// The patched edition has its own file there already (also one written while the move ran): it stays, and the old
    /// file is set aside beside it (`<its name>.older`), out of the Original's way.
    TargetThere,
    /// The card refused a read or a write: nothing was placed, the migration runs again next time.
    Failed,
}

/// Moves the hack's pre-0.10 file `src` into its edition's place `dst` (one rename in the same folder, modification time
/// and all, so resume's SRAM-vs-state freshness check stays exact), never replacing a file at `dst`. A 0.9 start always
/// applied the patch beside the game, so a file proven to be the hack's must leave the Original's place: left there, the
/// Original would load the hack's save or moment. When the edition has its own file already, `src` is set aside as
/// `<dst>.older` (numbered when taken), which nothing loads.
fn take_over(src: &Path, dst: &Path) -> Copied {
    match std::fs::symlink_metadata(src) {
        Ok(m) if m.is_file() => {}
        Ok(_) => return Copied::NoSource,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Copied::NoSource,
        Err(_) => return Copied::Failed,
    }
    if let Some(parent) = dst.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return Copied::Failed;
        }
    }
    let synced = |at: &Path| {
        for dir in [src.parent(), at.parent()].into_iter().flatten() {
            crate::fsutil::sync_dir(dir);
        }
    };
    match crate::exfat_rename::rename_no_replace_fallback(src, dst) {
        Ok(()) => {
            synced(dst);
            return Copied::Done;
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Copied::Failed,
    }
    for n in 1..=16 {
        let aside = with_suffix(dst, &if n == 1 { ".older".to_string() } else { format!(".older{n}") });
        match crate::exfat_rename::rename_no_replace_fallback(src, &aside) {
            Ok(()) => {
                synced(&aside);
                return Copied::TargetThere;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Copied::Failed,
        }
    }
    Copied::Failed
}

fn with_suffix(base: &Path, suffix: &str) -> PathBuf {
    let mut p = base.as_os_str().to_os_string();
    p.push(suffix);
    PathBuf::from(p)
}

/// Tallies copies: how many landed, and whether any failed (then the migration stays open).
#[derive(Default)]
struct Tally {
    copied: usize,
    failed: bool,
}

impl Tally {
    fn add(&mut self, c: Copied) {
        match c {
            Copied::Done => self.copied += 1,
            Copied::Failed => self.failed = true,
            Copied::NoSource | Copied::TargetThere => {}
        }
    }

    fn pair(&mut self, src: &Path, dst: &Path) {
        self.add(take_over(src, dst));
        self.add(take_over(&crate::slots::preview_path(src), &crate::slots::preview_path(dst)));
    }
}

/// Short, stable name of a place (a save folder, a pair of state bases) for the migration's record.
fn place_tag(parts: &[&Path]) -> String {
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    for p in parts {
        hasher.update(p.as_os_str().as_encoded_bytes());
        hasher.update([0u8]);
    }
    let d = hasher.finalize();
    format!("{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}", d[0], d[1], d[2], d[3], d[4], d[5])
}

/// One-time safe migration for pre-0.10 beside-ROM patches (`Game.{ips,bps,ups}`):
///
/// Before 0.10, beside-ROM soft patches shared the unpatched `<stem>.srm`/`.rtc` and `<states>/<sys>/<stem>.*`
/// namespace. On the first access to the game after upgrading (any edition: the Original's start settles it too, see
/// [`legacy_stack`]), this moves progress the hack made into the isolated `<stem>.patch-<8hex>` namespace ([`take_over`],
/// never deleting, never replacing): the Original then starts from its own empty place instead of the hack's save or
/// moment. Only a mark proves which edition made the old files: the source's own mark beside its states
/// (`frozen_phone::read_mark`), else the recent list's (`recents_mark` or `recents.json`). A sidecar mark that says
/// otherwise is never overruled by the recent list.
/// - **States, Continue mark, slots, undo, Earlier:** moved when that mark was made from this ROM with this patch stack
///   by this `core` (a state of another core isn't this core's to load).
/// - **Battery saves (`.srm`, `.sav`, `.rtc`):** moved when that mark was made from this ROM with this patch stack. An
///   original that was played and only now got a patch keeps its save in the original's place: the hack starts fresh.
///
/// What is done is recorded in `<data>/softpatch-migrated.json` per patch, ROM and concrete place: the save folder for
/// battery saves, the legacy and patched state bases (with the core) for states. So a caller that looks at another place
/// (the card on Android before the player knows its folders) never closes the migration for the real one. A place is
/// recorded only once every move landed or wasn't needed; a refused read or write leaves it open for the next start.
pub fn migrate_legacy(
    data_dir: &Path,
    rom: &Path,
    core: &str,
    patches: &[PathBuf],
    save_dir: Option<&Path>,
    states: Option<(&Path, &Path)>,
    recents_mark: Option<&crate::frozen::Mark>,
) -> MigrateOutcome {
    migrate_legacy_holding(data_dir, rom, core, patches, save_dir, states, recents_mark, None)
}

/// [`migrate_legacy`] for a player, which holds the lock of one of the two places already (`moments::outside`). While a game
/// plays from either of them nothing is moved, and the migration stays open.
#[allow(clippy::too_many_arguments)]
pub fn migrate_legacy_holding(
    data_dir: &Path,
    rom: &Path,
    core: &str,
    patches: &[PathBuf],
    save_dir: Option<&Path>,
    states: Option<(&Path, &Path)>,
    recents_mark: Option<&crate::frozen::Mark>,
    held: Option<&crate::save_copy::GameLock>,
) -> MigrateOutcome {
    let mut out = MigrateOutcome::default();
    if patches.is_empty() || !patches.iter().all(|p| patch_scope(p) == "side:") {
        return out;
    }
    let Some(key) = patch_key(patches) else {
        return out;
    };
    let game = format!("{key}:{}", choice_key(rom));
    let saves_key = save_dir.map(|d| format!("{game}:saves@{}", place_tag(&[d])));
    let states_key = states.map(|(legacy, patched)| format!("{game}:states@{}:{core}", place_tag(&[legacy, patched])));
    let _guard = MIGRATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let marker_file = data_dir.join(MIGRATED_FILE);
    let mut map: BTreeMap<String, MigratedRecord> = crate::fsutil::read_json_or_backup(&marker_file).unwrap_or_default();
    // The player's own answer for a place ([`Shared`]) goes before what a mark says.
    let answered = |name: &str, base: PathBuf| map.contains_key(&format!("owner:{name}@{}", choice_key(&base)));
    let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or("game");
    let need_saves = saves_key.as_ref().is_some_and(|k| !map.get(k).is_some_and(|r| r.saves)) && !save_dir.is_some_and(|d| answered("saves", d.join(stem)));
    let need_states = states_key.as_ref().is_some_and(|k| !map.get(k).is_some_and(|r| r.states)) && !states.is_some_and(|(b, _)| answered("states", b.to_path_buf()));
    if !need_saves && !need_states {
        return out;
    }

    let places: Vec<&Path> = states.iter().flat_map(|(a, b)| [*a, *b]).filter(|b| !held.is_some_and(|l| Exclusion::of(l).covers(b))).collect();
    let locks = match crate::moments::outside::lock_all(data_dir, &places) {
        Ok(Some(locks)) => locks,
        Ok(None) => return out,
        Err(e) => {
            eprintln!("softpatch: not migrated now: {e}");
            return out;
        }
    };
    let exclusion = |base: &Path| held.iter().copied().chain(&locks).map(Exclusion::of).find(|x| x.covers(base));

    // The source's own mark first; the recent list only where the source has none.
    let sidecar_mark = states.and_then(|(legacy_base, _)| crate::frozen_phone::read_mark(legacy_base));
    let recent_owned = if sidecar_mark.is_none() && recents_mark.is_none() { read_recent_mark(data_dir, rom) } else { None };
    let source_mark = sidecar_mark.as_ref().or(recents_mark).or(recent_owned.as_ref());
    let marked_hack = source_mark.is_some_and(|m| m.made_with(rom, patches, None));
    let saves_proven = marked_hack || map.get(&game).is_some_and(|r| r.proven);
    let states_proven = source_mark.is_some_and(|m| m.made_with(rom, patches, Some(core)));

    let mut changed = false;
    if marked_hack && !map.get(&game).is_some_and(|r| r.proven) {
        map.entry(game.clone()).or_default().proven = true;
        changed = true;
    }
    if need_states {
        if let (Some((legacy_base, patched_base)), Some(k)) = (states, states_key) {
            let mut tally = Tally::default();
            if legacy_base != patched_base {
                // The Continue and everything that was one goes through `moments`. What the edition has of its own stays, and
                // the old one gets a kept name beside it. A move that an earlier start began is ended whatever the marks say by
                // now: its files were proven the hack's then, and a start since may have replaced the mark.
                let (from, to) = (Family::of(legacy_base), Family::of(patched_base));
                let moved = match (exclusion(legacy_base), exclusion(patched_base)) {
                    (Some(here), Some(there)) if states_proven => from.move_to(&to, IfTaken::KeepBeside, &here, &there).map_err(|b| b.to_string()),
                    (Some(here), Some(there)) => from.end_move_to(&to, &here, &there).map_err(|b| b.to_string()),
                    _ => Err("no lock".into()),
                };
                match moved {
                    Ok(MovedTo::Done(n)) => tally.copied += n,
                    Ok(MovedTo::Taken) => {}
                    Err(why) => {
                        eprintln!("softpatch: the Continue of {} isn't moved yet: {why}", legacy_base.display());
                        tally.failed = true;
                    }
                }
            }
            if legacy_base != patched_base && states_proven {
                // Manual slots 1..=8.
                for slot in 0..crate::slots::SLOTS {
                    tally.pair(&crate::slots::state_path(legacy_base, slot), &crate::slots::state_path(patched_base, slot));
                }
                // Before load (undo).
                tally.pair(&crate::slots::undo_path(legacy_base), &crate::slots::undo_path(patched_base));
                // Earlier rolling timeline states.
                for n in crate::timeline::Name::all() {
                    tally.pair(&crate::timeline::path(legacy_base, n), &crate::timeline::path(patched_base, n));
                }
                // Last: as long as anything is left behind, this mark is what says whose it is. What did arrive needs one all
                // the same, or the hack's next start wouldn't go on from it.
                if !tally.failed {
                    tally.add(take_over(&crate::frozen_phone::mark_path(legacy_base), &crate::frozen_phone::mark_path(patched_base)));
                }
                let arrived = || crate::frozen_phone::files(patched_base).iter().any(|f| f.is_file());
                if (!tally.failed || arrived()) && crate::frozen_phone::read_mark(patched_base).is_none() {
                    if let Some(mark) = source_mark {
                        crate::frozen_phone::write_mark(patched_base, mark);
                    }
                }
            }
            out.states_copied = tally.copied;
            if !tally.failed {
                map.entry(k).or_default().states = true;
                changed = true;
            }
        }
    }

    if need_saves {
        if let (Some(sdir), Some(k)) = (save_dir, saves_key) {
            let mut tally = Tally::default();
            if saves_proven {
                let legacy_stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or("game");
                let patched_stem = save_stem(rom, patches);
                if patched_stem != legacy_stem {
                    for ext in ["srm", "sav", "rtc"] {
                        tally.add(take_over(&sdir.join(format!("{legacy_stem}.{ext}")), &sdir.join(format!("{patched_stem}.{ext}"))));
                    }
                }
            }
            out.saves_copied = tally.copied;
            if !tally.failed {
                map.entry(k).or_default().saves = true;
                changed = true;
            }
        }
    }

    if changed {
        let _ = crate::fsutil::write_json(&marker_file, &map);
    }
    out
}

// ---- Whose the old files are ----------------------------------------------------------------------------------------
//
// Up to 0.9 a game and the patch beside it wrote into the same files. No name, time or mark says which of the two a file is
// from: the mark speaks of the last moment alone, and another device's download leaves the same one. So whoever starts the
// game is asked once, and the answer is written down before the first file moves.

/// The old files that are answered for together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    /// The game's own saves and their clock.
    Saves,
    /// Continue, slots, Before load, Earlier.
    States,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Owner {
    Original,
    /// The patches beside the game.
    Edition,
}

/// Whether a game may start, or anybody else use its files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ownership {
    Clear,
    /// Only the player can say, for each of these.
    Unclear(Vec<Group>),
    /// It is said, and the files aren't all where they belong. Or somebody uses them now.
    InProgress,
    /// The card refused a step. Nothing is lost, and the next try goes on from there.
    Failed(String),
}

/// What the player said.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Answers {
    pub saves: Option<Owner>,
    pub states: Option<Owner>,
    /// The edition the question was about. None: nobody was asked, a caller decides for the one it hands over.
    pub about: Option<Asked>,
}

/// The patches beside a game when the player was asked about them, by what they hold ([`patch_key`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Asked([u8; 32]);

impl Asked {
    fn of(stack: &[PathBuf]) -> Asked {
        use sha2::Digest;
        Asked(sha2::Sha256::digest(patch_key(stack).unwrap_or_default().as_bytes()).into())
    }
}

impl Answers {
    pub fn to(&self, group: Group) -> Option<Owner> {
        match group {
            Group::Saves => self.saves,
            Group::States => self.states,
        }
    }

    pub fn say(&mut self, group: Group, owner: Owner) {
        match group {
            Group::Saves => self.saves = Some(owner),
            Group::States => self.states = Some(owner),
        }
    }
}

/// The lock of the record, for every process that writes it.
const MIGRATED_LOCK: &str = "softpatch-migrated.lock";
type Records = BTreeMap<String, MigratedRecord>;

/// The places a game shares with the patches beside it.
#[derive(Clone, Copy, Debug)]
pub struct Shared<'a> {
    pub data: &'a Path,
    pub rom: &'a Path,
    pub core: &'a str,
    /// The patches beside the game ([`legacy_stack`]); empty when there are none.
    pub stack: &'a [PathBuf],
    /// The folder of the game's own saves.
    pub saves: &'a Path,
    /// The Original's state base.
    pub states: &'a Path,
}

/// What the record says about one group.
enum Said {
    Nothing,
    Settled,
    Open(MigratedRecord),
}

fn io_text(at: &Path, e: impl std::fmt::Display) -> String {
    format!("{}: {e}", at.display())
}

fn entry_of(group: Group, base: &Path) -> String {
    let name = if group == Group::Saves { "saves" } else { "states" };
    format!("owner:{name}@{}", choice_key(base))
}

/// The whole record, for reading. `true`: it is there and damaged, and so is its copy; nothing in it can be used.
fn records(data: &Path) -> Result<(Records, bool), String> {
    use crate::fsutil::Kept;
    let file = data.join(MIGRATED_FILE);
    match crate::fsutil::read_kept(&file) {
        Kept::Good(map) | Kept::Restored(map) => Ok((map, false)),
        Kept::Missing => Ok((Records::new(), false)),
        Kept::Damaged => Ok((Records::new(), true)),
        Kept::Unclear(_) => Err(io_text(&file, crate::fsutil::log_line("the card gives no answer"))),
    }
}

/// One change of the record, as it is on the card now: other processes write theirs into the same file.
fn change_records(data: &Path, change: impl FnOnce(&mut Records)) -> Result<(), String> {
    let file = data.join(MIGRATED_FILE);
    let failed = |e: std::io::Error| io_text(&file, e);
    let _here = MIGRATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::fs::create_dir_all(data).map_err(failed)?;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(data.join(MIGRATED_LOCK)).map_err(failed)?;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let _lock = crate::fsutil::FlockGuard::poll(lock, std::time::Duration::from_millis(10), || std::time::Instant::now() >= until)
        .map_err(failed)?
        .ok_or_else(|| io_text(&file, "busy"))?;
    let mut map: Records = crate::fsutil::read_to_change(&file).map_err(failed)?.unwrap_or_default();
    change(&mut map);
    #[cfg(test)]
    tests::step(&file).map_err(failed)?;
    crate::fsutil::write_json(&file, &map).map_err(failed)?;
    #[cfg(test)]
    tests::step(&file).map_err(failed)?;
    Ok(())
}

/// What a move does with a file it may not take for another one.
#[derive(Debug, PartialEq, Eq)]
enum Brought {
    /// At its new name, or at a free one beside it when the edition has its own file there.
    There,
    /// Another file has the name by now, or none: this one went earlier.
    NotThis,
}

impl Move {
    fn of(base: &Path, end: &str) -> std::io::Result<Move> {
        let path = with_suffix(base, end);
        if !std::fs::symlink_metadata(&path)?.is_file() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, crate::fsutil::log_line("no plain file")));
        }
        let content = crate::moments::outside::content_of(&path)?;
        Ok(Move { end: end.into(), len: content.len(), sha256: content.hex() })
    }

    fn is_at(&self, base: &Path) -> std::io::Result<bool> {
        match Move::of(base, &self.end) {
            Ok(now) => Ok(now == *self),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// From one start of the names to the other, never over a file.
    fn bring(&self, from: &Path, to: &Path) -> std::io::Result<Brought> {
        if !self.is_at(from)? {
            return Ok(Brought::NotThis);
        }
        let (src, dst) = (with_suffix(from, &self.end), with_suffix(to, &self.end));
        for n in 0..10_000 {
            let at = match n {
                0 => dst.clone(),
                1 => with_suffix(&dst, ".older"),
                n => with_suffix(&dst, &format!(".older{n}")),
            };
            #[cfg(test)]
            tests::step(&at)?;
            match crate::exfat_rename::rename_no_replace_fallback(&src, &at) {
                Ok(()) => {
                    for dir in [src.parent(), at.parent()].into_iter().flatten() {
                        crate::fsutil::sync_dir_checked(dir)?;
                    }
                    #[cfg(test)]
                    tests::step(&src)?;
                    return Ok(Brought::There);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(std::io::ErrorKind::AlreadyExists.into())
    }
}

pub(crate) const SAVE_ENDS: [&str; 3] = [".srm", ".sav", ".rtc"];
pub(crate) const MARK_END: &str = ".pstate.auto.z.mark";

impl Shared<'_> {
    fn stem(&self) -> &str {
        self.rom.file_stem().and_then(|s| s.to_str()).unwrap_or("game")
    }

    /// The common start of a group's names.
    fn base(&self, group: Group) -> PathBuf {
        match group {
            Group::Saves => self.saves.join(self.stem()),
            Group::States => self.states.to_path_buf(),
        }
    }

    /// The place's own entry: the same one whatever patch lies beside the game, and wherever the card is mounted.
    fn entry(&self, group: Group) -> String {
        entry_of(group, &self.base(group))
    }

    /// Where the patches beside the game have the group's files.
    fn target(&self, group: Group) -> Option<String> {
        let key = patch_key(self.stack)?;
        Some(stem_with_key(self.base(group).file_name()?.to_str()?, &key))
    }

    fn said(&self, records: &Records, group: Group) -> Said {
        match records.get(&self.entry(group)) {
            Some(r) if r.done => return Said::Settled,
            Some(r) if r.owner.is_some() => return Said::Open(r.clone()),
            _ => {}
        }
        // A place that an older version was done with stays done, whichever patch lay beside the game then.
        let game = choice_key(self.rom);
        let done = records.iter().any(|(k, r)| {
            let Some((key, rest)) = k.split_once(':') else { return false };
            let Some(place) = rest.strip_prefix(&game).and_then(|r| r.strip_prefix(':')) else { return false };
            match group {
                Group::Saves => r.saves && place == format!("saves@{}", place_tag(&[self.saves])),
                Group::States => {
                    let patched = self.states.file_name().and_then(|n| n.to_str()).map(|n| self.states.with_file_name(stem_with_key(n, key)));
                    let core = patched.and_then(|p| place.strip_prefix(&format!("states@{}:", place_tag(&[self.states, &p]))));
                    r.states && core.is_some_and(|c| self.core.is_empty() || c == self.core)
                }
            }
        });
        if done { Said::Settled } else { Said::Nothing }
    }

    /// The endings of the group's files that are there now, the Continue's family and what belongs to it apart. The mark is
    /// in neither: it says something about a file and holds no progress.
    fn files(&self, group: Group) -> std::io::Result<(Vec<String>, Vec<String>)> {
        let base = self.base(group);
        let (Some(dir), Some(stem)) = (base.parent(), base.file_name().and_then(|n| n.to_str())) else { return Ok(Default::default()) };
        if group == Group::Saves {
            let mut ends = Vec::new();
            for end in SAVE_ENDS {
                match std::fs::symlink_metadata(with_suffix(&base, end)) {
                    Ok(m) if m.is_file() => ends.push(end.to_string()),
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
            }
            return Ok((ends, Vec::new()));
        }
        let list = match std::fs::read_dir(dir) {
            Ok(list) => list,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
            Err(e) => return Err(e),
        };
        let (mut plain, mut family) = (Vec::new(), Vec::new());
        for entry in list {
            let entry = entry?;
            let name = entry.file_name();
            let Some(end) = name.to_str().and_then(|n| n.strip_prefix(stem)).filter(|e| e.starts_with(".pstate")) else { continue };
            if !entry.file_type()?.is_file() || end.ends_with(".tmp") || end.ends_with(".held") || end.ends_with(".mark") {
                continue;
            }
            let part = if end.starts_with(".pstate.auto") { &mut family } else { &mut plain };
            part.push(end.to_string());
        }
        plain.sort();
        family.sort();
        Ok((plain, family))
    }

    /// Whether a patched edition of the game has files here, for a record that can't tell any more.
    fn has_editions(&self, group: Group) -> bool {
        let base = self.base(group);
        let (Some(dir), Some(stem)) = (base.parent(), base.file_name().and_then(|n| n.to_str())) else { return false };
        let ending = |n: &str| if group == Group::Saves { n.rfind('.') } else { n.find(".pstate") };
        std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| {
            e.file_name().to_str().is_some_and(|n| ending(n).is_some_and(|at| is_patch_save_stem(&n[..at], stem)))
        })
    }

    /// Whose the files are, for everybody that only shows them or asks whether it may touch them. Reads, and changes nothing.
    pub fn look(&self) -> Ownership {
        let (map, damaged) = match records(self.data) {
            Ok(r) => r,
            Err(why) => return Ownership::Failed(why),
        };
        let mut ask = Vec::new();
        for group in [Group::Saves, Group::States] {
            match self.said(&map, group) {
                Said::Settled => {}
                Said::Open(_) => return Ownership::InProgress,
                Said::Nothing => match self.is_open(group, damaged) {
                    Ok(true) => ask.push(group),
                    Ok(false) => {}
                    Err(why) => return Ownership::Failed(why),
                },
            }
        }
        if ask.is_empty() { Ownership::Clear } else { Ownership::Unclear(ask) }
    }

    /// Whether there is anything to ask about a group nothing is written down for.
    fn is_open(&self, group: Group, damaged: bool) -> Result<bool, String> {
        if self.stack.is_empty() && !(damaged && self.has_editions(group)) {
            return Ok(false);
        }
        let (plain, family) = self.files(group).map_err(|e| io_text(&self.base(group), e))?;
        Ok(!plain.is_empty() || !family.is_empty())
    }

    /// Whose the files are, for good: what the player said is written down, and the edition's files are moved to its names.
    /// Only after [`Ownership::Clear`] may a player open any of them. Nothing moves as long as one group is unanswered.
    ///
    /// `recent`: the mark in the list of recent games, for a Continue without its own. `held`: the lock the caller has.
    pub fn settle(&self, answers: Answers, recent: Option<&crate::frozen::Mark>, held: Option<&crate::save_copy::GameLock>) -> Ownership {
        match self.settle_now(answers, recent, held) {
            Ok(o) => o,
            Err(why) => {
                eprintln!("softpatch: the old files of {} aren't sorted: {why}", self.rom.display());
                Ownership::Failed(why)
            }
        }
    }

    /// The edition a question about these places is about.
    pub fn asked(&self) -> Asked {
        Asked::of(self.stack)
    }

    /// Whether `answers` are about the patches that lie beside the game now. They may have been replaced, renamed into others or
    /// taken away while the question was open.
    fn still_asked(&self, answers: Answers) -> bool {
        answers.about.is_none_or(|a| a == self.asked())
    }

    fn settle_now(&self, answers: Answers, recent: Option<&crate::frozen::Mark>, held: Option<&crate::save_copy::GameLock>) -> Result<Ownership, String> {
        let own;
        let lock = match held.filter(|l| Exclusion::of(l).covers(self.states)) {
            Some(l) => l,
            None => match crate::moments::outside::lock_soon(self.data, self.states).map_err(|e| io_text(self.states, e))? {
                Some(l) => {
                    own = l;
                    &own
                }
                None => return Ok(Ownership::InProgress),
            },
        };
        // Said about other patches, it says nothing about these: asked again, and nothing is written down without a question.
        let other = !self.still_asked(answers);
        let answers = if other { Answers::default() } else { answers };
        let (map, damaged) = records(self.data)?;
        let (mut ask, mut open, mut decided) = (Vec::new(), Vec::new(), Vec::new());
        // What nobody has to be asked about, and what a refused card may keep from being written down.
        let mut quiet = Vec::new();
        for group in [Group::Saves, Group::States] {
            match self.said(&map, group) {
                Said::Settled => {}
                Said::Open(r) => open.push((group, r)),
                Said::Nothing => {
                    if group == Group::States && !self.stack.is_empty() {
                        // A move that an older version began: those very files were the edition's.
                        self.end_begun(lock)?;
                    }
                    match (self.is_open(group, damaged)?, answers.to(group)) {
                        (false, _) => quiet.push(group),
                        (true, None) => ask.push(group),
                        (true, Some(owner)) => decided.push((group, owner)),
                    }
                }
            }
        }
        if !ask.is_empty() {
            return Ok(Ownership::Unclear(ask));
        }
        if other && !quiet.is_empty() {
            return Ok(Ownership::InProgress);
        }
        for (group, owner) in decided {
            let record = self.plan(group, owner, recent)?;
            if !self.still_asked(answers) {
                return Ok(Ownership::InProgress);
            }
            change_records(self.data, |map| {
                map.insert(self.entry(group), record.clone());
            })?;
            if owner == Owner::Edition {
                open.push((group, record));
            }
        }
        for (group, record) in open {
            if !self.carry_out(group, record, lock)? {
                return Ok(match self.look() {
                    Ownership::Clear => Ownership::InProgress,
                    other => other,
                });
            }
        }
        if !quiet.is_empty() {
            let original = MigratedRecord { owner: Some(Owner::Original), done: true, ..Default::default() };
            let _ = change_records(self.data, |map| {
                for group in quiet {
                    map.entry(self.entry(group)).or_insert_with(|| original.clone());
                }
            });
        }
        Ok(Ownership::Clear)
    }

    fn end_begun(&self, lock: &crate::save_copy::GameLock) -> Result<(), String> {
        let Some(to) = self.target(Group::States).map(|n| self.states.with_file_name(n)) else { return Ok(()) };
        let x = Exclusion::of(lock);
        Family::of(self.states).end_move_to(&Family::of(&to), &x, &x).map(drop).map_err(|e| io_text(self.states, e))
    }

    /// What has to happen for `owner`, with the very files it is about.
    fn plan(&self, group: Group, owner: Owner, recent: Option<&crate::frozen::Mark>) -> Result<MigratedRecord, String> {
        let base = self.base(group);
        let failed = |e: std::io::Error| io_text(&base, e);
        if group == Group::Saves {
            for end in SAVE_ENDS {
                crate::fsutil::settle_save(&with_suffix(&base, end)).map_err(failed)?;
            }
        } else {
            self.right_mark(owner, recent)?;
        }
        if owner == Owner::Original {
            return Ok(MigratedRecord { owner: Some(owner), done: true, ..Default::default() });
        }
        let to = self.target(group).ok_or_else(|| io_text(&base, crate::fsutil::log_line("no patch beside the game")))?;
        let (mut plain, family) = self.files(group).map_err(failed)?;
        // Last: until everything else is there it stays beside what it speaks of.
        if group == Group::States && with_suffix(&base, MARK_END).is_file() {
            plain.push(MARK_END.into());
        }
        let list = |ends: Vec<String>| ends.iter().map(|e| Move::of(&base, e)).collect::<std::io::Result<Vec<_>>>().map_err(failed);
        Ok(MigratedRecord { owner: Some(owner), to: Some(to), moves: list(plain)?, family: list(family)?, ..Default::default() })
    }

    /// The Continue's mark as the answer has it. None is made for a Continue that isn't there.
    fn right_mark(&self, owner: Owner, recent: Option<&crate::frozen::Mark>) -> Result<(), String> {
        if !crate::frozen_phone::files(self.states).iter().any(|f| f.is_file()) {
            return Ok(());
        }
        let Some(mark) = crate::frozen_phone::read_mark(self.states).or_else(|| recent.filter(|m| m.core == self.core).cloned()) else { return Ok(()) };
        let stack = if owner == Owner::Edition { self.stack } else { &[] };
        let mark = crate::frozen::Mark { patches: Some(crate::frozen::patch_stack_of(stack)), ..mark };
        crate::frozen_phone::write_mark(self.states, &mark);
        match crate::frozen_phone::read_mark(self.states) {
            Some(now) if now == mark => Ok(()),
            _ => Err(io_text(self.states, crate::fsutil::log_line("its mark can't be written"))),
        }
    }

    /// Does what `record` says, from wherever an earlier start left off. `false`: other files came between the decision and its
    /// first step, so it doesn't hold any more and is taken back.
    fn carry_out(&self, group: Group, mut record: MigratedRecord, lock: &crate::save_copy::GameLock) -> Result<bool, String> {
        let base = self.base(group);
        let failed = |e: std::io::Error| io_text(&base, e);
        let to = record.to.clone().filter(|t| !t.is_empty() && !t.contains('/')).ok_or_else(|| io_text(&base, crate::fsutil::log_line("the record names no place")))?;
        let to = base.with_file_name(to);
        if group == Group::States && !record.family_done {
            let (here, there) = (Family::of(&base), Family::of(&to));
            let x = Exclusion::of(lock);
            let refused = |e: crate::moments::Blocked| io_text(&base, e);
            here.end_move_to(&there, &x, &x).map_err(refused)?;
            let (_, now) = self.files(group).map_err(failed)?;
            let mut known = true;
            for end in &now {
                match record.family.iter().find(|m| m.end == *end) {
                    Some(m) => known &= m.is_at(&base).map_err(failed)?,
                    None => known = false,
                }
            }
            if !known {
                change_records(self.data, |map| {
                    map.remove(&self.entry(group));
                })?;
                return Ok(false);
            }
            if !now.is_empty() {
                here.move_to(&there, IfTaken::KeepBeside, &x, &x).map_err(refused)?;
            }
            record.family_done = true;
            self.write_down(group, &record)?;
        }
        for m in &record.moves {
            m.bring(&base, &to).map_err(failed)?;
        }
        self.write_down(group, &MigratedRecord { owner: record.owner, done: true, ..Default::default() })?;
        Ok(true)
    }

    fn write_down(&self, group: Group, record: &MigratedRecord) -> Result<(), String> {
        change_records(self.data, |map| {
            map.insert(self.entry(group), record.clone());
        })
    }
}

/// What is written down about old files, for somebody who has the places of many games and no player: a backup.
pub struct Places {
    data: PathBuf,
    map: Records,
    damaged: bool,
}

impl Places {
    pub fn read(data: &Path) -> Result<Places, String> {
        records(data).map(|(map, damaged)| Places { data: data.to_path_buf(), map, damaged })
    }

    /// Whether the files of `group` that start with `base` are still the original's and a patch's together, or on their way
    /// apart. `rom`: the game, of which `stack` lies beside it ([`legacy_stack`]).
    pub fn open(&self, group: Group, base: &Path, rom: &Path, stack: &[PathBuf]) -> Result<bool, String> {
        if stack.is_empty() && !self.damaged && self.map.is_empty() {
            return Ok(false);
        }
        let shared = Shared { data: &self.data, rom, core: "", stack, saves: base.parent().unwrap_or(Path::new("")), states: base };
        match shared.said(&self.map, group) {
            Said::Settled => Ok(false),
            Said::Open(_) => Ok(true),
            Said::Nothing => shared.is_open(group, self.damaged),
        }
    }

    /// Writes down that what comes to `base` is the original's, so that nobody is asked about it again. `false`: the files that
    /// are there are on their way to a patch.
    pub fn note_original(data: &Path, group: Group, base: &Path) -> Result<bool, String> {
        let entry = entry_of(group, base);
        if let Some(r) = records(data)?.0.get(&entry).filter(|r| r.done || r.owner.is_some()) {
            return Ok(r.done);
        }
        let mut done = false;
        change_records(data, |map| {
            done = map.entry(entry).or_insert_with(|| MigratedRecord { owner: Some(Owner::Original), done: true, ..Default::default() }).done;
        })?;
        Ok(done)
    }
}

/// Whether `stem` is a patched edition's, whatever its game is called.
pub fn is_edition_stem(stem: &str) -> bool {
    stem.rfind(".patch-").is_some_and(|at| is_patch_save_stem(stem, &stem[..at]))
}

/// The places [`Shared`] is about, for the callers that know a game by its system: `f` gets them.
#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
pub fn with_shared<T>(data: &Path, system: &str, rom: &Path, core: &str, f: impl FnOnce(&Shared) -> T) -> T {
    let stack = if is_patchable(rom, &[]) { legacy_stack(rom) } else { Vec::new() };
    let states = crate::slots::base_for_core_at(system, rom, core);
    let saves = legacy_save_dir(system, rom, &states).unwrap_or_else(|| rom.parent().unwrap_or(Path::new("")).to_path_buf());
    f(&Shared { data, rom, core, stack: &stack, saves: &saves, states: &states })
}

/// What a player says instead of a game whose old files nobody has assigned yet.
pub const UNSORTED: &str = "This game has saves from an older version. Start it from its page in pocket-ui and choose whose they are.";
/// What it says when they can't be sorted now.
pub const UNSORTED_NOW: &str = "The saves of this game couldn't be sorted. Nothing was changed. Try again in a moment.";

/// Where the pre-0.10 battery saves of `rom` live for the platform's player, the place the player itself reads:
/// pocket-core's save folder on the Brick (`POCKET_CORE_SAVE_DIR/<system>`); on Android the player's
/// `<player>/saves/<key>`, the twin of the state base `<player>/states/<key>/…` the state resolver answers
/// (None when the state base isn't the player's: then the player migrates them itself); elsewhere the ROM's folder.
pub fn legacy_save_dir(system: &str, rom: &Path, legacy_base: &Path) -> Option<PathBuf> {
    #[cfg(feature = "brick")]
    if let Some(dir) = std::env::var_os("POCKET_CORE_SAVE_DIR") {
        return Some(PathBuf::from(dir).join(system));
    }
    let _ = system;
    if cfg!(target_os = "android") {
        return android_player_save_dir(legacy_base);
    }
    rom.parent().map(Path::to_path_buf)
}

/// `<player>/saves/<key>` for a state base `<player>/states/<key>/<stem>` (also a core's own namespace below it).
fn android_player_save_dir(base: &Path) -> Option<PathBuf> {
    base.ancestors().skip(1).find_map(|at| {
        let states = at.parent()?;
        let key = at.file_name()?.to_str()?;
        (states.file_name()? == "states" && key.len() == 16 && key.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| states.parent().map(|player| player.join("saves").join(key)))
            .flatten()
    })
}

/// The patch stack whose pre-0.10 progress must be settled before any start of `rom`: the stack beside the game, which
/// 0.9 applied on every start (so the shared save and moments are its, not the Original's), whatever edition the player
/// picked now. Empty when there is none.
pub fn legacy_stack(rom: &Path) -> Vec<PathBuf> {
    find_all(rom).into_iter().map(|e| e.files).find(|files| !files.is_empty() && files.iter().all(|p| patch_scope(p) == "side:")).unwrap_or_default()
}

/// Convenience wrapper for Linux/handheld callers that derive the legacy save directory ([`legacy_save_dir`]) and
/// state base from `(system, rom, core)`; settles [`legacy_stack`] whatever edition starts.
#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
pub fn migrate_legacy_for_game(
    data_dir: &Path,
    system: &str,
    rom: &Path,
    core: &str,
    recents_mark: Option<&crate::frozen::Mark>,
) -> MigrateOutcome {
    let patches = legacy_stack(rom);
    if patches.is_empty() {
        return MigrateOutcome::default();
    }
    let patches = &patches[..];
    let legacy_base = crate::slots::base_for_core_at(system, rom, core);
    let patched_base = crate::slots::apply_patch_key(legacy_base.clone(), patches);
    let save_dir = legacy_save_dir(system, rom, &legacy_base);
    migrate_legacy(data_dir, rom, core, patches, save_dir.as_deref(), Some((&legacy_base, &patched_base)), recents_mark)
}

/// Joins a base save stem with a [`patch_key`], clamping the base stem at a UTF-8 boundary when needed so long
/// filenames plus `.pstate.auto.z.taken.retry` always stay well within filesystem limits.
pub fn stem_with_key(stem: &str, key: &str) -> String {
    let suffix_len = 1 + key.len();
    let max_base = MAX_SAVE_STEM.saturating_sub(suffix_len);
    let base = if stem.len() > max_base {
        let mut cut = max_base;
        while cut > 0 && !stem.is_char_boundary(cut) {
            cut -= 1;
        }
        stem[..cut].trim_end()
    } else {
        stem
    };
    format!("{base}.{key}")
}

/// The save/state file stem for `rom` under `patches`: the ROM's own stem when unpatched, or `<stem>.patch-<8hex>`
/// when patched so SRAM, RTC, save-states, Continue, and save history stay strictly isolated per patch.
pub fn save_stem(rom: &Path, patches: &[PathBuf]) -> String {
    let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or("game");
    match patch_key(patches) {
        Some(key) => stem_with_key(stem, &key),
        None => stem.to_string(),
    }
}

/// Whether `candidate` is an isolated patch save stem belonging to `rom_stem` (`<rom_stem>.patch-<8hex>`).
pub fn is_patch_save_stem(candidate: &str, rom_stem: &str) -> bool {
    let max_base = MAX_SAVE_STEM.saturating_sub(15);
    let base = if rom_stem.len() > max_base {
        let mut cut = max_base;
        while cut > 0 && !rom_stem.is_char_boundary(cut) {
            cut -= 1;
        }
        rom_stem[..cut].trim_end()
    } else {
        rom_stem
    };
    let Some(rest) = candidate.strip_prefix(base).and_then(|r| r.strip_prefix(".patch-")) else {
        return false;
    };
    rest.len() == 8 && rest.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Display text for the game card's Patch line, or `None` when playing unpatched.
pub fn card_line(entry: Option<&PatchEntry>, total: usize) -> Option<String> {
    let entry = entry?;
    if total > 1 {
        Some(format!("{} (+{})", entry.label, total - 1))
    } else {
        Some(entry.label.clone())
    }
}

/// Whether a game should show the "Fan Edition" collector's badge: an active patch is selected and the player has not
/// set a custom cover image of their own.
#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
pub fn show_fan_edition(data_dir: &Path, system: &str, rom: &Path) -> bool {
    !rom.as_os_str().is_empty()
        && active_entry(data_dir, rom).is_some()
        && crate::covers::custom::existing(data_dir, system, rom).is_none()
}

/// A patch's file name, as the player sees it.
pub fn name(patch: &Path) -> String {
    patch.file_name().map_or_else(|| patch.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// The refusals' kinds: `message` makes the sentence, the snapshots (`notice:patch-<kind>`) show each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    OtherVersion,
    Damaged,
    TooBig,
    /// A disc image, a playlist, a folder, a zip the core opens itself: nothing pocket-core can patch.
    Kind,
}

impl Refusal {
    pub fn named(kind: &str) -> Option<Refusal> {
        Some(match kind {
            "version" => Refusal::OtherVersion,
            "damaged" => Refusal::Damaged,
            "big" => Refusal::TooBig,
            "kind" => Refusal::Kind,
            _ => return None,
        })
    }
}

impl From<Error> for Refusal {
    fn from(e: Error) -> Refusal {
        match e {
            Error::OtherVersion => Refusal::OtherVersion,
            Error::Damaged(_) => Refusal::Damaged,
            Error::TooBig => Refusal::TooBig,
        }
    }
}

/// What follows the first sentence of each refusal: what the player can do.
const ADVICE: [&str; 4] = [
    "Use the version it was made for, or take the patch out of the folder to play the original.",
    "Copy it to the SD card again, or take it out of the folder to play the original.",
    "Patch the game on a computer instead.",
    "Patch the game on a computer, or take the patch out of the folder to play the original.",
];

/// The sentence for the player when `patch` (its file name) can't be applied.
pub fn message(kind: Refusal, patch: &str) -> String {
    match kind {
        Refusal::OtherVersion => format!("The patch {patch} is for another version of the game. {}", ADVICE[0]),
        Refusal::Damaged => format!("The patch {patch} is damaged or not a patch. {}", ADVICE[1]),
        Refusal::TooBig => format!("The patch {patch} makes the game too big for pocket-core. {}", ADVICE[2]),
        Refusal::Kind => format!("pocket-core can't apply the patch {patch} to this kind of game file. {}", ADVICE[3]),
    }
}

/// Whether `message` (why pocket-core didn't start a game) is a patch refusal: RetroArch would load the original
/// instead, so the game isn't handed to it (`fallback::should_retry`).
pub fn is_refusal(message: &str) -> bool {
    ADVICE.iter().chain(&[START_AGAIN, CHOOSE_AGAIN]).any(|a| message.ends_with(a)) || [CHOICE_UNREAD, UNSORTED, UNSORTED_NOW].contains(&message)
}

/// Endings of games that are not one file of the game's bytes: disc images and their sheets, playlists, ScummVM's
/// game files. A patch next to one is refused rather than written into a copy that the rest of the disc wouldn't fit.
const NOT_PATCHABLE: [&str; 16] = ["cue", "m3u", "chd", "gdi", "cdi", "ccd", "toc", "pbp", "cso", "iso", "img", "mds", "rvz", "wbfs", "scummvm", "zar"];

/// Whether pocket-core can patch the game in `content` (with a core of extensions `exts`).
pub fn is_patchable(content: &Path, exts: &[&str]) -> bool {
    let ext = content.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    !content.is_dir() && !NOT_PATCHABLE.contains(&ext.as_str()) && !crate::archive::archive_type(content).is_some_and(|t| exts.contains(&t))
}

fn patchable(content: &Path, exts: &[&str]) -> bool {
    is_patchable(content, exts)
}

/// The game's own bytes: the file, or the game inside a zip or 7z (`archive::extract_rom`), with the path the core sees.
fn source(rom: &Path, exts: &[&str], first: &str) -> Result<(PathBuf, Vec<u8>), String> {
    if crate::archive::archive_type(rom).is_some() {
        let (name, data) = crate::archive::extract_rom(rom, exts)?;
        return Ok((rom.parent().unwrap_or(Path::new("")).join(name), data));
    }
    let size = std::fs::metadata(rom).map_err(|e| format!("{}: {e}", rom.display()))?.len();
    if size > MAX_OUTPUT as u64 {
        return Err(message(Refusal::TooBig, first));
    }
    Ok((rom.to_path_buf(), std::fs::read(rom).map_err(|e| format!("{}: {e}", rom.display()))?))
}

/// Applies `patches` to `data` in order; Err is the sentence for the player.
pub fn apply_files(patches: &[PathBuf], mut data: Vec<u8>) -> Result<Vec<u8>, String> {
    for p in patches {
        let shown = name(p);
        let damaged = || message(Refusal::Damaged, &shown);
        let format = Format::of(p).ok_or_else(damaged)?;
        let patch = match held_patch(p).filter(|h| !h.bytes.is_empty()) {
            Some(h) => h.bytes,
            None => match HeldPatch::read(p) {
                Ok(h) => h.bytes,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(gone(&shown)),
                Err(_) => return Err(damaged()),
            },
        };
        data = apply(format, &patch, &data).map_err(|e| {
            eprintln!("softpatch: {shown}: {e:?}");
            message(e.into(), &shown)
        })?;
    }
    Ok(data)
}

/// The patched game for `rom` under `patches`, for its hash (`achievements::hash_rom`): None when `patches` is empty,
/// Err when one doesn't apply.
pub fn patched_content_with(rom: &Path, patches: &[PathBuf]) -> Option<Result<(PathBuf, Vec<u8>), String>> {
    let first = name(patches.first()?);
    Some((|| {
        if !patchable(rom, &[]) {
            return Err(message(Refusal::Kind, &first));
        }
        let (path, data) = source(rom, &[], &first)?;
        Ok((path, apply_files(patches, data)?))
    })())
}

/// Whether `patch` (of `format`) really applies to `rom`, before an upload puts it in place of a patch that works:
/// the whole command stream is run against the game's bytes, so a patch made for another revision of the game
/// (BPS/UPS source size or checksum), a damaged stream or a result that misses its checksum is refused here and not at
/// the next start. A game pocket-core can't patch (`is_patchable`) is only checked for the patch's own structure.
pub fn check_against_rom(rom: &Path, format: Format, patch: &[u8]) -> Result<(), Refusal> {
    inspect(format, patch).map_err(Refusal::from)?;
    if !patchable(rom, &[]) {
        return Ok(());
    }
    if std::fs::metadata(rom).is_ok_and(|m| m.len() > MAX_OUTPUT as u64) {
        return Err(Refusal::TooBig);
    }
    // A game that can't be read right now (a zip that won't open) keeps the structure check alone; its start says why.
    let Ok((_, data)) = source(rom, &[], "") else { return Ok(()) };
    apply(format, patch, &data).map(drop).map_err(Refusal::from)
}

/// The patched game for `rom`, for its hash (`achievements::hash_rom`): None when no patch is next to it, Err when
/// one doesn't apply (the game doesn't start then either).
pub fn patched_content(rom: &Path) -> Option<Result<(PathBuf, Vec<u8>), String>> {
    let patches = find(rom);
    patched_content_with(rom, &patches)
}

/// The folder in /tmp (RAM on ROCKNIX) with a prepared copy for a core that opens the game itself; removed with
/// everything in it when dropped (the game ended, or it didn't load).
#[derive(Debug)]
pub struct TempDir(PathBuf);

const TEMP_PREFIX: &str = "pocket-core-patched-";

impl TempDir {
    fn new(base: &Path) -> std::io::Result<TempDir> {
        let dir = base.join(format!("{TEMP_PREFIX}{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        Ok(TempDir(dir))
    }

    pub(crate) fn stage(base: &Path, name: &Path, data: &[u8]) -> Result<(PathBuf, Self), String> {
        clean_stale(base);
        let temp = Self::new(base).map_err(|e| format!("{}: {e}", base.display()))?;
        let copy = temp.path().join(name.file_name().unwrap_or_else(|| std::ffi::OsStr::new("game")));
        std::fs::write(&copy, data).map_err(|e| format!("{}: {e}", copy.display()))?;
        Ok((copy, temp))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Removes the prepared copies in `base` of pocket-core runs that no longer run (killed, or ended through `exit`):
/// pocket-core's `--restore-system` after every game, and before a new copy is written.
pub fn clean_stale(base: &Path) {
    let Ok(list) = std::fs::read_dir(base) else { return };
    for e in list.flatten() {
        let name = e.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.strip_prefix(TEMP_PREFIX)).and_then(|p| p.parse::<u32>().ok()) else {
            continue;
        };
        if pid != std::process::id() && !Path::new(&format!("/proc/{pid}")).exists() {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// The patched game as `libretro::Core::load` hands it to the core.
#[derive(Debug)]
pub struct Patched {
    /// The path the core gets: the game's own (or the file inside its zip), or the patched copy in /tmp for a core
    /// that opens the file itself.
    pub path: PathBuf,
    /// The patched bytes for a core that takes them; empty for one that opens the file.
    pub data: Vec<u8>,
    /// The folder of the patched copy, kept while the game runs.
    pub temp: Option<TempDir>,
    /// The patches applied, by file name, in order.
    pub names: Vec<String>,
}

/// Applies `patches` (from [`find`], not empty) to the game in `rom` for a core with extensions `exts`;
/// `need_fullpath`: the core opens the file itself, so it gets a patched copy in `temp_base`. Err is the sentence for
/// the player.
pub fn for_core(rom: &Path, patches: &[PathBuf], exts: &[&str], need_fullpath: bool, temp_base: &Path) -> Result<Patched, String> {
    let first = patches.first().map(|p| name(p)).unwrap_or_default();
    if !patchable(rom, exts) {
        return Err(message(Refusal::Kind, &first));
    }
    let (path, data) = source(rom, exts, &first)?;
    let data = apply_files(patches, data)?;
    let names = patches.iter().map(|p| name(p)).collect();
    if !need_fullpath {
        return Ok(Patched { path, data, temp: None, names });
    }
    let (copy, temp) = TempDir::stage(temp_base, &path, &data)?;
    Ok(Patched { path: copy, data: Vec::new(), temp: Some(temp), names })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    // ---- writing small patches, as Floating IPS and beat would ----

    fn ips_record(offset: usize, bytes: &[u8]) -> Vec<u8> {
        let mut r = vec![(offset >> 16) as u8, (offset >> 8) as u8, offset as u8, (bytes.len() >> 8) as u8, bytes.len() as u8];
        r.extend_from_slice(bytes);
        r
    }

    fn ips_rle(offset: usize, count: usize, value: u8) -> Vec<u8> {
        vec![(offset >> 16) as u8, (offset >> 8) as u8, offset as u8, 0, 0, (count >> 8) as u8, count as u8, value]
    }

    fn ips_of(records: &[Vec<u8>], truncate: Option<usize>) -> Vec<u8> {
        let mut p = b"PATCH".to_vec();
        for r in records {
            p.extend_from_slice(r);
        }
        p.extend_from_slice(b"EOF");
        if let Some(t) = truncate {
            p.extend_from_slice(&[(t >> 16) as u8, (t >> 8) as u8, t as u8]);
        }
        p
    }

    fn number(mut n: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let x = (n & 0x7f) as u8;
            n >>= 7;
            if n == 0 {
                out.push(x | 0x80);
                return out;
            }
            out.push(x);
            n -= 1;
        }
    }

    fn with_footer(mut p: Vec<u8>, source: &[u8], target: &[u8]) -> Vec<u8> {
        p.extend_from_slice(&crc32fast::hash(source).to_le_bytes());
        p.extend_from_slice(&crc32fast::hash(target).to_le_bytes());
        let own = crc32fast::hash(&p);
        p.extend_from_slice(&own.to_le_bytes());
        p
    }

    /// A BPS of the given commands (already encoded) from `source` to `target`.
    fn bps_of(source: &[u8], target: &[u8], commands: &[u8]) -> Vec<u8> {
        let mut p = b"BPS1".to_vec();
        p.extend(number(source.len() as u64));
        p.extend(number(target.len() as u64));
        p.extend(number(3));
        p.extend_from_slice(b"m=1");
        p.extend_from_slice(commands);
        with_footer(p, source, target)
    }

    fn cmd(kind: u64, len: u64) -> Vec<u8> {
        number(((len - 1) << 2) | kind)
    }

    fn rel(back: bool, by: u64) -> Vec<u8> {
        number(by << 1 | back as u64)
    }

    /// The simplest UPS: one run XOR-ing every byte that differs, as beat's encoder writes it.
    fn ups_of(source: &[u8], target: &[u8]) -> Vec<u8> {
        let mut p = b"UPS1".to_vec();
        p.extend(number(source.len() as u64));
        p.extend(number(target.len() as u64));
        let at = |d: &[u8], i: usize| d.get(i).copied().unwrap_or(0);
        let len = source.len().max(target.len());
        let (mut i, mut last) = (0, 0);
        while i < len {
            if at(source, i) == at(target, i) {
                i += 1;
                continue;
            }
            p.extend(number((i - last) as u64));
            while i < len && at(source, i) != at(target, i) {
                p.push(at(source, i) ^ at(target, i));
                i += 1;
            }
            p.push(0);
            i += 1;
            last = i;
        }
        with_footer(p, source, target)
    }

    // ---- IPS ----

    #[test]
    fn ips_writes_its_records_and_grows_the_game() {
        let source = b"HELLO WORLD".to_vec();
        let p = ips_of(&[ips_record(0, b"J"), ips_record(6, b"THERE"), ips_record(14, b"!!")], None);
        assert_eq!(ips(&p, &source).unwrap(), b"JELLO THERE\0\0\0!!", "a record past the end fills the gap with zeros");
        assert_eq!(ips(b"PATCHEOF", &source).unwrap(), source, "an empty patch changes nothing");
    }

    #[test]
    fn ips_run_length_records_repeat_one_byte() {
        let p = ips_of(&[ips_rle(2, 5, 0xAA), ips_record(0, &[1])], None);
        assert_eq!(ips(&p, &[0; 10]).unwrap(), [1, 0, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0, 0, 0]);
        let grow = ips_of(&[ips_rle(4, 300, 7)], None);
        let out = ips(&grow, &[0; 4]).unwrap();
        assert_eq!(out.len(), 304);
        assert!(out[4..].iter().all(|b| *b == 7));
    }

    #[test]
    fn ips_truncates_with_lunar_ips_extension() {
        let p = ips_of(&[ips_record(1, b"Z")], Some(3));
        assert_eq!(ips(&p, b"ABCDEFG").unwrap(), b"AZC");
        // Three bytes after EOF and no more: only then is it a size (anything longer is junk and left alone).
        let mut junk = ips_of(&[], None);
        junk.extend_from_slice(b"1234");
        assert_eq!(ips(&junk, b"ABCDEFG").unwrap(), b"ABCDEFG");
    }

    #[test]
    fn ips_that_is_cut_short_or_no_ips_is_damaged() {
        assert!(matches!(ips(b"PATCH\x00\x00\x01\x00\x05ab", b"xxxx"), Err(Error::Damaged(_))), "record cut short");
        assert!(matches!(ips(b"PATCH\x00\x00\x01", b"xxxx"), Err(Error::Damaged(_))), "no EOF");
        assert!(matches!(ips(b"BPS1....", b"xxxx"), Err(Error::Damaged(_))));
        assert!(matches!(ips(b"", b"xxxx"), Err(Error::Damaged(_))));
    }

    #[test]
    fn ips_record_at_the_largest_offset_stays_in_bounds() {
        // The largest offset that isn't "EOF" plus the largest run: about 16 MB, well under MAX_OUTPUT.
        let p = ips_of(&[ips_rle(0xFF_FFFF, 0xFFFF, 1)], None);
        assert_eq!(ips(&p, b"").unwrap().len(), 0xFF_FFFF + 0xFFFF);
    }

    // ---- BPS ----

    #[test]
    fn bps_applies_all_four_commands() {
        let source = b"ABCDEFGHIJ";
        let target = b"ABCxyzHIJzzzzxyzABC";
        let mut c = Vec::new();
        c.extend(cmd(0, 3)); // SourceRead "ABC"
        c.extend(cmd(1, 3)); // TargetRead "xyz"
        c.extend_from_slice(b"xyz");
        c.extend(cmd(2, 3)); // SourceCopy "HIJ" from 7
        c.extend(rel(false, 7));
        c.extend(cmd(1, 1)); // TargetRead "z"
        c.push(b'z');
        c.extend(cmd(3, 3)); // TargetCopy from that z: "zzz", each byte one it has just written (a run)
        c.extend(rel(false, 9));
        c.extend(cmd(3, 3)); // TargetCopy "xyz": back from 12 to 3
        c.extend(rel(true, 9));
        c.extend(cmd(2, 3)); // SourceCopy "ABC": back from 10 to 0
        c.extend(rel(true, 10));
        let p = bps_of(source, target, &c);
        assert_eq!(bps(&p, source).unwrap(), target);
    }

    #[test]
    fn bps_for_another_version_is_refused_before_writing() {
        let (source, target) = (b"ORIGINAL".as_slice(), b"ORIGINAL!".as_slice());
        let mut c = cmd(0, 8);
        c.extend(cmd(1, 1));
        c.push(b'!');
        let p = bps_of(source, target, &c);
        assert_eq!(bps(&p, source).unwrap(), target);
        assert_eq!(bps(&p, b"ORIGINAX"), Err(Error::OtherVersion), "same size, other checksum");
        assert_eq!(bps(&p, b"ORIGINAL2"), Err(Error::OtherVersion), "other size");
    }

    #[test]
    fn bps_with_a_wrong_checksum_of_its_own_or_of_the_result_is_damaged() {
        let (source, target) = (b"ABCD".as_slice(), b"ABCE".as_slice());
        let mut c = cmd(0, 3);
        c.extend(cmd(1, 1));
        c.push(b'E');
        let mut p = bps_of(source, target, &c);
        let n = p.len();
        p[n - 13] ^= 1; // a byte of the commands: the patch's own checksum no longer fits
        assert_eq!(bps(&p, source), Err(Error::Damaged("the patch doesn't match its checksum")));
        // A patch whose result isn't what it promises: target checksum of other bytes, own checksum fixed up.
        let mut p = b"BPS1".to_vec();
        p.extend(number(4));
        p.extend(number(4));
        p.extend(number(0));
        p.extend(cmd(0, 4));
        let p = with_footer(p, source, target);
        assert_eq!(bps(&p, source), Err(Error::Damaged("the patched game doesn't match the patch's checksum")));
        assert!(matches!(bps(b"BPS1", source), Err(Error::Damaged(_))), "too short for its checksums");
    }

    #[test]
    fn bps_copies_from_outside_the_game_are_damaged_not_a_crash() {
        let source = b"ABCD";
        let target = b"ABCDABCD";
        // SourceCopy that starts before the game.
        let mut c = cmd(2, 4);
        c.extend(rel(true, 1));
        assert!(matches!(bps(&bps_of(source, target, &c), source), Err(Error::Damaged(_))));
        // SourceCopy that jumps as far forward as a patch can say.
        let mut c = cmd(2, 4);
        c.extend(rel(false, (usize::MAX >> 1) as u64));
        assert!(matches!(bps(&bps_of(source, target, &c), source), Err(Error::Damaged(_))));
        // TargetCopy of bytes not written yet.
        let mut c = cmd(3, 4);
        c.extend(rel(false, 0));
        assert!(matches!(bps(&bps_of(source, b"AAAA", &c), source), Err(Error::Damaged(_))));
        // A command longer than the game it makes.
        let c = cmd(0, 9);
        assert!(matches!(bps(&bps_of(source, target, &c), source), Err(Error::Damaged(_))));
        // SourceRead past the game's end (the game grows: there is no source byte there).
        let mut c = cmd(0, 4);
        c.extend(cmd(0, 4));
        assert!(matches!(bps(&bps_of(source, target, &c), source), Err(Error::Damaged(_))));
    }

    #[test]
    fn oversized_output_is_refused_before_allocating() {
        let source = b"tiny";
        // BPS naming a terabyte game.
        let mut p = b"BPS1".to_vec();
        p.extend(number(source.len() as u64));
        p.extend(number(1 << 40));
        p.extend(number(0));
        let p = with_footer(p, source, b"");
        assert_eq!(bps(&p, source), Err(Error::TooBig));
        // UPS one byte over the limit.
        let mut p = b"UPS1".to_vec();
        p.extend(number(source.len() as u64));
        p.extend(number(MAX_OUTPUT as u64 + 1));
        let p = with_footer(p, source, b"");
        assert_eq!(ups(&p, source), Err(Error::TooBig));
        // A number that doesn't fit at all.
        let mut p = b"BPS1".to_vec();
        p.extend([0u8; 12]);
        p.push(0x80);
        let p = with_footer(p, source, b"");
        assert!(matches!(bps(&p, source), Err(Error::Damaged(_))));
    }

    // ---- UPS ----

    #[test]
    fn ups_xors_its_runs_and_changes_the_size() {
        let source = b"The quick brown fox";
        for target in [b"The quick red fox!!".as_slice(), b"The slow".as_slice(), b"The quick brown fox jumps over".as_slice()] {
            let p = ups_of(source, target);
            assert_eq!(ups(&p, source).unwrap(), target, "{}", String::from_utf8_lossy(target));
        }
        assert_eq!(ups(&ups_of(source, source), source).unwrap(), source, "no runs");
    }

    #[test]
    fn ups_for_another_version_or_damaged_is_refused() {
        let (source, target) = (b"ABCDEFGH".as_slice(), b"ABCxEFGH".as_slice());
        let p = ups_of(source, target);
        assert_eq!(ups(&p, b"ABCDEFGI"), Err(Error::OtherVersion));
        assert_eq!(ups(&p, b"ABCDEFG"), Err(Error::OtherVersion));
        let mut bad = p.clone();
        bad[6] ^= 0x10;
        assert!(matches!(ups(&bad, source), Err(Error::Damaged(_))));
        assert!(matches!(ups(b"UPS1", source), Err(Error::Damaged(_))));
        // A run past the end of the game it makes is skipped, as in beat's reference; a result that isn't the promised
        // game is damaged.
        let mut p = b"UPS1".to_vec();
        p.extend(number(8));
        p.extend(number(8));
        p.extend(number(7));
        p.extend([1, 1, 0]);
        let p = with_footer(p, source, target);
        assert_eq!(ups(&p, source), Err(Error::Damaged("the patched game doesn't match the patch's checksum")));
        let mut p = b"UPS1".to_vec();
        p.extend(number(8));
        p.extend(number(4));
        p.extend(number(3));
        p.extend([b'D' ^ b'x', 9, 9, 0]);
        assert_eq!(ups(&with_footer(p, source, b"ABCx"), source).unwrap(), b"ABCx", "the game shrinks; bytes past it are skipped");
    }

    // ---- files next to the game ----

    fn scratch(name: &str) -> crate::testutil::TestDir {
        TestDir::new(&format!("softpatch-{name}"))
    }

    #[test]
    fn the_patch_has_the_games_name_and_ips_comes_first_then_its_stack() {
        let d = scratch("find");
        let rom = d.join("Game (USA).sfc");
        std::fs::write(&rom, b"x").unwrap();
        assert!(find(&rom).is_empty(), "no patch: nothing to do");
        std::fs::write(d.join("Game (USA).ups"), b"").unwrap();
        assert_eq!(find(&rom), [d.join("Game (USA).ups")]);
        std::fs::write(d.join("Game (USA).BPS"), b"").unwrap();
        assert_eq!(find(&rom), [d.join("Game (USA).BPS")], "BPS before UPS, the ending in capitals too");
        for n in ["Game (USA).ips", "Game (USA).ips1", "Game (USA).ips2", "Game (USA).ips4", "Other.ips"] {
            std::fs::write(d.join(n), b"").unwrap();
        }
        assert_eq!(find(&rom), [d.join("Game (USA).ips"), d.join("Game (USA).ips1"), d.join("Game (USA).ips2")], "the stack ends at the first gap");
        assert_eq!(find(&d.join("Game (USA).zip")), find(&rom), "a zip's patch has the zip's name");
        assert_eq!(Format::of(Path::new("a.ips2")), Some(Format::Ips));
        assert_eq!(Format::of(Path::new("a.BPS")), Some(Format::Bps));
        assert_eq!(Format::of(Path::new("a.txt")), None);
    }

    #[test]
    fn stacked_patches_apply_in_order() {
        let d = scratch("stack");
        let rom = d.join("Game.gb");
        std::fs::write(&rom, b"AAAA").unwrap();
        std::fs::write(d.join("Game.ips"), ips_of(&[ips_record(0, b"B")], None)).unwrap();
        std::fs::write(d.join("Game.ips1"), ips_of(&[ips_record(1, b"C")], None)).unwrap();
        let p = for_core(&rom, &find(&rom), &["gb"], false, &d).unwrap();
        assert_eq!(p.data, b"BCAA");
        assert_eq!(p.names, ["Game.ips", "Game.ips1"]);
        assert_eq!(p.path, rom, "a core that takes the bytes sees the game's own path");
        assert!(p.temp.is_none());
    }

    #[test]
    fn refusals_say_why_and_what_to_do() {
        assert_eq!(
            message(Refusal::OtherVersion, "Game.bps"),
            "The patch Game.bps is for another version of the game. Use the version it was made for, or take the patch out of the folder to play the original."
        );
        for kind in ["version", "damaged", "big", "kind"] {
            let m = message(Refusal::named(kind).unwrap(), "Game.ips");
            assert!(is_refusal(&m), "{m}");
            assert!(m.contains("Game.ips"), "{m}");
            assert!(!crate::fallback::should_retry(false, crate::fallback::StartOutcome::NoFrame, false, Some(&m)), "RetroArch would start the original: {m}");
        }
        assert!(!is_refusal("The core couldn't load this game."));
    }

    #[test]
    fn a_patch_for_another_version_stops_the_start_with_its_reason() {
        let d = scratch("mismatch");
        let rom = d.join("Game.sfc");
        std::fs::write(&rom, b"USA 1.1").unwrap();
        let mut c = cmd(0, 7);
        c.extend(cmd(1, 1));
        c.push(b'!');
        std::fs::write(d.join("Game.bps"), bps_of(b"USA 1.0", b"USA 1.0!", &c)).unwrap();
        let err = for_core(&rom, &find(&rom), &["sfc"], false, &d).unwrap_err();
        assert_eq!(err, message(Refusal::OtherVersion, "Game.bps"));
        assert!(matches!(patched_content(&rom), Some(Err(_))), "no hash of the original for achievements");
        std::fs::write(d.join("Game.bps"), b"BPS1 not really").unwrap();
        assert_eq!(for_core(&rom, &find(&rom), &["sfc"], false, &d).unwrap_err(), message(Refusal::Damaged, "Game.bps"));
    }

    #[test]
    fn discs_folders_and_arcade_zips_are_not_patched_but_refused() {
        let d = scratch("kinds");
        for (game, exts) in [("Disc.cue", &["cue"][..]), ("Set.zip", &["zip"][..]), ("Playlist.m3u", &["m3u"][..])] {
            let rom = d.join(game);
            std::fs::write(&rom, b"x").unwrap();
            let patch = Path::new(game).with_extension("ips");
            std::fs::write(d.join(&patch), ips_of(&[], None)).unwrap();
            let err = for_core(&rom, &find(&rom), exts, true, &d).unwrap_err();
            assert_eq!(err, message(Refusal::Kind, &patch.to_string_lossy()), "{game}");
        }
        let folder = d.join("Monkey");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(d.join("Monkey.ips"), ips_of(&[], None)).unwrap();
        assert!(for_core(&folder, &find(&folder), &[], true, &d).is_err());
    }

    #[test]
    fn a_core_that_opens_the_file_gets_a_patched_copy_removed_afterwards() {
        let d = scratch("fullpath");
        let tmp = d.join("tmp");
        std::fs::create_dir_all(&tmp).unwrap();
        let rom = d.join("Game.n64");
        std::fs::write(&rom, b"ROM!").unwrap();
        std::fs::write(d.join("Game.ips"), ips_of(&[ips_record(3, b"?")], None)).unwrap();
        let p = for_core(&rom, &find(&rom), &["n64", "z64"], true, &tmp).unwrap();
        assert!(p.data.is_empty(), "the core reads the file");
        assert_eq!(p.path.file_name().unwrap(), "Game.n64", "the copy keeps the game's file name");
        assert!(p.path.starts_with(&tmp));
        assert_eq!(std::fs::read(&p.path).unwrap(), b"ROM?");
        assert_eq!(std::fs::read(&rom).unwrap(), b"ROM!", "the game on the SD card is never changed");
        let dir = p.temp.as_ref().unwrap().path().to_path_buf();
        drop(p);
        assert!(!dir.exists(), "the copy goes with the game");
        // What a killed run left: removed by the next clean-up; this run's own copy stays.
        let dead = tmp.join(format!("{TEMP_PREFIX}{}", u32::MAX - 1));
        std::fs::create_dir_all(&dead).unwrap();
        std::fs::write(dead.join("Game.n64"), b"old").unwrap();
        let mine = TempDir::new(&tmp).unwrap();
        clean_stale(&tmp);
        assert!(!dead.exists());
        assert!(mine.path().exists());
        drop(mine);
    }

    #[test]
    fn a_zipped_game_is_unpacked_then_patched() {
        let d = scratch("zip");
        let zip = d.join("Game.zip");
        // One stored entry, as `archive` reads it.
        let (name, data) = (b"Game (USA).gb", b"GBGB");
        let crc = crc32fast::hash(data);
        let mut z = Vec::new();
        let local = |z: &mut Vec<u8>| {
            z.extend_from_slice(&[0x50, 0x4b, 3, 4, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            z.extend_from_slice(&crc.to_le_bytes());
            z.extend_from_slice(&(data.len() as u32).to_le_bytes());
            z.extend_from_slice(&(data.len() as u32).to_le_bytes());
            z.extend_from_slice(&(name.len() as u16).to_le_bytes());
            z.extend_from_slice(&[0, 0]);
            z.extend_from_slice(name);
            z.extend_from_slice(data);
        };
        local(&mut z);
        let dir_at = z.len();
        z.extend_from_slice(&[0x50, 0x4b, 1, 2, 20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        z.extend_from_slice(&crc.to_le_bytes());
        z.extend_from_slice(&(data.len() as u32).to_le_bytes());
        z.extend_from_slice(&(data.len() as u32).to_le_bytes());
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&[0; 12]);
        z.extend_from_slice(&0u32.to_le_bytes());
        z.extend_from_slice(name);
        let dir_len = z.len() - dir_at;
        z.extend_from_slice(&[0x50, 0x4b, 5, 6, 0, 0, 0, 0, 1, 0, 1, 0]);
        z.extend_from_slice(&(dir_len as u32).to_le_bytes());
        z.extend_from_slice(&(dir_at as u32).to_le_bytes());
        z.extend_from_slice(&[0, 0]);
        std::fs::write(&zip, z).unwrap();
        std::fs::write(d.join("Game.ips"), ips_of(&[ips_record(0, b"X")], None)).unwrap();
        let p = for_core(&zip, &find(&zip), &["gb"], false, &d).unwrap();
        assert_eq!(p.data, b"XBGB");
        assert_eq!(p.path, d.join("Game (USA).gb"), "the core sees the file inside, as without a patch");
        let (path, data) = patched_content(&zip).unwrap().unwrap();
        assert_eq!((path, data), (d.join("Game (USA).gb"), b"XBGB".to_vec()), "achievements hash the patched game");
    }

    #[test]
    fn no_patch_means_nothing_changes() {
        let d = scratch("none");
        let rom = d.join("Game.gba");
        std::fs::write(&rom, b"x").unwrap();
        assert!(patched_content(&rom).is_none());
    }

    #[test]
    fn inspect_extracts_bps_and_ups_checksums_and_rejects_corrupt_files() {
        let (src, dst) = (b"SUPER MARIO WORLD".as_slice(), b"SUPER KAIZO WORLD".as_slice());
        let mut c = cmd(0, 6);
        c.extend(cmd(1, 5));
        c.extend_from_slice(b"KAIZO");
        c.extend(cmd(0, 6));
        let bps_bytes = bps_of(src, dst, &c);
        let meta = inspect(Format::Bps, &bps_bytes).unwrap();
        assert_eq!(meta.source_crc, Some(crc32fast::hash(src)));
        assert_eq!(meta.target_crc, Some(crc32fast::hash(dst)));
        assert_eq!(meta.source_size, Some(src.len()));
        assert_eq!(meta.target_size, Some(dst.len()));

        let ups_bytes = ups_of(src, dst);
        let meta_u = inspect(Format::Ups, &ups_bytes).unwrap();
        assert_eq!(meta_u.source_crc, Some(crc32fast::hash(src)));
        assert_eq!(meta_u.target_crc, Some(crc32fast::hash(dst)));

        let ips_bytes = ips_of(&[ips_record(0, b"X")], None);
        let meta_i = inspect(Format::Ips, &ips_bytes).unwrap();
        assert_eq!(meta_i.source_crc, None);

        assert!(inspect(Format::Bps, b"NOT A BPS").is_err());
        assert!(inspect(Format::Ips, b"NOT AN IPS").is_err());
    }

    #[test]
    fn find_all_discovers_beside_and_patches_subfolder_and_persists_choice() {
        let d = scratch("multi-choice");
        let data = d.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let rom = d.join("Zelda.sfc");
        std::fs::write(&rom, b"ORIG").unwrap();
        let pdir = d.join("patches").join("Zelda");
        std::fs::create_dir_all(&pdir).unwrap();
        std::fs::write(pdir.join("German.bps"), b"german").unwrap();
        std::fs::write(pdir.join("Randomizer.ips"), b"randomizer").unwrap();
        let all = find_all(&rom);
        assert_eq!(all.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(), ["German", "Randomizer"]);
        // Default activates first patch.
        assert_eq!(active_entry(&data, &rom).unwrap().label, "German");
        // Switching to Original disables patching.
        assert!(set_selected_choice(&data, &rom, Some(CHOICE_NONE)));
        assert!(active_entry(&data, &rom).is_none());
        assert!(active_patches(&data, &rom).is_empty());
        // Switching to Randomizer persists across reloads.
        assert!(set_selected_choice(&data, &rom, Some(&all[1].id)));
        assert_eq!(active_entry(&data, &rom).unwrap().label, "Randomizer");
        // Deterministic patch keys stay distinct.
        let k1 = patch_key(&all[0].files).unwrap();
        let k2 = patch_key(&all[1].files).unwrap();
        assert_ne!(k1, k2);
        assert_eq!(k1, patch_key(&all[0].files).unwrap());
        assert!(is_patch_save_stem(&save_stem(&rom, &all[0].files), "Zelda"));
        assert!(!is_patch_save_stem("Zelda", "Zelda"));
    }

    /// An edition is what its patches hold: two patches whose names differ only in case (a case-sensitive card) are two
    /// editions with two saves; the same patch on another card or under another name finds the same save; a patch
    /// replaced under its old name is another edition and never loads the old one's save.
    #[test]
    fn editions_are_told_apart_by_what_their_patches_hold_not_by_their_names() {
        let d = scratch("edition-identity");
        let rom = d.join("Zelda.sfc");
        std::fs::write(&rom, b"ORIG").unwrap();
        let pdir = d.join("patches").join("Zelda");
        std::fs::create_dir_all(&pdir).unwrap();
        std::fs::write(pdir.join("Hack.ips"), ips_of(&[ips_record(0, b"A")], None)).unwrap();
        std::fs::write(pdir.join("hack.ips"), ips_of(&[ips_record(0, b"B")], None)).unwrap();
        let mut all = find_all(&rom);
        all.sort_by_key(|e| name(&e.files[0]));
        assert_eq!(all.iter().map(|e| name(&e.files[0])).collect::<Vec<_>>(), ["Hack.ips", "hack.ips"], "a case-sensitive card shows both");
        assert_ne!(save_stem(&rom, &all[0].files), save_stem(&rom, &all[1].files), "two editions never share a save");

        // The same patch on another card, named differently and beside the game there.
        let other = scratch("edition-identity-card2");
        let rom2 = other.join("Zelda.sfc");
        std::fs::write(&rom2, b"ORIG").unwrap();
        std::fs::write(other.join("Zelda.ips"), std::fs::read(pdir.join("Hack.ips")).unwrap()).unwrap();
        assert_eq!(save_stem(&rom2, &find(&rom2)), save_stem(&rom, &all[0].files), "one edition, one save, on any card");

        // The player replaces the patch with another under the same name.
        let before = save_stem(&rom, &all[0].files);
        std::fs::write(pdir.join("Hack.ips"), ips_of(&[ips_record(0, b"C"), ips_record(4, b"D")], None)).unwrap();
        assert_ne!(save_stem(&rom, &all[0].files), before, "another patch is another edition");
    }

    /// The upgrade from 0.9, where the patch beside the game ran on every start: the player picks the Original first,
    /// then the hack, and plays on in both. The Original never loads the hack's save or moment, and the two stay apart.
    #[test]
    fn after_the_upgrade_the_original_and_the_hack_each_play_on_their_own() {
        let d = scratch("migrate-original-first");
        let data = d.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let roms = d.join("roms/snes");
        let legacy_base = d.join("savestates/snes/Game");
        let (rom, patches) = legacy_fixture(&roms, &roms, &legacy_base);
        let mark = crate::frozen::Mark::new_for_patches("pocket-core", "snes9x", &rom, &patches, None).unwrap();
        let original_srm = roms.join("Game.srm");
        let hack_srm = roms.join(format!("{}.srm", save_stem(&rom, &patches)));
        let hack_base = crate::slots::apply_patch_key(legacy_base.clone(), &patches);

        // The Original's start (no patch active) settles the patch beside the game first.
        assert_eq!(legacy_stack(&rom), patches);
        let out = migrate_legacy(&data, &rom, "snes9x", &legacy_stack(&rom), Some(&roms), Some((&legacy_base, &hack_base)), Some(&mark));
        assert_eq!(out.saves_copied, 1);
        assert!(!original_srm.exists(), "the Original starts without the hack's save");
        assert!(crate::state_file::read(&crate::slots::auto_path(&legacy_base)).is_err(), "and without its moment");

        // Both editions play on.
        std::fs::write(&original_srm, b"ORIGINAL_PROGRESS").unwrap();
        assert_eq!(std::fs::read(&hack_srm).unwrap(), b"HACK_SRAM_V09", "the hack keeps its 0.9 progress");
        std::fs::write(&hack_srm, b"HACK_PROGRESS").unwrap();
        assert_eq!(std::fs::read(&original_srm).unwrap(), b"ORIGINAL_PROGRESS");
        assert_eq!(crate::state_file::read(&crate::slots::auto_path(&hack_base)).unwrap(), b"HACK_AUTO_V09");

        // A hack that already has its own save: the old one is set aside beside it, out of the Original's way.
        let d2 = scratch("migrate-original-first-target");
        let data2 = d2.join("data");
        std::fs::create_dir_all(&data2).unwrap();
        let roms2 = d2.join("roms/snes");
        let legacy2 = d2.join("savestates/snes/Game");
        let (rom2, patches2) = legacy_fixture(&roms2, &roms2, &legacy2);
        let hack2 = roms2.join(format!("{}.srm", save_stem(&rom2, &patches2)));
        std::fs::write(&hack2, b"HACK_NEWER").unwrap();
        let mark2 = crate::frozen::Mark::new_for_patches("pocket-core", "snes9x", &rom2, &patches2, None).unwrap();
        let base2 = crate::slots::apply_patch_key(legacy2.clone(), &patches2);
        migrate_legacy(&data2, &rom2, "snes9x", &patches2, Some(&roms2), Some((&legacy2, &base2)), Some(&mark2));
        assert_eq!(std::fs::read(&hack2).unwrap(), b"HACK_NEWER", "the hack's own save is never replaced");
        assert!(!roms2.join("Game.srm").exists(), "the Original never loads the hack's older save");
        assert_eq!(std::fs::read(with_suffix(&hack2, ".older")).unwrap(), b"HACK_SRAM_V09", "nothing is deleted");
    }

    #[test]
    fn fan_edition_shows_for_patched_game_and_hides_with_custom_cover_or_original() {
        let d = scratch("fan-edition-gate");
        let data = d.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let rom = d.join("Metroid.sfc");
        std::fs::write(&rom, b"ROM").unwrap();
        assert!(!show_fan_edition(&data, "snes", &rom), "no patch: no Fan Edition");
        let pdir = d.join("patches").join("Metroid");
        std::fs::create_dir_all(&pdir).unwrap();
        std::fs::write(pdir.join("Redux.bps"), b"x").unwrap();
        assert!(show_fan_edition(&data, "snes", &rom), "active patch without custom cover: Fan Edition on");
        // Choosing Original turns it off.
        set_selected_choice(&data, &rom, Some(CHOICE_NONE));
        assert!(!show_fan_edition(&data, "snes", &rom), "Original chosen: Fan Edition off");
        // Re-enabling patch turns it back on.
        set_selected_choice(&data, &rom, None);
        assert!(show_fan_edition(&data, "snes", &rom));
        // Placing a custom cover turns Fan Edition off so the player's own artwork shines cleanly.
        let custom = crate::covers::custom::path(&data, "snes", &rom);
        std::fs::create_dir_all(custom.parent().unwrap()).unwrap();
        std::fs::write(&custom, b"png").unwrap();
        assert!(!show_fan_edition(&data, "snes", &rom), "custom cover present: Fan Edition off");
    }

    #[test]
    fn hardened_patch_launch_and_edit_see_same_tick_in_place_changes() {
        let d = scratch("same-tick");
        let rom = d.join("roms/A.sfc");
        std::fs::create_dir_all(d.join("roms")).unwrap();
        for name in ["A.sfc", "A.ips", "A.bps"] { std::fs::write(d.join("roms").join(name), b"x").unwrap(); }
        let file = d.join(CHOICES_FILE);
        COARSE_CLOCK.with(|c| c.set(true));
        std::fs::write(&file, br#"{"A.sfc":"A.ips"}"#).unwrap();
        assert_eq!(selected_choice(&d, &rom).as_deref(), Some("A.ips"));
        std::fs::write(&file, br#"{"A.sfc":"A.bps"}"#).unwrap();
        let launch = active_patches_for_launch(&d, &rom);
        assert!(set_selected_choice(&d, &d.join("B.sfc"), Some(CHOICE_NONE)));
        COARSE_CLOCK.with(|c| c.set(false));
        let map: BTreeMap<String, String> = crate::fsutil::read_json_or_backup(&file).unwrap();
        assert_eq!((launch, map["A.sfc"].as_str()), (vec![d.join("roms/A.bps")], "A.bps"));
    }

    #[test]
    fn hardened_patch_concurrent_updates_keep_every_selection() {
        let d = scratch("concurrent-choices");
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            for i in 0..8 {
                let (d, start) = (&d, &start);
                scope.spawn(move || {
                    start.wait();
                    assert!(set_selected_choice(d, &d.join(format!("{i}.gb")), Some(CHOICE_NONE)));
                });
            }
        });
        let saved: BTreeMap<String, String> = crate::fsutil::read_json_or_backup(&d.join(CHOICES_FILE)).unwrap();
        assert_eq!(saved.len(), 8);
    }

    /// The shelf asks for the patch choice of every spine it paints: `softpatches.json` is read and parsed once while
    /// it stays the same, and every change is seen at once: another writer's (a new file on the card, even one of the
    /// same length within the same clock tick), this process's own, the file removed.
    #[test]
    fn patch_choices_are_parsed_once_until_the_file_changes() {
        let d = scratch("choices-cache");
        let data = d.join("data");
        let roms = d.join("roms/snes");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&roms).unwrap();
        let (a, b) = (roms.join("Alpha.sfc"), roms.join("Beta.sfc"));
        let parsed = || CHOICES_PARSED.with(|n| n.get());
        let write = |a_choice: &str| {
            let mut map = BTreeMap::new();
            map.insert(choice_key(&a), a_choice.to_string());
            map.insert(choice_key(&b), CHOICE_NONE.to_string());
            crate::fsutil::write_json(&data.join(CHOICES_FILE), &map).unwrap();
        };
        write("Alpha.bps");
        let start = parsed();
        for _ in 0..40 {
            assert_eq!(selected_choice(&data, &a).as_deref(), Some("Alpha.bps"));
            assert_eq!(Choices::load(&data).get(&b), Some(CHOICE_NONE));
        }
        assert_eq!(parsed() - start, 1, "80 spines, one read");
        // Another writer, same length, right after: seen.
        write("Alpha.ips");
        assert_eq!(selected_choice(&data, &a).as_deref(), Some("Alpha.ips"));
        assert_eq!(parsed() - start, 2);
        // This process's own change: seen at once.
        assert!(set_selected_choice(&data, &a, Some("Alpha.ups")));
        assert_eq!(selected_choice(&data, &a).as_deref(), Some("Alpha.ups"));
        assert_eq!(selected_choice(&data, &b).as_deref(), Some(CHOICE_NONE));
        // Removed (with its backup): back to automatic.
        std::fs::remove_file(data.join(CHOICES_FILE)).unwrap();
        let _ = std::fs::remove_file(crate::fsutil::backup_path(&data.join(CHOICES_FILE)));
        assert_eq!(selected_choice(&data, &a), None);
        // Another data folder has its own choices.
        let other = d.join("other");
        std::fs::create_dir_all(&other).unwrap();
        assert_eq!(selected_choice(&other, &b), None);
    }

    #[test]
    fn choice_key_survives_mount_path_changes_and_reads_legacy_absolute_keys() {
        let d = scratch("portable-choice");
        let data = d.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let rom_a = d.join("mount1/roms/snes/Chrono.sfc");
        let rom_b = d.join("mount2/games-external/snes/Chrono.sfc");
        std::fs::create_dir_all(rom_a.parent().unwrap()).unwrap();
        std::fs::create_dir_all(rom_b.parent().unwrap()).unwrap();
        std::fs::write(&rom_a, b"ROM").unwrap();
        std::fs::write(&rom_b, b"ROM").unwrap();
        assert_eq!(choice_key(&rom_a), "snes/Chrono.sfc");
        assert_eq!(choice_key(&rom_b), "snes/Chrono.sfc");

        assert!(set_selected_choice(&data, &rom_a, Some(CHOICE_NONE)));
        assert_eq!(selected_choice(&data, &rom_b).as_deref(), Some(CHOICE_NONE), "choice follows the game across mount paths");

        // Legacy absolute-path entries written by earlier builds are still read and cleaned up on save.
        let mut legacy = BTreeMap::new();
        legacy.insert(rom_a.to_string_lossy().into_owned(), "Chrono.ips".to_string());
        crate::fsutil::write_json(&data.join(CHOICES_FILE), &legacy).unwrap();
        assert_eq!(selected_choice(&data, &rom_a).as_deref(), Some("Chrono.ips"));
        assert!(set_selected_choice(&data, &rom_a, Some("Chrono.bps")));
        let stored = load_choices(&data).expect("stored patch choices");
        assert_eq!(stored.get("snes/Chrono.sfc").map(String::as_str), Some("Chrono.bps"));
        assert!(!stored.contains_key(rom_a.to_string_lossy().as_ref()), "legacy duplicate key removed");
    }

    #[test]
    fn pre_010_beside_rom_hack_migrates_saves_states_earlier_and_mark_once_out_of_the_originals_place() {
        let d = scratch("pre-010-migrate");
        let data = d.join("data");
        let roms = d.join("roms/snes");
        let states_dir = d.join("savestates/snes");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&roms).unwrap();
        std::fs::create_dir_all(&states_dir).unwrap();

        // 0.9 card fixture: Game.sfc + Game.ips beside it + Game.srm + Game.rtc + Auto + Slot 1 + Earlier + recents Mark.
        let rom = roms.join("Game.sfc");
        let patch = roms.join("Game.ips");
        std::fs::write(&rom, b"SNES_BASE_ROM_09").unwrap();
        std::fs::write(&patch, ips_of(&[ips_record(0, b"HACK")], None)).unwrap();

        let orig_srm = roms.join("Game.srm");
        let orig_rtc = roms.join("Game.rtc");
        std::fs::write(&orig_srm, b"HACK_SRAM_V09").unwrap();
        std::fs::write(&orig_rtc, b"HACK_RTC").unwrap();

        let legacy_base = states_dir.join("Game");
        let legacy_auto = crate::slots::auto_path(&legacy_base);
        let legacy_slot1 = crate::slots::state_path(&legacy_base, 0);
        let legacy_earlier = crate::timeline::path(&legacy_base, crate::timeline::Name { kind: crate::timeline::Kind::Every, n: 1 });
        crate::state_file::lay_out(&legacy_auto, b"HACK_AUTO_V09").unwrap();
        std::fs::write(crate::slots::preview_path(&legacy_auto), b"AUTO_PNG").unwrap();
        crate::state_file::lay_out(&legacy_slot1, b"HACK_SLOT1_V09").unwrap();
        crate::state_file::lay_out(&legacy_earlier, b"HACK_EARLIER1").unwrap();

        let patches = vec![patch.clone()];
        let mark = crate::frozen::Mark::new_for_patches("pocket-core", "snes9x", &rom, &patches, None).unwrap();
        assert_eq!(mark.patches, Some(crate::frozen::patch_stack_of(&patches)));

        let patched_base = crate::slots::apply_patch_key(legacy_base.clone(), &patches);
        let patched_stem = save_stem(&rom, &patches);
        let patched_srm = roms.join(format!("{patched_stem}.srm"));
        let patched_rtc = roms.join(format!("{patched_stem}.rtc"));
        let patched_auto = crate::slots::auto_path(&patched_base);
        let patched_slot1 = crate::slots::state_path(&patched_base, 0);
        let patched_earlier = crate::timeline::path(&patched_base, crate::timeline::Name { kind: crate::timeline::Kind::Every, n: 1 });

        // First patched access migrates saves + states + Earlier + Mark into the isolated namespace.
        let outcome = migrate_legacy(&data, &rom, "snes9x", &patches, Some(&roms), Some((&legacy_base, &patched_base)), Some(&mark));
        assert_eq!(outcome.saves_copied, 2, "both .srm and .rtc copied");
        assert!(outcome.states_copied >= 3, "auto, slot 1 and earlier moved");

        // Patched namespace now has every piece of progress.
        assert_eq!(std::fs::read(&patched_srm).unwrap(), b"HACK_SRAM_V09");
        assert_eq!(std::fs::read(&patched_rtc).unwrap(), b"HACK_RTC");
        assert_eq!(crate::state_file::read(&patched_auto).unwrap(), b"HACK_AUTO_V09");
        assert_eq!(std::fs::read(crate::slots::preview_path(&patched_auto)).unwrap(), b"AUTO_PNG");
        assert_eq!(crate::state_file::read(&patched_slot1).unwrap(), b"HACK_SLOT1_V09");
        assert_eq!(crate::state_file::read(&patched_earlier).unwrap(), b"HACK_EARLIER1");
        assert_eq!(crate::frozen_phone::read_mark(&patched_base).as_ref(), Some(&mark));

        // The hack's files left the Original's place (moved, nothing deleted): the Original starts from its own.
        assert!(!orig_srm.exists() && !orig_rtc.exists(), "the Original never loads the hack's save");
        assert!(crate::state_file::read(&legacy_auto).is_err(), "the Original never resumes the hack's moment");
        assert!(crate::state_file::read(&legacy_slot1).is_err());

        // Frozen check sees the migrated Continue moment for the patched game.
        let g = crate::frozen::Game {
            system: "snes".into(),
            path: rom.clone(),
            emulator: "pocket-core".into(),
            core: "snes9x".into(),
            mark: crate::frozen_phone::read_mark(&patched_base),
            patches: patches.clone(),
        };
        assert!(crate::frozen::is_frozen(&g, &crate::frozen_phone::files(&patched_base)));

        // Marker prevents double migration: deleting the migrated save does NOT re-copy from legacy.
        std::fs::remove_file(&patched_srm).unwrap();
        let second = migrate_legacy(&data, &rom, "snes9x", &patches, Some(&roms), Some((&legacy_base, &patched_base)), Some(&mark));
        assert_eq!(second, MigrateOutcome::default(), "marker stops re-copying");
        assert!(!patched_srm.exists(), "deleted patch save stays deleted");
    }

    #[test]
    fn migration_skips_states_when_mark_belongs_to_original_and_never_copies_for_patches_subfolder() {
        let d = scratch("migrate-guards");
        let data = d.join("data");
        let roms = d.join("roms/gba");
        let states_dir = d.join("savestates/gba");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&roms).unwrap();
        std::fs::create_dir_all(&states_dir).unwrap();

        let rom = roms.join("Zelda.gba");
        std::fs::write(&rom, b"GBA_ROM").unwrap();
        let patch = roms.join("Zelda.ips");
        std::fs::write(&patch, ips_of(&[ips_record(0, b"X")], None)).unwrap();
        std::fs::write(roms.join("Zelda.srm"), b"ORIG_SAVE").unwrap();

        let legacy_base = states_dir.join("Zelda");
        crate::state_file::lay_out(&crate::slots::auto_path(&legacy_base), b"ORIG_AUTO").unwrap();
        // Mark proves the last run was unpatched Original (patches == Some(0)).
        let orig_mark = crate::frozen::Mark::new_for_patches("pocket-core", "mgba", &rom, &[], None).unwrap();
        let patched_base = crate::slots::apply_patch_key(legacy_base.clone(), &[patch.clone()]);
        let out = migrate_legacy(&data, &rom, "mgba", &[patch.clone()], Some(&roms), Some((&legacy_base, &patched_base)), Some(&orig_mark));
        assert_eq!(out, MigrateOutcome::default(), "proven Original mark prevents copying Original's save/state into a new patch");
        assert!(!crate::slots::auto_path(&patched_base).exists());
        assert!(!roms.join(format!("{}.srm", save_stem(&rom, &[patch]))).exists());

        // Patches under patches/<stem>/ are a 0.10 layout and never trigger pre-0.10 migration.
        let pdir = roms.join("patches/Zelda");
        std::fs::create_dir_all(&pdir).unwrap();
        let sub_patch = pdir.join("Redux.ips");
        std::fs::write(&sub_patch, ips_of(&[ips_record(0, b"Y")], None)).unwrap();
        let sub_base = crate::slots::apply_patch_key(legacy_base.clone(), &[sub_patch.clone()]);
        let out2 = migrate_legacy(&data, &rom, "mgba", &[sub_patch.clone()], Some(&roms), Some((&legacy_base, &sub_base)), None);
        assert_eq!(out2, MigrateOutcome::default());
        assert!(!roms.join(format!("{}.srm", save_stem(&rom, &[sub_patch]))).exists());
    }

    /// A pre-0.10 fixture: `Game.sfc` with `Game.ips` beside it, a battery save in `save_dir` and an Auto state at
    /// `legacy_base`. Returns (rom, patches).
    fn legacy_fixture(roms: &Path, save_dir: &Path, legacy_base: &Path) -> (PathBuf, Vec<PathBuf>) {
        for dir in [roms, save_dir, legacy_base.parent().unwrap()] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let rom = roms.join("Game.sfc");
        let patch = roms.join("Game.ips");
        std::fs::write(&rom, b"SNES_BASE_ROM_09").unwrap();
        std::fs::write(&patch, ips_of(&[ips_record(0, b"HACK")], None)).unwrap();
        std::fs::write(save_dir.join("Game.srm"), b"HACK_SRAM_V09").unwrap();
        crate::state_file::lay_out(&crate::slots::auto_path(legacy_base), b"HACK_AUTO_V09").unwrap();
        (rom, vec![patch])
    }

    #[test]
    fn a_card_looking_at_the_rom_folder_never_closes_the_android_players_migration() {
        let d = scratch("migrate-android-place");
        let data = d.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let roms = d.join("roms/snes");
        // The Android player's layout: saves in <player>/saves/<key>, states in <player>/states/<key>/<stem>.
        let key = "0123456789abcdef";
        let player = d.join("player");
        let player_saves = player.join("saves").join(key);
        let legacy_base = player.join("states").join(key).join("Game");
        let (rom, patches) = legacy_fixture(&roms, &player_saves, &legacy_base);
        std::fs::remove_file(roms.join("Game.srm")).ok();
        let patched_base = crate::slots::apply_patch_key(legacy_base.clone(), &patches);
        // The player's own mark beside the old states: this patch, this ROM, this core.
        crate::frozen_phone::write_mark(&legacy_base, &crate::frozen::Mark::new_for_patches(crate::frozen_phone::EMULATOR, "snes9x", &rom, &patches, None).unwrap());

        // The card (or the launch preparation) runs first, looking for battery saves beside the ROM, where Android has none.
        let card = migrate_legacy(&data, &rom, "snes9x", &patches, Some(&roms), Some((&legacy_base, &patched_base)), None);
        assert_eq!(card.saves_copied, 0, "nothing beside the ROM");
        assert!(card.states_copied >= 1, "the state base is the player's, so the states come along");

        // The player then starts the game with its real save folder: the old battery save still comes along.
        let player_run = migrate_legacy(&data, &rom, "snes9x", &patches, Some(&player_saves), Some((&legacy_base, &patched_base)), None);
        assert_eq!(player_run.saves_copied, 1, "the player's save folder is its own place, not closed by the card's look");
        let patched_srm = player_saves.join(format!("{}.srm", save_stem(&rom, &patches)));
        assert_eq!(std::fs::read(&patched_srm).unwrap(), b"HACK_SRAM_V09");
        assert!(!player_saves.join("Game.srm").exists(), "the hack's save left the Original's place");

        // The shared layout answers the player's folder for its state bases, also for a core's own namespace.
        assert_eq!(android_player_save_dir(&legacy_base), Some(player_saves.clone()));
        assert_eq!(android_player_save_dir(&crate::ds::state_base(&legacy_base, "dsperate")), Some(player_saves.clone()));
        assert_eq!(android_player_save_dir(&d.join("savestates/snes/Game")), None, "a Linux state base is no player's");
    }

    #[test]
    fn a_refused_copy_leaves_the_migration_open_for_the_next_start() {
        let d = scratch("migrate-io-failure");
        let data = d.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let roms = d.join("roms/snes");
        let legacy_base = d.join("savestates/snes/Game");
        let (rom, patches) = legacy_fixture(&roms, &roms, &legacy_base);
        let mark = crate::frozen::Mark::new_for_patches("pocket-core", "snes9x", &rom, &patches, None).unwrap();
        // The patched states' folder can't be made: a file is in the way.
        let blocker = d.join("blocked");
        std::fs::write(&blocker, b"file").unwrap();
        let patched_base = crate::slots::apply_patch_key(blocker.join("snes/Game"), &patches);

        let first = migrate_legacy(&data, &rom, "snes9x", &patches, None, Some((&legacy_base, &patched_base)), Some(&mark));
        assert_eq!(first.states_copied, 0);
        assert!(!crate::slots::auto_path(&patched_base).exists());

        // The card works again: the next start takes the states over.
        std::fs::remove_file(&blocker).unwrap();
        let second = migrate_legacy(&data, &rom, "snes9x", &patches, None, Some((&legacy_base, &patched_base)), Some(&mark));
        assert!(second.states_copied >= 1, "a failed copy must not close the migration");
        assert_eq!(crate::state_file::read(&crate::slots::auto_path(&patched_base)).unwrap(), b"HACK_AUTO_V09");
    }

    #[test]
    fn an_original_that_only_now_got_a_patch_keeps_its_save_and_the_hack_starts_fresh() {
        let d = scratch("migrate-new-patch");
        let data = d.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let roms = d.join("roms/snes");
        let legacy_base = d.join("savestates/snes/Game");
        let (rom, patches) = legacy_fixture(&roms, &roms, &legacy_base);
        let patched_base = crate::slots::apply_patch_key(legacy_base.clone(), &patches);
        let patched_srm = roms.join(format!("{}.srm", save_stem(&rom, &patches)));

        // No mark says the old files came from this patch: the sole beside-ROM patch is no proof.
        let none = migrate_legacy(&data, &rom, "snes9x", &patches, Some(&roms), Some((&legacy_base, &patched_base)), None);
        assert_eq!(none, MigrateOutcome::default());
        assert!(!patched_srm.exists(), "the original's long progress is not handed to the new hack");
        assert!(!crate::slots::auto_path(&patched_base).exists());

        // A mark from before patches were recorded, or one of another stack, proves nothing either.
        for (tag, patches_seen) in [("unknown", None), ("other stack", Some(0x1234_5679u64))] {
            let data = d.join(format!("data-{tag}"));
            std::fs::create_dir_all(&data).unwrap();
            let mut mark = crate::frozen::Mark::new_for_patches("pocket-core", "snes9x", &rom, &patches, None).unwrap();
            mark.patches = patches_seen;
            let out = migrate_legacy(&data, &rom, "snes9x", &patches, Some(&roms), Some((&legacy_base, &patched_base)), Some(&mark));
            assert_eq!(out, MigrateOutcome::default(), "{tag}");
            assert!(!patched_srm.exists(), "{tag}");
        }

        // The old files' own mark says Original: a recent-list mark claiming the patch does not overrule it.
        let data = d.join("data-sidecar");
        std::fs::create_dir_all(&data).unwrap();
        crate::frozen_phone::write_mark(&legacy_base, &crate::frozen::Mark::new_for_patches("pocket-core", "snes9x", &rom, &[], None).unwrap());
        let claims_patch = crate::frozen::Mark::new_for_patches("pocket-core", "snes9x", &rom, &patches, None).unwrap();
        let out = migrate_legacy(&data, &rom, "snes9x", &patches, Some(&roms), Some((&legacy_base, &patched_base)), Some(&claims_patch));
        assert_eq!(out, MigrateOutcome::default(), "the source's own mark decides");
        assert!(!patched_srm.exists());
        assert_eq!(std::fs::read(roms.join("Game.srm")).unwrap(), b"HACK_SRAM_V09", "the original save stays where it was");
    }

    #[test]
    fn states_of_another_core_stay_behind_but_the_battery_save_comes_along() {
        let d = scratch("migrate-other-core");
        let data = d.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let roms = d.join("roms/snes");
        let legacy_base = d.join("savestates/snes/Game");
        let (rom, patches) = legacy_fixture(&roms, &roms, &legacy_base);
        let patched_base = crate::slots::apply_patch_key(legacy_base.clone(), &patches);
        let mark = crate::frozen::Mark::new_for_patches("pocket-core", "bsnes", &rom, &patches, None).unwrap();

        let out = migrate_legacy(&data, &rom, "snes9x", &patches, Some(&roms), Some((&legacy_base, &patched_base)), Some(&mark));
        assert_eq!(out.saves_copied, 1, "SRAM of this ROM and patch is the hack's, whatever core wrote it");
        assert_eq!(out.states_copied, 0, "bsnes's moment is no snes9x moment");
        assert!(!crate::slots::auto_path(&patched_base).exists());

        // The core that made them still gets them at its own first start.
        let own = migrate_legacy(&data, &rom, "bsnes", &patches, Some(&roms), Some((&legacy_base, &patched_base)), Some(&mark));
        assert!(own.states_copied >= 1, "another core's look never closes this core's migration");
        assert_eq!(crate::state_file::read(&crate::slots::auto_path(&patched_base)).unwrap(), b"HACK_AUTO_V09");
    }

    /// A hack's old Continue with its picture and the note about its battery save, and the start that moves them with the card
    /// refusing the picture.
    struct CutOff {
        _dir: crate::testutil::TestDir,
        data: PathBuf,
        rom: PathBuf,
        patches: Vec<PathBuf>,
        mark: crate::frozen::Mark,
        old: PathBuf,
        new: PathBuf,
    }

    impl CutOff {
        /// `sidecar`: the mark lies beside the states. Else only the caller knows it, from its list of recent games.
        fn new(sidecar: bool) -> CutOff {
            let d = scratch("migrate-cut-off");
            let (data, roms, old) = (d.join("data"), d.join("roms/snes"), d.join("savestates/snes/Game"));
            std::fs::create_dir_all(&data).unwrap();
            let (rom, patches) = legacy_fixture(&roms, &roms, &old);
            let auto = crate::slots::auto_path(&old);
            std::fs::write(crate::slots::preview_path(&auto), b"HACK_PNG").unwrap();
            crate::slots::battery_unsaved(&auto, true);
            let mark = crate::frozen::Mark::new_for_patches(crate::frozen_phone::EMULATOR, "snes9x", &rom, &patches, None).unwrap();
            if sidecar {
                crate::frozen_phone::write_mark(&old, &mark);
            }
            let new = crate::slots::apply_patch_key(old.clone(), &patches);
            let c = CutOff { _dir: d, data, rom, patches, mark, old, new };
            let picture = crate::slots::preview_path(&crate::slots::auto_path(&c.new));
            let refuses = move |step: &'static str, path: &Path| (step == "rename" && path == picture).then_some(libc::EIO);
            crate::fsutil::owned::steps::record(refuses, || c.start((!sidecar).then_some(&c.mark)));
            assert_eq!(c.at(&c.new), (Some(b"HACK_AUTO_V09".to_vec()), None, false), "the Continue moved, its picture couldn't");
            assert_eq!((c.at(&c.old).1.as_deref(), c.at(&c.old).2), (Some(&b"HACK_PNG"[..]), true));
            c
        }

        fn start(&self, recent: Option<&crate::frozen::Mark>) -> MigrateOutcome {
            migrate_legacy(&self.data, &self.rom, "snes9x", &self.patches, None, Some((&self.old, &self.new)), recent)
        }

        /// The Continue, its picture and whether it has the note.
        fn at(&self, base: &Path) -> (Option<Vec<u8>>, Option<Vec<u8>>, bool) {
            let auto = crate::slots::auto_path(base);
            (crate::state_file::read(&auto).ok(), std::fs::read(crate::slots::preview_path(&auto)).ok(), with_suffix(&auto, ".battery-unsaved").exists())
        }

        fn whole(&self) -> (Option<Vec<u8>>, Option<Vec<u8>>, bool) {
            (Some(b"HACK_AUTO_V09".to_vec()), Some(b"HACK_PNG".to_vec()), true)
        }

        fn is_settled(&self) -> bool {
            let map: BTreeMap<String, MigratedRecord> = crate::fsutil::read_json_or_backup(&self.data.join(MIGRATED_FILE)).unwrap_or_default();
            map.values().any(|r| r.states)
        }
    }

    /// The next start brings the picture and the note after the Continue, by the mark that still lies beside them, or, where
    /// nothing says any more whose they are, by what the first one wrote down.
    #[test]
    fn a_move_that_was_cut_off_is_ended_by_the_next_start() {
        for sidecar in [true, false] {
            let c = CutOff::new(sidecar);
            assert!(!c.is_settled(), "sidecar {sidecar}: something is left, and nobody comes back for it");
            assert_eq!(crate::frozen_phone::read_mark(&c.new), Some(c.mark.clone()), "the hack goes on from its Continue meanwhile");
            let marked = crate::frozen_phone::read_mark(&c.old).is_some();
            // No recent game tells of it any more.
            c.start(None);
            assert_eq!(c.at(&c.new), c.whole(), "sidecar {sidecar}: the picture and the note stay behind");
            assert_eq!(marked, sidecar, "the mark went ahead of what it speaks of");
            assert_eq!(c.at(&c.old), (None, None, false), "sidecar {sidecar}");
            assert!(c.is_settled() && crate::frozen_phone::read_mark(&c.old).is_none(), "sidecar {sidecar}");
            let left: Vec<String> = std::fs::read_dir(c.old.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n.ends_with(".move")).collect();
            assert!(left.is_empty(), "{left:?}");
        }
    }

    /// The Original was played in between, and the mark is its own now. What the first start wrote down is ended for the hack's
    /// files alone.
    #[test]
    fn a_cut_off_move_takes_nothing_that_came_since() {
        for sidecar in [true, false] {
            for picture in [true, false] {
                let c = CutOff::new(sidecar);
                let auto = crate::slots::auto_path(&c.old);
                crate::state_file::lay_out(&auto, b"ORIGINAL").unwrap();
                if picture {
                    std::fs::write(crate::slots::preview_path(&auto), b"ORIGINAL_PNG").unwrap();
                }
                let original = crate::frozen::Mark::new_for_patches(crate::frozen_phone::EMULATOR, "snes9x", &c.rom, &[], None).unwrap();
                crate::frozen_phone::write_mark(&c.old, &original);
                c.start(Some(&original));
                let what = format!("sidecar {sidecar}, picture {picture}");
                let (_, png, note) = c.whole();
                assert_eq!(c.at(&c.new), (Some(b"HACK_AUTO_V09".to_vec()), png.filter(|_| !picture), note), "{what}");
                assert_eq!(c.at(&c.old), (Some(b"ORIGINAL".to_vec()), picture.then(|| b"ORIGINAL_PNG".to_vec()), false), "{what}");
                assert_eq!(crate::frozen_phone::read_mark(&c.old), Some(original), "{what}");
                assert!(c.is_settled(), "{what}");
            }
        }
    }

    /// The hack was played in between and has another Continue by now. What is left of the old one belongs to neither: it gets
    /// neither the picture nor the note.
    #[test]
    fn a_cut_off_move_gives_a_new_continue_no_old_picture() {
        let c = CutOff::new(false);
        crate::state_file::lay_out(&crate::slots::auto_path(&c.new), b"HACK_PLAYED_ON").unwrap();
        c.start(None);
        assert_eq!(c.at(&c.new), (Some(b"HACK_PLAYED_ON".to_vec()), None, false));
        assert_eq!(c.at(&c.old).1.as_deref(), Some(&b"HACK_PNG"[..]), "it is still there");
    }

    // ---- Whose the old files are ----

    thread_local! {
        /// How many steps on the card go well before one is refused.
        static STEPS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
        /// Whether that is the only one, and the card takes the rest.
        static ONCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// Before and after each step of a move and of its record: the card refuses the one a test names.
    pub(super) fn step(_at: &Path) -> std::io::Result<()> {
        match STEPS.get() {
            Some(0) => {
                if ONCE.get() {
                    STEPS.set(None);
                }
                Err(std::io::Error::from_raw_os_error(libc::EIO))
            }
            Some(n) => {
                STEPS.set(Some(n - 1));
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// Everything 0.9 can leave for one game, all in the shared places: the same picture whoever made it.
    struct OldCard {
        _dir: crate::testutil::TestDir,
        data: PathBuf,
        roms: PathBuf,
        rom: PathBuf,
        stack: Vec<PathBuf>,
        states: PathBuf,
    }

    const OLD_STATES: [&str; 11] = [
        ".pstate", ".pstate.png", ".pstate3", ".pstate3.png", ".pstate.undo", ".pstate.undo.png", ".pstate.undo.alt",
        ".pstate.earlier1", ".pstate.earlier1.png", ".pstate.started1", ".pstate.auto.z.png",
    ];

    impl OldCard {
        fn new(name: &str) -> OldCard {
            let d = scratch(name);
            let (data, roms, states) = (d.join("data"), d.join("roms/snes"), d.join("savestates/snes/Game"));
            std::fs::create_dir_all(&data).unwrap();
            let (rom, stack) = legacy_fixture(&roms, &roms, &states);
            std::fs::write(roms.join("Game.rtc"), b"OLD.rtc").unwrap();
            for end in OLD_STATES {
                std::fs::write(with_suffix(&states, end), format!("OLD{end}")).unwrap();
            }
            crate::frozen_phone::write_mark(&states, &crate::frozen::Mark::new_for_patches(crate::frozen_phone::EMULATOR, "snes9x", &rom, &stack, None).unwrap());
            OldCard { _dir: d, data, roms, rom, stack, states }
        }

        fn shared(&self) -> Shared<'_> {
            Shared { data: &self.data, rom: &self.rom, core: "snes9x", stack: &self.stack, saves: &self.roms, states: &self.states }
        }

        /// The same places with the patch taken off the card.
        fn without_patch(&self) -> Shared<'_> {
            Shared { stack: &[], ..self.shared() }
        }

        /// Every file beside the game and in its states' folder, by name. Not the places' own bookkeeping.
        fn files(&self) -> BTreeMap<String, Vec<u8>> {
            [self.roms.as_path(), self.states.parent().unwrap()]
                .iter()
                .flat_map(|d| std::fs::read_dir(d).unwrap().flatten())
                .filter(|e| e.path().is_file() && !crate::moments::outside::stays_here(&e.file_name()))
                .map(|e| (e.file_name().into_string().unwrap(), std::fs::read(e.path()).unwrap()))
                .collect()
        }

        fn key(&self) -> String {
            patch_key(&self.stack).unwrap()
        }
    }

    const EDITION: Answers = Answers { saves: Some(Owner::Edition), states: Some(Owner::Edition), about: None };
    const ORIGINAL: Answers = Answers { saves: Some(Owner::Original), states: Some(Owner::Original), about: None };

    /// Neither the mark beside the states nor the recent list says whose the other files are. Nothing moves and nothing is
    /// written down until the player has said it, however often the game is looked at or started.
    #[test]
    fn nobody_takes_the_old_files_before_the_player_says_whose_they_are() {
        let c = OldCard::new("old-files-ask");
        let mark = crate::frozen_phone::read_mark(&c.states);
        let before = c.files();
        let ask = Ownership::Unclear(vec![Group::Saves, Group::States]);
        for sidecar in [true, false] {
            if !sidecar {
                std::fs::remove_file(crate::frozen_phone::mark_path(&c.states)).unwrap();
            }
            for recent in [mark.as_ref(), None] {
                assert_eq!(c.shared().look(), ask);
                assert_eq!(c.shared().settle(Answers::default(), recent, None), ask);
                // One group alone is no answer for the other, and moves nothing either.
                assert_eq!(c.shared().settle(Answers { saves: Some(Owner::Edition), ..Default::default() }, recent, None), Ownership::Unclear(vec![Group::States]));
            }
            let mut want = before.clone();
            if !sidecar {
                want.remove("Game.pstate.auto.z.mark");
            }
            assert_eq!(c.files(), want);
            assert!(!c.data.join(MIGRATED_FILE).exists(), "nothing is settled by asking");
        }
    }

    #[test]
    fn the_originals_files_stay_and_the_patchs_leave_completely() {
        // The original's: not one name or byte changes but the mark, which said another edition than the player.
        let c = OldCard::new("old-files-original");
        let mut before = c.files();
        assert_eq!(c.shared().settle(ORIGINAL, None, None), Ownership::Clear);
        let after = c.files();
        let mark = crate::frozen_phone::read_mark(&c.states).unwrap();
        assert!(mark.made_with(&c.rom, &[], Some("snes9x")), "its Continue goes on: {mark:?}");
        before.insert("Game.pstate.auto.z.mark".into(), after["Game.pstate.auto.z.mark"].clone());
        assert_eq!(after, before);
        assert_eq!(c.shared().look(), Ownership::Clear, "said once, for every later start");

        // The patch's: every one under its names, with the same bytes, and none left for the original.
        let c = OldCard::new("old-files-edition");
        let before = c.files();
        assert_eq!(c.shared().settle(EDITION, None, None), Ownership::Clear);
        let mut want: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for (name, bytes) in &before {
            let moved = !matches!(name.as_str(), "Game.sfc" | "Game.ips");
            want.insert(if moved { name.replacen("Game", &format!("Game.{}", c.key()), 1) } else { name.clone() }, bytes.clone());
        }
        assert_eq!(c.files(), want);

        // Mixed: the save is the original's and the states are the patch's.
        let c = OldCard::new("old-files-mixed");
        assert_eq!(c.shared().settle(Answers { states: Some(Owner::Edition), ..ORIGINAL }, None, None), Ownership::Clear);
        let files = c.files();
        assert_eq!((files["Game.srm"].as_slice(), files["Game.rtc"].as_slice()), (&b"HACK_SRAM_V09"[..], &b"OLD.rtc"[..]));
        assert!(files.keys().all(|n| !n.starts_with("Game.pstate")), "{:?}", files.keys());
    }

    /// The answer is about the patch that was asked about. When another one lies there by then, under the same name or another,
    /// it is asked again and nothing has moved; when none does, nothing is decided either. The same patch again is what was asked.
    #[test]
    fn an_answer_counts_only_for_the_patch_that_was_asked_about() {
        for (how, said) in [("changed", EDITION), ("changed", ORIGINAL), ("renamed", EDITION), ("gone", EDITION), ("gone", ORIGINAL)] {
            let mut c = OldCard::new("old-files-other-patch");
            let answers = Answers { about: Some(c.shared().asked()), ..said };
            let patch = c.stack[0].clone();
            let held = std::fs::read(&patch).unwrap();
            let other = b"PATCH\x00\x00\x01\x00\x01ZEOF";
            assert_ne!(held, other);
            match how {
                "changed" => std::fs::write(&patch, other).unwrap(),
                "renamed" => {
                    std::fs::remove_file(&patch).unwrap();
                    c.stack = vec![patch.with_extension("bps")];
                    std::fs::write(&c.stack[0], other).unwrap();
                }
                _ => {
                    std::fs::remove_file(&patch).unwrap();
                    c.stack.clear();
                }
            }
            let before = c.files();
            let want = if how == "gone" { Ownership::InProgress } else { Ownership::Unclear(vec![Group::Saves, Group::States]) };
            assert_eq!(c.shared().settle(answers, None, None), want, "{how}");
            assert_eq!(c.files(), before, "{how}");
            assert!(!c.data.join(MIGRATED_FILE).exists(), "{how}: nothing is written down");

            // The patch of the question is back.
            if how != "changed" {
                let _ = c.stack.first().map(std::fs::remove_file);
            }
            std::fs::write(&patch, &held).unwrap();
            c.stack = vec![patch];
            assert_eq!(c.shared().settle(answers, None, None), Ownership::Clear, "{how}");
            assert_eq!(c.files().contains_key("Game.srm"), said == ORIGINAL, "{how}");
        }
    }

    /// The card refuses one step after the other, that one alone or everything from there on. After each of them: no player may start on what is there, nothing is lost, and
    /// the next start ends it from the record alone, with the patch and the recent list gone. What the original wrote meanwhile
    /// never gets under the patch's names.
    #[test]
    fn a_move_cut_off_at_any_step_is_ended_from_its_record() {
        for once in [false, true] {
            ONCE.set(once);
            cut_off_at_every_step();
        }
        // The same for an answer that moves nothing: not written down is not said.
        let c = OldCard::new("old-files-refused");
        STEPS.set(Some(0));
        assert!(matches!(c.shared().settle(ORIGINAL, None, None), Ownership::Failed(_)));
        assert_eq!(c.shared().look(), Ownership::Unclear(vec![Group::Saves, Group::States]));
    }

    fn cut_off_at_every_step() {
        let mut cut = 0;
        loop {
            let c = OldCard::new("old-files-cut");
            let before = c.files();
            STEPS.set(Some(cut));
            let first = c.shared().settle(EDITION, None, None);
            STEPS.set(None);
            if first == Ownership::Clear {
                assert!(cut > 2 * (OLD_STATES.len() + 2), "every file and the record are steps: {cut}");
                break;
            }
            assert!(matches!(first, Ownership::Failed(_)), "cut {cut}: {first:?}");
            let look = c.shared().look();
            if look == Ownership::Clear {
                assert!(["Game.srm", "Game.rtc", "Game.pstate"].iter().all(|old| !c.files().keys().any(|n| n.starts_with(old))), "cut {cut}: started on half of it");
            } else if look != Ownership::InProgress {
                assert_eq!((look, c.files()), (Ownership::Unclear(vec![Group::Saves, Group::States]), before), "cut {cut}: nothing was written down, nothing moved");
                cut += 1;
                continue;
            }
            let mut fresh = Vec::new();
            for (dir, end) in [(&c.roms, ".srm"), (&c.roms, ".rtc"), (&c.states.parent().unwrap().to_path_buf(), ".pstate3")] {
                let at = dir.join(format!("Game{end}"));
                if !at.exists() {
                    std::fs::write(&at, format!("NEW{end}")).unwrap();
                    fresh.push((format!("Game{end}"), format!("NEW{end}").into_bytes()));
                }
            }
            let second = c.without_patch().settle(Answers::default(), None, None);
            assert_eq!(second, Ownership::Clear, "cut {cut}");
            let files = c.files();
            for (name, bytes) in &fresh {
                assert_eq!(files.get(name), Some(bytes), "cut {cut}: {name} is the original's own");
            }
            assert!(files.iter().all(|(n, b)| !b.starts_with(b"NEW") || !n.contains(".patch-")), "cut {cut}: {:?}", files.keys());
            for (name, bytes) in &before {
                assert!(files.values().any(|b| b == bytes), "cut {cut}: {name} is lost");
            }
            assert_eq!(c.shared().look(), Ownership::Clear, "cut {cut}: nothing is left to do");
            cut += 1;
        }
    }

    /// An older version proved the patch by a mark and then got stuck with the clock. What the original wrote since is not the
    /// patch's, whatever that note says.
    #[test]
    fn an_older_versions_proof_moves_nothing_that_came_since() {
        let c = OldCard::new("old-files-proven");
        let game = format!("{}:{}", c.key(), choice_key(&c.rom));
        let proven = MigratedRecord { proven: true, ..Default::default() };
        crate::fsutil::write_json(&c.data.join(MIGRATED_FILE), &Records::from([(game, proven)])).unwrap();
        std::fs::rename(c.roms.join("Game.srm"), c.roms.join(format!("Game.{}.srm", c.key()))).unwrap();
        std::fs::write(c.roms.join("Game.srm"), b"ORIGINALS OWN").unwrap();
        assert_eq!(c.shared().settle(Answers::default(), None, None), Ownership::Unclear(vec![Group::Saves, Group::States]));
        assert_eq!(c.shared().settle(ORIGINAL, None, None), Ownership::Clear);
        assert_eq!(std::fs::read(c.roms.join("Game.srm")).unwrap(), b"ORIGINALS OWN");
        assert!(!c.files().keys().any(|n| n.contains(".older")), "{:?}", c.files().keys());
        // A place it was done with is never opened again.
        let c = OldCard::new("old-files-done");
        let mark = crate::frozen_phone::read_mark(&c.states);
        let to = crate::slots::apply_patch_key(c.states.clone(), &c.stack);
        migrate_legacy(&c.data, &c.rom, "snes9x", &c.stack, Some(&c.roms), Some((&c.states, &to)), mark.as_ref());
        std::fs::write(c.roms.join("Game.srm"), b"ORIGINALS OWN").unwrap();
        assert_eq!(c.shared().look(), Ownership::Clear);
    }

    /// The patch has a clock of its own, and sixteen set aside beside it: the old one still finds a name, and replaces none.
    #[test]
    fn a_taken_place_is_never_replaced() {
        let c = OldCard::new("old-files-taken");
        let clock = c.roms.join(format!("Game.{}.rtc", c.key()));
        std::fs::write(&clock, b"0").unwrap();
        for n in 1..=16 {
            let end = if n == 1 { ".older".into() } else { format!(".older{n}") };
            std::fs::write(with_suffix(&clock, &end), n.to_string()).unwrap();
        }
        assert_eq!(c.shared().settle(EDITION, None, None), Ownership::Clear);
        assert_eq!(std::fs::read(&clock).unwrap(), b"0");
        assert_eq!(std::fs::read(with_suffix(&clock, ".older16")).unwrap(), b"16");
        assert_eq!(std::fs::read(with_suffix(&clock, ".older17")).unwrap(), b"OLD.rtc");
    }

    /// The Continue changed between the answer and the first step (a backup put another one there): the answer was about the
    /// other one, so the question comes again, and nothing of the new one has moved.
    #[test]
    fn an_answer_holds_only_for_the_continue_it_was_given_for() {
        let c = OldCard::new("old-files-continue");
        STEPS.set(Some(5));
        let first = c.shared().settle(EDITION, None, None);
        STEPS.set(None);
        assert!(matches!(first, Ownership::Failed(_)), "{first:?}");
        let auto = crate::slots::auto_path(&c.states);
        if !c.files().keys().any(|n| n.contains(".patch-") && n.contains(".pstate")) {
            crate::state_file::lay_out(&auto, b"ANOTHER").unwrap();
            assert_eq!(c.shared().settle(Answers::default(), None, None), Ownership::Unclear(vec![Group::States]));
            assert_eq!(crate::state_file::read(&auto).unwrap(), b"ANOTHER");
        } else {
            panic!("the test cut too late: {:?}", c.files().keys());
        }
    }

    #[test]
    fn a_record_that_cant_be_read_lets_nothing_start() {
        let c = OldCard::new("old-files-record");
        let file = c.data.join(MIGRATED_FILE);
        // The card gives no answer.
        std::fs::create_dir(&file).unwrap();
        assert!(matches!(c.shared().look(), Ownership::Failed(_)), "{:?}", c.shared().look());
        assert!(matches!(c.shared().settle(EDITION, None, None), Ownership::Failed(_)));
        assert!(c.files().contains_key("Game.srm"));
        std::fs::remove_dir(&file).unwrap();
        // It is damaged for good, and an edition has files of its own: asked again, also with the patch gone.
        std::fs::write(&file, b"{ broken").unwrap();
        std::fs::write(crate::fsutil::backup_path(&file), b"{ broken").unwrap();
        assert_eq!(c.shared().look(), Ownership::Unclear(vec![Group::Saves, Group::States]));
        assert_eq!(c.without_patch().look(), Ownership::Clear, "no patch ever wrote here");
        std::fs::write(c.roms.join("Game.patch-0123abcd.srm"), b"A").unwrap();
        assert_eq!(c.without_patch().look(), Ownership::Unclear(vec![Group::Saves]));
        assert_eq!(c.shared().settle(ORIGINAL, None, None), Ownership::Clear, "and an answer is kept from then on");
        assert_eq!(c.shared().look(), Ownership::Clear);
    }

    /// A game that never had a patch beside it: nothing is asked, now or when it gets its first one.
    #[test]
    fn a_game_without_a_patch_is_never_asked_about() {
        let c = OldCard::new("old-files-plain");
        let before = c.files();
        assert_eq!(c.without_patch().look(), Ownership::Clear);
        assert_eq!(c.without_patch().settle(Answers::default(), None, None), Ownership::Clear);
        assert_eq!(c.files(), before);
        assert_eq!(c.shared().look(), Ownership::Clear, "it was played without one, so the files are its own");
    }

    /// While a game plays from these places nobody sorts them.
    #[test]
    fn a_running_game_keeps_its_places() {
        let c = OldCard::new("old-files-busy");
        let before = c.files();
        let playing = crate::moments::outside::lock(&c.data, &c.states).unwrap().unwrap();
        assert_eq!(c.shared().settle(EDITION, None, None), Ownership::InProgress);
        assert_eq!(c.files(), before);
        assert_eq!(c.shared().settle(EDITION, None, Some(&playing)), Ownership::Clear, "its own player may");
    }

    /// Several processes settle games of one card at the same time. The record is one file, and it has all of them.
    #[test]
    fn two_processes_keep_each_others_answers() {
        const CHILD: &str = "POCKETUI_TEST_OLD_FILES";
        const GAMES: usize = 12;
        let game = |root: &Path, who: &str, n: usize| {
            let roms = root.join(format!("roms/{who}{n}"));
            let states = root.join(format!("savestates/{who}{n}/Game"));
            (roms, states)
        };
        if let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) {
            let who = std::env::var("POCKETUI_TEST_OLD_FILES_WHO").unwrap();
            for n in 0..GAMES {
                let (roms, states) = game(&root, &who, n);
                let (rom, stack) = legacy_fixture(&roms, &roms, &states);
                let s = Shared { data: &root.join("data"), rom: &rom, core: "snes9x", stack: &stack, saves: &roms, states: &states };
                assert_eq!(s.settle(EDITION, None, None), Ownership::Clear, "{who}{n}");
            }
            return;
        }
        let d = scratch("old-files-processes");
        std::fs::create_dir_all(d.join("data")).unwrap();
        let children: Vec<_> = ["a", "b", "c"]
            .map(|who| {
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["softpatch::tests::two_processes_keep_each_others_answers", "--exact"])
                    .env(CHILD, d.as_ref() as &Path)
                    .env("POCKETUI_TEST_OLD_FILES_WHO", who)
                    .stdout(std::process::Stdio::null())
                    .spawn()
                    .unwrap()
            })
            .into();
        for mut child in children {
            assert!(child.wait().unwrap().success());
        }
        let (map, damaged) = records(&d.join("data")).unwrap();
        assert!(!damaged);
        assert_eq!(map.values().filter(|r| r.done).count(), 3 * GAMES * 2, "saves and states of every game");
    }

    // ---- One start, one edition ----

    /// Between the choice and the core another patch gets the same name, size and time. The game plays with what was chosen, and
    /// its files keep that edition's name; a player that is told of the first and finds the second starts nothing.
    #[test]
    fn a_patch_swapped_after_the_choice_is_never_mixed_into_the_game() {
        let d = scratch("edition-swapped");
        let data = d.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let rom = d.join("Game.sfc");
        std::fs::write(&rom, b"ROM_ROM_ROM_ROM_").unwrap();
        let (one, two) = (d.join("Game.ips"), d.join("Game.ips1"));
        let write = |a: &[u8], b: &[u8]| {
            for (at, off, with) in [(&one, 0, a), (&two, 2, b)] {
                std::fs::write(at, ips_of(&[ips_record(off, with)], None)).unwrap();
                let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
                std::fs::File::options().write(true).open(at).unwrap().set_modified(when).unwrap();
            }
        };
        write(b"AAAA", b"aa");
        let first = Edition::chosen(&data, &rom).unwrap();
        assert_eq!(first.files, [one.clone(), two.clone()], "in their order");
        let (key, mark) = (patch_key(&first.files).unwrap(), crate::frozen::patch_stack_of(&first.files));
        first.hold(true);
        // Later than the file system's clock ticks.
        std::thread::sleep(std::time::Duration::from_millis(30));
        write(b"BBBB", b"bb");

        assert_eq!(active_patches(&data, &rom), first.files);
        assert_eq!(patch_key(&first.files).unwrap(), key, "its saves keep their name");
        assert_eq!(crate::frozen::patch_stack_of(&first.files), mark);
        let played = for_core(&rom, &first.files, &["sfc"], false, &d).unwrap();
        assert_eq!(&played.data[..5], b"AAaaR", "and the core gets the chosen bytes");
        let [choice, proof] = first.env().map(|(_, v)| Some(v));
        assert_eq!(Edition::as_told(&data, &rom, choice.clone(), proof.clone()).unwrap_err(), NoEdition::Changed("Game.ips".into()));
        release(&rom);

        // The next start is one with the other patch, all of it.
        assert_ne!(patch_key(&first.files).unwrap(), key);
        assert_eq!(&for_core(&rom, &first.files, &["sfc"], false, &d).unwrap().data[..4], b"BBbb");
        write(b"AAAA", b"aa");
        assert_eq!(Edition::as_told(&data, &rom, choice, proof).unwrap().proof(), first.proof());
    }

    /// The chosen patch was deleted or can't be read. Neither the original nor another patch plays instead.
    #[test]
    fn nothing_moves_up_for_a_patch_that_isnt_there() {
        let d = scratch("edition-gone");
        let data = d.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let rom = d.join("Game.sfc");
        std::fs::write(&rom, b"ROM").unwrap();
        for name in ["Game.ips", "Game.bps"] {
            std::fs::write(d.join(name), ips_of(&[ips_record(0, name.as_bytes())], None)).unwrap();
        }
        assert!(set_selected_choice(&data, &rom, Some("Game.bps")));
        std::fs::remove_file(d.join("Game.bps")).unwrap();
        let gone_now = Edition::chosen(&data, &rom).unwrap_err();
        assert_eq!(gone_now, NoEdition::Gone("Game.bps".into()));
        assert!(is_refusal(&gone_now.words()), "RetroArch would play the original: {}", gone_now.words());
        // Whoever only shows it finds an edition with nothing in it, not another one's saves.
        let shown = active_patches(&data, &rom);
        let stem = save_stem(&rom, &shown);
        assert!(stem != save_stem(&rom, &[]) && stem != save_stem(&rom, &[d.join("Game.ips")]), "{stem}");
        assert!(for_core(&rom, &shown, &["sfc"], false, &d).unwrap_err().contains("Game.bps"));
        // Neither file with the choices can be read.
        std::fs::write(data.join(CHOICES_FILE), b"{ broken").unwrap();
        std::fs::remove_file(crate::fsutil::backup_path(&data.join(CHOICES_FILE))).ok();
        let unread = Edition::chosen(&data, &rom).unwrap_err();
        assert_eq!(unread, NoEdition::Choice);
        assert!(is_refusal(&unread.words()));
    }
}
