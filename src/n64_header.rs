//! Nintendo 64 64-byte ROM header parser and on-disk cache (`<data>/identify/headers.tsv`).
//!
//! Supports all three standard N64 ROM byte orders:
//! - `.z64` big-endian (`80 37 12 40`)
//! - `.v64` 16-bit byte-swapped (`37 80 40 12`)
//! - `.n64` 32-bit word-swapped little-endian (`40 12 37 80`)
//!
//! Reads only the first 64 bytes of loose ROM files, and streams only the first 64 decompressed bytes from `.zip`
//! archives (`archive::rom_head`) without unpacking the full ROM. `.7z` archives are skipped on the fast path
//! (callers with already-extracted bytes can pass them to [`N64Header::parse`] directly).

use std::collections::HashMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Exact size of the N64 ROM header in bytes.
pub const HEADER_LEN: usize = 64;

const MAGIC_Z64: [u8; 4] = [0x80, 0x37, 0x12, 0x40];
const MAGIC_V64: [u8; 4] = [0x37, 0x80, 0x40, 0x12];
const MAGIC_N64: [u8; 4] = [0x40, 0x12, 0x37, 0x80];

/// ROM extensions considered inside `.zip` archives for N64 games.
pub const N64_EXTS: &[&str] = &["z64", "v64", "n64"];

/// Detected N64 ROM byte ordering from header bytes `0x00..0x04`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ByteOrder {
    /// Native big-endian (`.z64`): `80 37 12 40`.
    Z64,
    /// 16-bit byte-swapped (`.v64`): `37 80 40 12`.
    V64,
    /// 32-bit little-endian (`.n64`): `40 12 37 80`.
    N64,
}

impl ByteOrder {
    pub fn as_str(self) -> &'static str {
        match self {
            ByteOrder::Z64 => "z64",
            ByteOrder::V64 => "v64",
            ByteOrder::N64 => "n64",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "z64" => Some(ByteOrder::Z64),
            "v64" => Some(ByteOrder::V64),
            "n64" => Some(ByteOrder::N64),
            _ => None,
        }
    }
}

/// Parsed fields of a 64-byte Nintendo 64 ROM header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct N64Header {
    pub byte_order: ByteOrder,
    /// Boot checksum CRC1 (big-endian u32 at `0x10..0x14`).
    pub crc1: u32,
    /// Boot checksum CRC2 (big-endian u32 at `0x14..0x18`).
    pub crc2: u32,
    /// Internal ROM title (`0x20..0x34`), trimmed and sanitized to single-line printable ASCII.
    pub internal_name: String,
    /// 4-byte cartridge code (`0x3B..0x3F`): category + 2-byte game id + country byte.
    pub game_code: [u8; 4],
    /// ROM revision byte (`0x3F`).
    pub rom_version: u8,
}

impl N64Header {
    /// Parses the first 64 bytes of an N64 ROM in `.z64`, `.v64`, or `.n64` byte order.
    /// Returns `None` when fewer than 64 bytes are supplied or the magic word is unrecognized.
    pub fn parse(raw: &[u8]) -> Option<Self> {
        if raw.len() < HEADER_LEN {
            return None;
        }
        let magic: [u8; 4] = raw[..4].try_into().ok()?;
        let mut buf = [0u8; HEADER_LEN];
        buf.copy_from_slice(&raw[..HEADER_LEN]);
        let byte_order = match magic {
            MAGIC_Z64 => ByteOrder::Z64,
            MAGIC_V64 => {
                for pair in buf.chunks_exact_mut(2) {
                    pair.swap(0, 1);
                }
                ByteOrder::V64
            }
            MAGIC_N64 => {
                for quad in buf.chunks_exact_mut(4) {
                    quad.reverse();
                }
                ByteOrder::N64
            }
            _ => return None,
        };
        let crc1 = u32::from_be_bytes(buf[0x10..0x14].try_into().ok()?);
        let crc2 = u32::from_be_bytes(buf[0x14..0x18].try_into().ok()?);
        let internal_name = clean_internal_name(&buf[0x20..0x34]);
        let game_code: [u8; 4] = buf[0x3B..0x3F].try_into().ok()?;
        let rom_version = buf[0x3F];
        Some(N64Header {
            byte_order,
            crc1,
            crc2,
            internal_name,
            game_code,
            rom_version,
        })
    }

    /// Formats CRC1 and CRC2 as `"XXXXXXXX-YYYYYYYY"` (uppercase hex).
    pub fn crc_pair(&self) -> String {
        format!("{:08X}-{:08X}", self.crc1, self.crc2)
    }

