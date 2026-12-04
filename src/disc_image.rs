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

    /// A raw image whose size is the disc's own (`.iso`, `.bin`, `.img`, `.gcm`), not a container's: the size a
    /// ScreenScraper look-up by name and size may send.
    pub fn raw(&self) -> bool {
        matches!(self.ext().as_str(), "iso" | "bin" | "img" | "gcm")
    }
}

fn ext_of(p: &Path) -> String {
    p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default()
}

/// The text of a sheet, None when it is too big to be one.
fn sheet(rom: &Path, stop: &impl Fn() -> bool) -> Option<String> {
    let f = crate::background_io::open_until(rom, stop).ok()?;
    if f.metadata().ok()?.len() > SHEET_MAX_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    f.take(SHEET_MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn beside(sheet: &Path, name: &str) -> PathBuf {
    sheet.parent().unwrap_or(Path::new(".")).join(name.replace('\\', "/"))
}

/// The data a game file holds: the file itself, or what its sheets lead to. `track3`: a Dreamcast, whose header is on
/// the high-density area's first track.
pub fn source_of(rom: &Path, track3: bool, stop: &impl Fn() -> bool) -> Option<Source> {
    source_at(rom, track3, 0, stop)
}

fn source_at(rom: &Path, track3: bool, depth: u8, stop: &impl Fn() -> bool) -> Option<Source> {
    match ext_of(rom).as_str() {
        "m3u" if depth < SHEETS_MAX => {
            let text = sheet(rom, stop)?;
            let first = crate::library::sheet_references("m3u", &text).into_iter().next()?;
            source_at(&beside(rom, &first), track3, depth + 1, stop)
        }
        "cue" if depth < SHEETS_MAX => {
            let (file, start) = cue_data_track(&sheet(rom, stop)?)?;
            Some(Source { path: beside(rom, &file), start })
        }
        "gdi" if depth < SHEETS_MAX => {
            let (file, _) = gdi_data_track(&sheet(rom, stop)?, track3)?;
            Some(Source { path: beside(rom, &file), start: 0 })
        }
        "m3u" | "cue" | "gdi" => None,
        _ => Some(Source { path: rom.to_path_buf(), start: 0 }),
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

/// Opens what `source` holds. `Ok(None)`: a format this reader doesn't open, or not a disc of that kind (the game goes
/// by its name); an error: a file that couldn't be read now (tried again later).
pub fn open<'a, F: Fn() -> bool + 'a>(source: &Source, track3: bool, stop: F) -> io::Result<Option<Opened<'a>>> {
    let mut f = crate::background_io::open_until(&source.path, stop)?;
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
        "iso" | "bin" | "img" | "gcm" => {
            if source.start == 0 {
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
}
