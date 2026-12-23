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

fn shared_choices(data_dir: &Path) -> std::sync::Arc<BTreeMap<String, String>> {
    let file = data_dir.join(CHOICES_FILE);
    let sig = (file_sig(&file), file_sig(&crate::fsutil::backup_path(&file)));
    let mut cache = CHOICES_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((seen, at, map)) = cache.as_ref().and_then(|c| c.get(data_dir)) {
        // Even a same-tick in-place edit on a coarse card eventually refreshes the display.
        if *seen == sig && at.elapsed() < std::time::Duration::from_secs(2) {
            return map.clone();
        }
    }
    let map: std::sync::Arc<BTreeMap<String, String>> = std::sync::Arc::new(crate::fsutil::read_json_or_backup(&file).unwrap_or_default());
    note_choices_parsed();
    cache.get_or_insert_with(Default::default).insert(data_dir.to_path_buf(), (sig, std::time::Instant::now(), map.clone()));
    map
}

/// Drops the kept copy of `<data>/softpatches.json` after this process wrote it or restored it.
pub fn invalidate_cache(data_dir: &Path) {
    forget_choices(data_dir);
}

/// Drops the kept copy of `<data>/softpatches.json` after this process wrote it.
fn forget_choices(data_dir: &Path) {
    if let Some(c) = CHOICES_CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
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
/// `Some(id)` = that entry if still present, falling back to auto).
pub fn resolve_entry(rom: &Path, choice: Option<&str>) -> Option<PatchEntry> {
    let all = find_all(rom);
    if all.is_empty() {
        return None;
    }
    match choice {
        Some(CHOICE_NONE) => None,
        Some(id) if !id.is_empty() => all.iter().find(|e| e.id == id).cloned().or_else(|| all.into_iter().next()),
        _ => all.into_iter().next(),
    }
}

/// Active [`PatchEntry`] for `rom` according to `<data>/softpatches.json`.
pub fn active_entry(data_dir: &Path, rom: &Path) -> Option<PatchEntry> {
    let choice = selected_choice(data_dir, rom);
    resolve_entry(rom, choice.as_deref())
}

/// Active patch files for `rom` according to `<data>/softpatches.json`.
pub fn active_patches(data_dir: &Path, rom: &Path) -> Vec<PathBuf> {
    resolve_entry(rom, launch_choice(data_dir, rom).as_deref()).map(|e| e.files).unwrap_or_default()
}

/// Active patch files for a `pocket-core` launch: honours [`ENV_CHOICE`] when set by `pocket-ui`, else falls back to
/// `<data>/softpatches.json`.
pub fn active_patches_for_launch(data_dir: &Path, rom: &Path) -> Vec<PathBuf> {
    if let Ok(env_choice) = std::env::var(ENV_CHOICE) {
        let choice = if env_choice.is_empty() { None } else { Some(env_choice.as_str()) };
        return resolve_entry(rom, choice).map(|e| e.files).unwrap_or_default();
    }
    active_patches(data_dir, rom)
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

/// What a patch file holds, as a SHA-256 of its bytes; remembered per file (device, inode, size and time) so a card,
/// a list or a start reads each patch once.
fn content_id(patch: &Path) -> Option<[u8; 32]> {
    use sha2::Digest;
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;
    type Seen = std::collections::HashMap<PathBuf, ((u64, u64, u64, i64, i64), [u8; 32])>;
    static SEEN: std::sync::Mutex<Option<Seen>> = std::sync::Mutex::new(None);
    let meta = std::fs::metadata(patch).ok().filter(|m| m.is_file() && m.len() <= MAX_PATCH)?;
    let stamp = (meta.dev(), meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec());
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
    match crate::fsutil::rename_no_replace(src, dst) {
        Ok(()) => {
            synced(dst);
            return Copied::Done;
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Copied::Failed,
    }
    for n in 1..=16 {
        let aside = with_suffix(dst, &if n == 1 { ".older".to_string() } else { format!(".older{n}") });
        match crate::fsutil::rename_no_replace(src, &aside) {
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
    let need_saves = saves_key.as_ref().is_some_and(|k| !map.get(k).is_some_and(|r| r.saves));
    let need_states = states_key.as_ref().is_some_and(|k| !map.get(k).is_some_and(|r| r.states));
    if !need_saves && !need_states {
        return out;
    }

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
            if legacy_base != patched_base && states_proven {
                let mut roots = vec![(crate::slots::auto_path(legacy_base), crate::slots::auto_path(patched_base))];
                if let (Some(old_src), Some(old_dst)) = (
                    crate::state_file::legacy_path(&crate::slots::auto_path(legacy_base)),
                    crate::state_file::legacy_path(&crate::slots::auto_path(patched_base)),
                ) {
                    roots.push((old_src, old_dst));
                }
                for (src_auto, dst_auto) in roots {
                    tally.pair(&src_auto, &dst_auto);
                    tally.pair(&crate::slots::taken_auto_path(&src_auto), &crate::slots::taken_auto_path(&dst_auto));
                    tally.pair(&crate::slots::retry_auto_path(&src_auto), &crate::slots::retry_auto_path(&dst_auto));
                    tally.pair(&crate::slots::prev_path(&src_auto), &crate::slots::prev_path(&dst_auto));
                    for extra in [".battery-unsaved", ".mark"] {
                        tally.add(take_over(&with_suffix(&src_auto, extra), &with_suffix(&dst_auto, extra)));
                    }
                }
                // Kept moments set aside when all 8 slots were full.
                let legacy_prefix = legacy_base.as_os_str().as_encoded_bytes();
                for kept_src in crate::frozen_phone::kept(legacy_base) {
                    let bytes = kept_src.as_os_str().as_encoded_bytes();
                    if let Some(tail) = bytes.strip_prefix(legacy_prefix) {
                        let mut dst_os = patched_base.as_os_str().to_os_string();
                        // SAFETY: `legacy_prefix` came from a valid OsStr prefix of `kept_src`.
                        let tail_os = unsafe { std::ffi::OsStr::from_encoded_bytes_unchecked(tail) };
                        dst_os.push(tail_os);
                        tally.pair(&kept_src, &PathBuf::from(dst_os));
                    }
                }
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
                if !tally.failed && crate::frozen_phone::read_mark(patched_base).is_none() {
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
    ADVICE.iter().any(|a| message.ends_with(a))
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
        let size = std::fs::metadata(p).map_err(|_| damaged())?.len();
        if size > MAX_PATCH {
            return Err(damaged());
        }
        let patch = std::fs::read(p).map_err(|_| damaged())?;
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
        crate::state_file::write(&legacy_auto, b"HACK_AUTO_V09").unwrap();
        std::fs::write(crate::slots::preview_path(&legacy_auto), b"AUTO_PNG").unwrap();
        crate::state_file::write(&legacy_slot1, b"HACK_SLOT1_V09").unwrap();
        crate::state_file::write(&legacy_earlier, b"HACK_EARLIER1").unwrap();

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
        assert!(outcome.states_copied >= 4, "auto, preview, slot 1 and earlier copied");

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
        crate::state_file::write(&crate::slots::auto_path(&legacy_base), b"ORIG_AUTO").unwrap();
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
        crate::state_file::write(&crate::slots::auto_path(legacy_base), b"HACK_AUTO_V09").unwrap();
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
}