    /// Returns the 4-character ASCII cartridge code (e.g. `"NPFE"`) if all 4 bytes are ASCII alphanumeric.
    pub fn game_code_str(&self) -> Option<String> {
        self.game_code
            .iter()
            .all(u8::is_ascii_alphanumeric)
            .then(|| self.game_code.iter().map(|b| (*b as char).to_ascii_uppercase()).collect())
    }

    /// Returns the 3-character region-agnostic prefix of the cartridge code (e.g. `"NPF"`).
    pub fn game_code_base(&self) -> Option<String> {
        let full = self.game_code_str()?;
        full.get(..3).map(str::to_string)
    }

    /// Returns the 4th byte (country/region byte, e.g. `'E'`, `'P'`, `'J'`) when ASCII alphanumeric.
    pub fn country_code(&self) -> Option<char> {
        let c = self.game_code[3];
        c.is_ascii_alphanumeric().then(|| (c as char).to_ascii_uppercase())
    }
}

/// Sanitizes the 20-byte internal title field (`0x20..0x34`): stops at the first NUL byte, keeps printable ASCII,
/// and collapses outer whitespace so corrupt or homebrew bytes never inject control characters into caches.
fn clean_internal_name(raw: &[u8]) -> String {
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    let mut out = String::with_capacity(end);
    for &b in &raw[..end] {
        if (0x20..=0x7E).contains(&b) {
            out.push(b as char);
        }
    }
    out.trim().to_string()
}

/// Reads and parses the 64-byte N64 header from a loose ROM or `.zip` archive without unpacking the whole ROM.
/// Returns `None` for missing files, `.7z` archives, corrupt zips, or files without a valid N64 header.
pub fn read_rom(path: &Path) -> Option<N64Header> {
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if ext == "7z" || ext == "rar" {
        return None;
    }
    if ext == "zip" {
        let head = crate::archive::rom_head(path, N64_EXTS, HEADER_LEN)?;
        return N64Header::parse(&head);
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut head = [0u8; HEADER_LEN];
    file.read_exact(&mut head).ok()?;
    N64Header::parse(&head)
}

/// Cached entry for one ROM file in `<data>/identify/headers.tsv`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CachedHeader {
    size: u64,
    mtime: u64,
    header: Option<N64Header>,
}

/// On-disk cache of parsed N64 headers keyed by `(path, size, mtime_nanos)` in `<data>/identify/headers.tsv`.
#[derive(Default)]
pub struct HeaderCache {
    entries: HashMap<PathBuf, CachedHeader>,
}

fn cache_path(data_dir: &Path) -> PathBuf {
    data_dir.join("identify").join("headers.tsv")
}

fn stamp(path: &Path) -> io::Result<(u64, u64)> {
    let meta = std::fs::metadata(path)?;
    let mtime = meta.modified()?.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    Ok((meta.len(), mtime))
}

impl HeaderCache {
    /// Loads `<data>/identify/headers.tsv`, silently ignoring missing or malformed lines.
    pub fn load(data_dir: &Path) -> Self {
        let text = std::fs::read_to_string(cache_path(data_dir)).unwrap_or_default();
        let entries = text
            .lines()
            .filter_map(|line| {
                let parts: Vec<&str> = line.splitn(9, '\t').collect();
                let [size, mtime, order, crc1, crc2, code, ver, name, path] = parts[..] else { return None };
                let size = size.parse().ok()?;
                let mtime = mtime.parse().ok()?;
                let header = if order == "-" {
                    None
                } else {
                    let byte_order = ByteOrder::parse(order)?;
                    let crc1 = parse_hex_u32(crc1)?;
                    let crc2 = parse_hex_u32(crc2)?;
                    let code_bytes = decode_code_hex(code)?;
                    let rom_version = parse_hex_u8(ver)?;
                    let internal_name = if name == "-" { String::new() } else { clean_internal_name(name.as_bytes()) };
                    Some(N64Header {
                        byte_order,
                        crc1,
                        crc2,
                        internal_name,
                        game_code: code_bytes,
                        rom_version,
                    })
                };
                Some((PathBuf::from(path), CachedHeader { size, mtime, header }))
            })
            .collect();
        HeaderCache { entries }
    }

    /// Writes `<data>/identify/headers.tsv` atomically.
    pub fn save(&self, data_dir: &Path) -> io::Result<()> {
        let path = cache_path(data_dir);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut lines: Vec<String> = self
            .entries
            .iter()
            .filter_map(|(rom, c)| {
                let p = rom.to_str()?;
                if p.contains('\t') || p.contains('\n') || p.contains('\r') {
                    return None;
                }
                let line = match &c.header {
                    Some(h) => {
                        let name = if h.internal_name.is_empty() { "-" } else { h.internal_name.as_str() };
                        format!(
                            "{}\t{}\t{}\t{:08X}\t{:08X}\t{}\t{:02X}\t{}\t{}\n",
                            c.size,
                            c.mtime,
                            h.byte_order.as_str(),
                            h.crc1,
                            h.crc2,
                            encode_code_hex(h.game_code),
                            h.rom_version,
                            name,
                            p,
                        )
                    }
                    None => format!("{}\t{}\t-\t-\t-\t-\t-\t-\t{}\n", c.size, c.mtime, p),
                };
                Some(line)
            })
            .collect();
        lines.sort();
        crate::fsutil::write_atomic(&path, lines.concat().as_bytes())
    }

    /// Looks up a valid cached header for `rom` at its current `(size, mtime)`.
    /// Returns `None` on cache miss; `Some(None)` when the file was inspected and had no N64 header.
    pub fn get(&self, rom: &Path) -> Option<Option<&N64Header>> {
        let at = stamp(rom).ok()?;
        self.entries.get(rom).filter(|c| (c.size, c.mtime) == at).map(|c| c.header.as_ref())
    }

    /// Returns the cached header for `rom`, or reads and caches it on a miss.
    /// Returns `(header, dirty)` where `dirty` is true if the cache was updated.
    pub fn get_or_read(&mut self, rom: &Path) -> (Option<N64Header>, bool) {
        let Ok(at) = stamp(rom) else {
            return (read_rom(rom), false);
        };
        if let Some(cached) = self.entries.get(rom).filter(|c| (c.size, c.mtime) == at) {
            return (cached.header.clone(), false);
        }
        let header = read_rom(rom);
        self.entries.insert(rom.to_path_buf(), CachedHeader { size: at.0, mtime: at.1, header: header.clone() });
        (header, true)
    }
}

fn encode_code_hex(code: [u8; 4]) -> String {
    format!("{:02X}{:02X}{:02X}{:02X}", code[0], code[1], code[2], code[3])
}

fn parse_hex_u32(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(s, 16).ok()
}

fn parse_hex_u8(s: &str) -> Option<u8> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u8::from_str_radix(s, 16).ok()
}

fn decode_code_hex(s: &str) -> Option<[u8; 4]> {
    if s.len() != 8 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 4];
    for (i, slot) in out.iter_mut().enumerate() {
        let pair = s.get(i * 2..i * 2 + 2)?;
        *slot = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(out)
}

/// Reads an N64 header using `<data>/identify/headers.tsv` when `data_dir` is writable, saving new hits.
pub fn read_cached(data_dir: &Path, rom: &Path) -> Option<N64Header> {
    let mut cache = HeaderCache::load(data_dir);
    let (header, dirty) = cache.get_or_read(rom);
    if dirty {
        let _ = cache.save(data_dir);
    }
    header
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a valid big-endian `.z64` 64-byte header for tests.
    pub(crate) fn make_z64_header(crc1: u32, crc2: u32, name: &str, code: [u8; 4], version: u8) -> [u8; HEADER_LEN] {
        let mut h = [0u8; HEADER_LEN];
        h[0..4].copy_from_slice(&MAGIC_Z64);
        h[0x10..0x14].copy_from_slice(&crc1.to_be_bytes());
        h[0x14..0x18].copy_from_slice(&crc2.to_be_bytes());
        let title = name.as_bytes();
        let n = title.len().min(20);
        h[0x20..0x20 + n].copy_from_slice(&title[..n]);
        for b in &mut h[0x20 + n..0x34] {
            *b = b' ';
        }
        h[0x3B..0x3F].copy_from_slice(&code);
        h[0x3F] = version;
        h
    }

    fn to_v64(z64: &[u8]) -> Vec<u8> {
        let mut out = z64.to_vec();
        for pair in out.chunks_exact_mut(2) {
            pair.swap(0, 1);
        }
        out
    }

    fn to_n64(z64: &[u8]) -> Vec<u8> {
        let mut out = z64.to_vec();
        for quad in out.chunks_exact_mut(4) {
            quad.reverse();
        }
        out
    }

    /// Minimal single-entry zip builder (method 0 = stored, method 8 = deflated) for streaming head tests.
    fn make_zip(name: &str, data: &[u8], deflate: bool) -> Vec<u8> {
        let (method, payload) = if deflate {
            (8u16, miniz_oxide::deflate::compress_to_vec(data, 6))
        } else {
            (0u16, data.to_vec())
        };
        let crc = crc32fast::hash(data);
        let mut out = Vec::new();
        // Local file header
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&payload);
        // Central directory
        let cd_start = out.len() as u32;
        out.extend_from_slice(b"PK\x01\x02");
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        let cd_size = out.len() as u32 - cd_start;
        // EOCD
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_start.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn parses_all_three_n64_byte_orders_identically() {
        let z64 = make_z64_header(0xCA12_B547, 0x71FA_4EE4, "POKEMON SNAP", *b"NPFE", 0);
        let v64 = to_v64(&z64);
        let n64 = to_n64(&z64);

        for (raw, want_order) in [(&z64[..], ByteOrder::Z64), (&v64[..], ByteOrder::V64), (&n64[..], ByteOrder::N64)] {
            let h = N64Header::parse(raw).expect("valid N64 header");
            assert_eq!(h.byte_order, want_order);
            assert_eq!(h.crc1, 0xCA12_B547);
            assert_eq!(h.crc2, 0x71FA_4EE4);
            assert_eq!(h.crc_pair(), "CA12B547-71FA4EE4");
            assert_eq!(h.internal_name, "POKEMON SNAP");
            assert_eq!(h.game_code_str().as_deref(), Some("NPFE"));
            assert_eq!(h.game_code_base().as_deref(), Some("NPF"));
            assert_eq!(h.country_code(), Some('E'));
            assert_eq!(h.rom_version, 0);
        }
    }

    #[test]
    fn rejects_short_or_unknown_headers_and_sanitizes_homebrew_fields() {
        assert_eq!(N64Header::parse(&[]), None);
        let short = [0x80u8, 0x37, 0x12, 0x40].repeat(15);
        assert_eq!(N64Header::parse(&short), None, "60 bytes < 64");
        assert_eq!(N64Header::parse(&[0u8; 64]), None, "wrong magic");

        let mut homebrew = make_z64_header(0x1122_3344, 0x5566_7788, "BREW\t\nTEST", [0, 0, 0, 0], 1);
        homebrew[0x24] = b'\t';
        homebrew[0x25] = b'\n';
        let h = N64Header::parse(&homebrew).expect("valid magic");
        assert_eq!(h.internal_name, "BREWTEST", "control characters stripped for TSV safety");
        assert_eq!(h.game_code_str(), None);
        assert_eq!(h.game_code_base(), None);
        assert_eq!(h.country_code(), None);
    }

    #[test]
    fn reads_loose_and_zipped_roms_without_full_extraction_and_caches_in_tsv() {
        let dir = crate::testutil::TestDir::new("n64-header-zip-cache");
        let z64 = make_z64_header(0x65EE_E53A, 0xED7D_733C, "PAPER MARIO", *b"NMQE", 0);
        // Simulate a 1 MiB ROM body (non-trivial size) packed in both stored and deflated zips.
        let mut rom_bytes = vec![0xA5u8; 1 << 20];
        rom_bytes[..HEADER_LEN].copy_from_slice(&to_v64(&z64));

        let loose = dir.join("Paper Mario.v64");
        std::fs::write(&loose, &rom_bytes).unwrap();
        let stored_zip = dir.join("Paper Mario (Stored).zip");
        std::fs::write(&stored_zip, make_zip("Paper Mario.v64", &rom_bytes, false)).unwrap();
        let deflated_zip = dir.join("Paper Mario (Deflated).zip");
        std::fs::write(&deflated_zip, make_zip("Paper Mario.v64", &rom_bytes, true)).unwrap();

        for path in [&loose, &stored_zip, &deflated_zip] {
            let h = read_rom(path).unwrap_or_else(|| panic!("failed to read {}", path.display()));
            assert_eq!(h.byte_order, ByteOrder::V64);
            assert_eq!(h.crc_pair(), "65EEE53A-ED7D733C");
            assert_eq!(h.game_code_str().as_deref(), Some("NMQE"));
            assert_eq!(h.internal_name, "PAPER MARIO");
        }

        // Cache hit avoids re-reading when (size, mtime) stays unchanged, and persists across reload.
        let data_dir = dir.join("data");
        let first = read_cached(&data_dir, &deflated_zip).expect("cached read");
        assert_eq!(first.game_code_base().as_deref(), Some("NMQ"));
        let cache = HeaderCache::load(&data_dir);
        assert_eq!(cache.get(&deflated_zip), Some(Some(&first)));

        // Corrupt zip returns None cleanly without panicking.
        let bad_zip = dir.join("Corrupt.zip");
        std::fs::write(&bad_zip, b"PK\x03\x04not a real zip").unwrap();
        assert_eq!(read_rom(&bad_zip), None);

        // .7z is skipped on fast header path (falls back to title matching or post-extract parse).
        let sz = dir.join("Paper Mario.7z");
        std::fs::write(&sz, b"7z\xbc\xaf\x27\x1c").unwrap();
        assert_eq!(read_rom(&sz), None);
    }

    #[test]
    fn file_source_rule_n64_header_and_cache() {
        let dir = crate::testutil::TestDir::new("n64-header-faults");
        let seed_z64 = make_z64_header(0xDCBC_50D1, 0x09FD_1AA3, "GOLDENEYE", *b"NGEE", 0);
        let seed_zip = make_zip("GoldenEye.z64", &seed_z64, true);
        let seed_tsv = format!(
            "64\t1000\tz64\tDCBC50D1\t09FD1AA3\t4E474545\t00\tGOLDENEYE\t{}\n",
            dir.join("seed.z64").display()
        );

        for (label, bytes) in crate::file_faults::faults(&seed_z64) {
            let p = dir.join(format!("rom-{label}.z64"));
            if let Some(b) = bytes {
                std::fs::write(&p, b).unwrap();
            }
            let got = read_rom(&p);
            if label == "valid" {
                assert_eq!(got.as_ref().and_then(N64Header::game_code_str).as_deref(), Some("NGEE"));
            }
        }
        for (label, bytes) in crate::file_faults::faults(&seed_zip) {
            let p = dir.join(format!("zip-{label}.zip"));
            if let Some(b) = bytes {
                std::fs::write(&p, b).unwrap();
            }
            let got = read_rom(&p);
            if label == "valid" {
                assert_eq!(got.as_ref().and_then(N64Header::game_code_str).as_deref(), Some("NGEE"));
            }
        }
        for (label, bytes) in crate::file_faults::faults(seed_tsv.as_bytes()) {
            let d = dir.join(format!("cache-{label}"));
            let tsv = cache_path(&d);
            if let Some(b) = bytes {
                std::fs::create_dir_all(tsv.parent().unwrap()).unwrap();
                std::fs::write(&tsv, b).unwrap();
            }
            let cache = HeaderCache::load(&d);
            if label == "valid" {
                assert_eq!(cache.entries.len(), 1);
            }
        }
    }

    #[test]
    fn headers_tsv_rejects_corrupt_multibyte_utf8_code_without_panicking() {
        let dir = crate::testutil::TestDir::new("n64-header-utf8-code");
        let tsv = cache_path(&dir);
        std::fs::create_dir_all(tsv.parent().unwrap()).unwrap();

        // Each malformed code field is 8 UTF-8 bytes long with multibyte characters crossing even byte offsets
        // (would panic on raw `&s[i * 2..i * 2 + 2]` slicing), plus signed hex values.
        let bad_codes = ["a\u{00E9}\u{00E9}\u{00E9}a", "\u{1F980}\u{1F980}", "\u{1F600}1234", "12\u{20AC}\u{20AC}", "+1+2+3+4"];
        for bad in bad_codes {
            assert_eq!(bad.len(), 8, "regression input must have exact 8-byte UTF-8 length: {bad:?}");
            assert_eq!(decode_code_hex(bad), None, "must reject non-ASCII-hex code {bad:?}");
        }

        let valid_rom = dir.join("Pokemon Snap.z64");
        let mut content = String::new();
        for (i, bad) in bad_codes.iter().enumerate() {
            content.push_str(&format!(
                "64\t1000\tz64\tCA12B547\t71FA4EE4\t{bad}\t00\tCORRUPT\t/roms/n64/bad-{i}.z64\n"
            ));
        }
        // Signed CRC / version fields must also be rejected cleanly.
        content.push_str("64\t1000\tz64\t+A12B547\t71FA4EE4\t4E504645\t00\tSIGNED\t/roms/n64/signed-crc.z64\n");
        content.push_str("64\t1000\tz64\tCA12B547\t71FA4EE4\t4E504645\t+1\tSIGNED\t/roms/n64/signed-ver.z64\n");
        // Valid line after malformed lines must still load cleanly.
        content.push_str(&format!(
            "64\t1000\tz64\tCA12B547\t71FA4EE4\t4E504645\t00\tPOKEMON SNAP\t{}\n",
            valid_rom.display(),
        ));
        std::fs::write(&tsv, content).unwrap();

        let cache = HeaderCache::load(&dir);
        assert_eq!(cache.entries.len(), 1, "only the valid cache line should survive");
        let entry = cache.entries.get(&valid_rom).expect("valid line loaded").header.as_ref().expect("header parsed");
        assert_eq!(entry.game_code_str().as_deref(), Some("NPFE"));
        assert_eq!(entry.game_code_base().as_deref(), Some("NPF"));
    }
}
