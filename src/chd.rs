//! Reading a few sectors out of a **CHD** disc image (MAME's "Compressed Hunks of Data", version 5, as `chdman`
//! writes it for CD and DVD images), so a disc's serial can be read without unpacking the image (`disc_serial`).
//!
//! Only what that needs: the version 5 header, its hunk map (plain or compressed: the Huffman-coded first bytes and the
//! bit-packed lengths and offsets of MAME's `decompress_v5_map`), the CD track list of the metadata (`CHT2`, `CHTR`,
//! `CHGD`), and the hunk codecs `chdman` picks for data by default: `cdzl`/`zlib` (raw deflate, `miniz_oxide`),
//! `cdlz`/`lzma` (raw LZMA, `lzma-rust2`) and `huff` (MAME's Huffman, here). A hunk in another codec (`cdfl`/`flac` is for audio tracks, `cdzs`/`zstd`) or
//! from a parent image is not read: [`Chd::hunk`] says `Unsupported` and the game keeps its file name, never a wrong
//! serial. Each hunk is a few KB (a CD's is 8 frames of 2448 bytes), so a serial costs a handful of hunks.
//!
//! [`Chd::track_view`] gives a data track as a plain ISO image (2048 bytes of user data per sector), which the ISO 9660
//! reading in `disc_serial` and the header checks of the Sega and PSP readers take as they take an `.iso`.

use std::io::{self, Read, Seek, SeekFrom};

/// A CD frame in a CHD: 2352 bytes of sector and 96 of subcode.
pub const CD_FRAME: u64 = 2448;
const CD_SECTOR: usize = 2352;
const CD_SUBCODE: usize = 96;
/// The most of the image's own tables that is read: a map or a metadata entry bigger than this is a damaged file.
const TABLE_MAX: u64 = 16 << 20;
/// A hunk bigger than this is not a disc image's (a CD's is 19,584 bytes, a DVD's 4096 to 32,768 or so).
const HUNK_MAX: u32 = 1 << 20;
/// How far into the image a serial is read: headers and root directories are near its start (a Dreamcast's third track
/// begins a few MB in). A file system that points further is not followed, so the map decoded stays small (at most
/// 256k entries for a DVD's 4 KB hunks, about 6 MB).
const READ_LIMIT: u64 = 1 << 30;

fn tag(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}

fn be(b: &[u8]) -> u64 {
    b.iter().fold(0, |acc, &x| (acc << 8) | u64::from(x))
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("chd: {what}"))
}

/// Fills `buf` from `at` on; an image that ends sooner is damaged.
fn read_exact_at(f: &mut (impl Read + Seek), at: u64, buf: &mut [u8]) -> io::Result<()> {
    f.seek(SeekFrom::Start(at))?;
    f.read_exact(buf)
}

/// What a hunk of the map is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hunk {
    /// Compressed with the image's codec number 0 to 3, `length` bytes at `offset`.
    Codec { codec: u8, offset: u64, length: u32 },
    /// Stored as it is at `offset`.
    Plain { offset: u64 },
    /// The same as an earlier hunk of this image.
    Same { hunk: u64 },
    /// Zeros (a plain map's empty entry).
    Zero,
    /// From a parent image: not read here.
    Parent,
}

/// A track of a CD image as the metadata lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub number: u32,
    /// `MODE1`, `MODE1_RAW`, `MODE2_RAW`, `MODE2_FORM1`, `AUDIO`, …
    pub kind: String,
    /// Its first frame in the image.
    pub start: u64,
    pub frames: u64,
    /// Frames of pregap stored in the image before its data (`PGTYPE:V…`), part of `frames`.
    pub pregap: u64,
}

impl Track {
    /// A track with user data (not audio).
    pub fn is_data(&self) -> bool {
        self.data_at().is_some()
    }

    /// Where its 2048 bytes of user data stand in a frame; None for an audio track or a kind with no plain user data.
    fn data_at(&self) -> Option<usize> {
        match self.kind.as_str() {
            "MODE1" | "MODE2_FORM1" => Some(0),
            "MODE1_RAW" => Some(16),
            "MODE2_RAW" => Some(24),
            // 2336 bytes a sector: the 8-byte subheader, then the data.
            "MODE2" | "MODE2_FORM_MIX" => Some(8),
            _ => None,
        }
    }
}

/// An open CHD image.
pub struct Chd<R> {
    f: R,
    codecs: [u32; 4],
    hunk_bytes: u32,
    unit_bytes: u32,
    logical: u64,
    map: Map,
    /// The CD's tracks (empty for a DVD or a hard disk).
    pub tracks: Vec<Track>,
    cache: Option<(u64, Vec<u8>)>,
}

/// Whether `head` starts a CHD image.
pub fn is_chd(head: &[u8]) -> bool {
    head.starts_with(b"MComprHD")
}

impl<R: Read + Seek> Chd<R> {
    /// Opens a version 5 image. Not a CHD, or one of another version: `InvalidData`.
    pub fn open(mut f: R) -> io::Result<Chd<R>> {
        let mut h = [0u8; 124];
        read_exact_at(&mut f, 0, &mut h)?;
        if !is_chd(&h) || be(&h[12..16]) != 5 {
            return Err(bad("not a version 5 image"));
        }
        let codecs = [0, 1, 2, 3].map(|i| be(&h[16 + i * 4..20 + i * 4]) as u32);
        let logical = be(&h[32..40]);
        let map_at = be(&h[40..48]);
        let meta_at = be(&h[48..56]);
        let hunk_bytes = be(&h[56..60]) as u32;
        let unit_bytes = be(&h[60..64]) as u32;
        if hunk_bytes == 0 || hunk_bytes > HUNK_MAX || unit_bytes == 0 || hunk_bytes % unit_bytes != 0 {
            return Err(bad("hunk size"));
        }
        let hunks = logical.div_ceil(u64::from(hunk_bytes));
        // A byte per hunk is kept of the map (a 4.7 GB DVD in 4 KB hunks: 1.2 MB).
        if hunks > TABLE_MAX / 4 {
            return Err(bad("too many hunks"));
        }
        let map = if codecs[0] == 0 { Map::Plain { at: map_at, hunks, hunk_bytes } } else { Map::Compressed(Box::new(Lazy::open(&mut f, map_at, hunks, hunk_bytes)?)) };
        let tracks = cd_tracks(&mut f, meta_at, logical)?;
        Ok(Chd { f, codecs, hunk_bytes, unit_bytes, logical, map, tracks, cache: None })
    }

    pub fn hunk_bytes(&self) -> u32 {
        self.hunk_bytes
    }

    pub fn unit_bytes(&self) -> u32 {
        self.unit_bytes
    }

    pub fn logical_bytes(&self) -> u64 {
        self.logical
    }

    /// Hunk `n`, unpacked. `Unsupported` for a codec this reader doesn't have or a parent's hunk.
    pub fn hunk(&mut self, n: u64) -> io::Result<Vec<u8>> {
        if let Some((at, data)) = &self.cache {
            if *at == n {
                return Ok(data.clone());
            }
        }
        let data = self.hunk_uncached(n, 0)?;
        self.cache = Some((n, data.clone()));
        Ok(data)
    }

    fn hunk_uncached(&mut self, n: u64, depth: u8) -> io::Result<Vec<u8>> {
        let size = self.hunk_bytes as usize;
        if n.saturating_mul(u64::from(self.hunk_bytes)) >= READ_LIMIT {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "chd: past the image's start"));
        }
        let entry = self.map.entry(&mut self.f, n)?;
        match entry {
            Hunk::Zero => Ok(vec![0; size]),
            Hunk::Plain { offset } => {
                let mut out = vec![0; size];
                read_exact_at(&mut self.f, offset, &mut out)?;
                Ok(out)
            }
            Hunk::Same { hunk } if depth < 4 && hunk != n => self.hunk_uncached(hunk, depth + 1),
            Hunk::Same { .. } => Err(bad("self reference loop")),
            Hunk::Parent => Err(io::Error::new(io::ErrorKind::Unsupported, "chd: parent image")),
            Hunk::Codec { codec, offset, length } => {
                if length as usize > size * 2 + 1024 {
                    return Err(bad("hunk length"));
                }
                let mut src = vec![0; length as usize];
                read_exact_at(&mut self.f, offset, &mut src)?;
                let fourcc = self.codecs[codec as usize];
                decode(fourcc, &src, size)
            }
        }
    }

    /// Bytes of the image as it is unpacked (`logical_bytes` long), from `at` on.
    pub fn read_at(&mut self, at: u64, buf: &mut [u8]) -> io::Result<usize> {
        let hb = u64::from(self.hunk_bytes);
        let mut done = 0;
        while done < buf.len() {
            let pos = at + done as u64;
            if pos >= self.logical {
                break;
            }
            let hunk = self.hunk(pos / hb)?;
            let inside = (pos % hb) as usize;
            // In 64 bits first: a count past 4 GB must not wrap to nothing on a 32-bit system.
            let take = ((buf.len() - done) as u64).min(hunk.len().saturating_sub(inside) as u64).min(self.logical - pos) as usize;
            if take == 0 {
                break;
            }
            buf[done..done + take].copy_from_slice(&hunk[inside..inside + take]);
            done += take;
        }
        Ok(done)
    }

    /// The image's first data track (a CD's), or the whole image (a DVD's), as a plain ISO image: 2048 bytes of user
    /// data per sector. `track`: the track wanted by number (a Dreamcast's high-density area is track 3); None, the
    /// first data track. None when the image has no such data track.
    pub fn track_view(self, track: Option<u32>) -> Option<IsoView<R>> {
        if self.tracks.is_empty() {
            // A DVD (`chdman createdvd`): 2048-byte sectors from the start.
            return (track.is_none() && self.unit_bytes == 2048).then_some(IsoView { start: 0, frames: self.logical / 2048, frame: 2048, data: 0, pos: 0, chd: self });
        }
        let t = self.tracks.iter().find(|t| track.map_or(t.data_at().is_some(), |n| t.number == n))?;
        let data = t.data_at()?;
        Some(IsoView { start: t.start + t.pregap, frames: t.frames.saturating_sub(t.pregap), frame: CD_FRAME, data, pos: 0, chd: self })
    }
}

/// A data track of a CHD as a plain ISO image: `Read + Seek` over its user data.
pub struct IsoView<R> {
    chd: Chd<R>,
    /// The track's first frame and how many it has.
    start: u64,
    frames: u64,
    /// Bytes per frame in the image (2448 for a CD, 2048 for a DVD) and where the user data starts in one.
    frame: u64,
    data: usize,
    pos: u64,
}

impl<R: Read + Seek> Read for IsoView<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let end = self.frames * 2048;
        if self.pos >= end || buf.is_empty() {
            return Ok(0);
        }
        let sector = self.pos / 2048;
        let inside = (self.pos % 2048) as usize;
        // In 64 bits first: what is left of a 4 GB image must not wrap to nothing on a 32-bit system.
        let take = (buf.len() as u64).min(2048 - inside as u64).min(end - self.pos) as usize;
        let at = (self.start + sector) * self.frame + self.data as u64 + inside as u64;
        let n = self.chd.read_at(at, &mut buf[..take])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl<R: Read + Seek> Seek for IsoView<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let end = (self.frames * 2048) as i128;
        let new = match to {
            SeekFrom::Start(n) => n as i128,
            SeekFrom::End(d) => end + d as i128,
            SeekFrom::Current(d) => self.pos as i128 + d as i128,
        };
        if new < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"));
        }
        self.pos = new as u64;
        Ok(self.pos)
    }
}

// ---- the map -------------------------------------------------------------------------------------------------------

/// The hunk map, read as far as it is asked: a plain one entry by entry, a compressed one decoded up to the hunk
/// wanted (its first part, a byte per hunk, whole; the lengths and offsets only as far as needed), so a 4 GB DVD image
/// costs about a megabyte of map, not tens.
enum Map {
    /// One 32-bit entry per hunk at `at`: the hunk's place in hunks, 0 for zeros.
    Plain { at: u64, hunks: u64, hunk_bytes: u32 },
    Compressed(Box<Lazy>),
}

impl Map {
    fn entry(&mut self, f: &mut (impl Read + Seek), n: u64) -> io::Result<Hunk> {
        match self {
            Map::Plain { at, hunks, hunk_bytes } => {
                if n >= *hunks {
                    return Err(bad("hunk out of range"));
                }
                let mut e = [0u8; 4];
                read_exact_at(f, *at + n * 4, &mut e)?;
                Ok(match be(&e) {
                    0 => Hunk::Zero,
                    place => Hunk::Plain { offset: place * u64::from(*hunk_bytes) },
                })
            }
            Map::Compressed(lazy) => lazy.entry(f, n),
        }
    }
}

/// Reads bits from the top of each byte down; past the end only zeros (as MAME's `bitstream_in`). The bytes come from
/// the file as they are needed ([`Bits::fill`]).
struct Bits {
    data: Vec<u8>,
    at: usize,
    /// Where the bytes not read yet start in the file, and how many there are.
    file_at: u64,
    left: u64,
}

impl Bits {
    /// Loads bytes until `ahead` bits past the place are there (or the map's end).
    fn fill(&mut self, f: &mut (impl Read + Seek), ahead: usize) -> io::Result<()> {
        while (self.at + ahead).div_ceil(8) > self.data.len() && self.left > 0 {
            let take = self.left.min(64 << 10) as usize;
            let mut chunk = vec![0u8; take];
            read_exact_at(f, self.file_at, &mut chunk)?;
            self.data.extend_from_slice(&chunk);
            self.file_at += take as u64;
            self.left -= take as u64;
        }
        Ok(())
    }

    fn peek(&self, n: u32) -> u32 {
        let mut v = 0u32;
        for i in 0..n as usize {
            let bit = self.at + i;
            let b = self.data.get(bit / 8).map_or(0, |byte| (byte >> (7 - bit % 8)) & 1);
            v = (v << 1) | u32::from(b);
        }
        v
    }

    fn read(&mut self, n: u32) -> u32 {
        let v = self.peek(n);
        self.at += n as usize;
        v
    }

    fn read_wide(&mut self, n: u32) -> u64 {
        // Up to 48 bits: in two halves.
        if n <= 32 {
            return u64::from(self.read(n));
        }
        let hi = u64::from(self.read(n - 32));
        (hi << 32) | u64::from(self.read(32))
    }
}

/// MAME's `huffman_decoder<N, MAX>`: canonical codes of at most `max_bits` bits, decoded by a lookup on the next
/// `max_bits` bits. The map's tree (16 codes, 8 bits) comes as run lengths ([`Huffman::import_rle`]), the `huff` codec's
/// (256 codes, 16 bits) itself Huffman-coded ([`Huffman::import_huffman`]).
struct Huffman {
    /// For each `max_bits`-bit value: the code and how many bits it takes.
    lookup: Vec<(u16, u8)>,
    max_bits: u32,
}

impl Huffman {
    /// The tree from each code's length, as `assign_canonical_codes` and `build_lookup_table`.
    fn from_lengths(lengths: &[u8], max_bits: u32) -> io::Result<Huffman> {
        let mut histo = [0u32; 33];
        for &l in lengths {
            if u32::from(l) > max_bits {
                return Err(bad("huffman code length"));
            }
            histo[l as usize] += 1;
        }
        let mut start = 0u32;
        for len in (1..=32).rev() {
            let next = (start + histo[len]) >> 1;
            if len != 1 && next * 2 != start + histo[len] {
                return Err(bad("huffman tree shape"));
            }
            histo[len] = start;
            start = next;
        }
        let mut lookup = vec![(0u16, 0u8); 1 << max_bits];
        for (sym, &len) in lengths.iter().enumerate() {
            if len == 0 {
                continue;
            }
            let code = histo[len as usize];
            histo[len as usize] += 1;
            let shift = max_bits - u32::from(len);
            let first = (code << shift) as usize;
            let last = first + (1 << shift);
            if last > lookup.len() {
                return Err(bad("huffman code"));
            }
            lookup[first..last].fill((sym as u16, len));
        }
        Ok(Huffman { lookup, max_bits })
    }

    /// The map's tree: 16 codes of at most 8 bits, as run lengths (`import_tree_rle`).
    fn import_rle(bits: &mut Bits) -> io::Result<Huffman> {
        const CODES: usize = 16;
        let mut lengths = [0u8; CODES];
        let mut node = 0;
        while node < CODES {
            let n = bits.read(4) as u8;
            if n != 1 {
                lengths[node] = n;
                node += 1;
                continue;
            }
            let n = bits.read(4) as u8;
            if n == 1 {
                lengths[node] = 1;
                node += 1;
                continue;
            }
            let rep = bits.read(4) as usize + 3;
            if node + rep > CODES {
                return Err(bad("map tree"));
            }
            lengths[node..node + rep].fill(n);
            node += rep;
        }
        Huffman::from_lengths(&lengths, 8)
    }

    /// The `huff` codec's tree: 256 codes of at most 16 bits, their lengths coded by a small tree of 24 codes of at
    /// most 6 bits (`import_tree_huffman`).
    fn import_huffman(bits: &mut Bits) -> io::Result<Huffman> {
        const CODES: usize = 256;
        let mut small = [0u8; 24];
        small[0] = bits.read(3) as u8;
        let start = bits.read(3) as usize + 1;
        let mut count = 0;
        for (index, len) in small.iter_mut().enumerate().skip(1) {
            if index < start || count == 7 {
                *len = 0;
            } else {
                count = bits.read(3);
                *len = if count == 7 { 0 } else { count as u8 };
            }
        }
        let small = Huffman::from_lengths(&small, 6)?;
        // The longest run length's bits: 256 - 9 needs 8.
        let rle_bits = 32 - ((CODES as u32) - 9).leading_zeros();
        let mut lengths = [0u8; CODES];
        let (mut code, mut last) = (0, 0u8);
        while code < CODES {
            let value = small.decode_checked(bits).ok_or_else(|| bad("huff tree"))?;
            if value != 0 {
                last = (value - 1) as u8;
                lengths[code] = last;
                code += 1;
            } else {
                let mut count = bits.read(3) as usize + 2;
                if count == 7 + 2 {
                    count += bits.read(rle_bits) as usize;
                }
                while count > 0 && code < CODES {
                    lengths[code] = last;
                    code += 1;
                    count -= 1;
                }
            }
        }
        Huffman::from_lengths(&lengths, 16)
    }

    fn decode(&self, bits: &mut Bits) -> u16 {
        let (sym, len) = self.lookup[bits.peek(self.max_bits) as usize];
        bits.at += len as usize;
        sym
    }

    /// [`Huffman::decode`], None for bits no code has (a damaged stream, never read as a symbol).
    fn decode_checked(&self, bits: &mut Bits) -> Option<u16> {
        let (sym, len) = self.lookup[bits.peek(self.max_bits) as usize];
        bits.at += len as usize;
        (len > 0).then_some(sym)
    }
}

const COMP_NONE: u8 = 4;
const COMP_SELF: u8 = 5;
const COMP_PARENT: u8 = 6;
const COMP_RLE_SMALL: u8 = 7;
const COMP_RLE_LARGE: u8 = 8;
const COMP_SELF_0: u8 = 9;
const COMP_SELF_1: u8 = 10;
const COMP_PARENT_SELF: u8 = 11;
const COMP_PARENT_0: u8 = 12;
const COMP_PARENT_1: u8 = 13;

/// The compressed map of `chdman` (MAME's `decompress_v5_map`), decoded as far as asked.
struct Lazy {
    /// Each hunk's kind (the first pass, whole).
    kinds: Vec<u8>,
    /// The entries decoded so far (the second pass).
    entries: Vec<Hunk>,
    bits: Bits,
    offset: u64,
    last_self: u64,
    length_bits: u32,
    self_bits: u32,
    parent_bits: u32,
    hunk_bytes: u32,
    /// The map's length in bits: an entry read past it is a damaged map.
    end: usize,
}

impl Lazy {
    fn open(f: &mut (impl Read + Seek), at: u64, hunks: u64, hunk_bytes: u32) -> io::Result<Lazy> {
        let mut h = [0u8; 16];
        read_exact_at(f, at, &mut h)?;
        let map_bytes = be(&h[0..4]);
        let first = be(&h[4..10]);
        let (length_bits, self_bits, parent_bits) = (u32::from(h[12]), u32::from(h[13]), u32::from(h[14]));
        if map_bytes > TABLE_MAX || length_bits > 32 || self_bits > 48 || parent_bits > 48 {
            return Err(bad("map header"));
        }
        let mut bits = Bits { data: Vec::new(), at: 0, file_at: at + 16, left: map_bytes };
        bits.fill(f, 16 * 12)?;
        let tree = Huffman::import_rle(&mut bits)?;
        let mut kinds = Vec::with_capacity(hunks as usize);
        let (mut last, mut rep) = (0u8, 0u32);
        for _ in 0..hunks {
            if rep > 0 {
                kinds.push(last);
                rep -= 1;
                continue;
            }
            bits.fill(f, 32)?;
            match tree.decode(&mut bits) as u8 {
                COMP_RLE_SMALL => {
                    kinds.push(last);
                    rep = 2 + u32::from(tree.decode(&mut bits));
                }
                COMP_RLE_LARGE => {
                    kinds.push(last);
                    rep = 2 + 16 + (u32::from(tree.decode(&mut bits)) << 4);
                    rep += u32::from(tree.decode(&mut bits));
                }
                v => {
                    last = v;
                    kinds.push(v);
                }
            }
        }
        if bits.at > (map_bytes * 8) as usize {
            return Err(bad("map cut short"));
        }
        Ok(Lazy { kinds, entries: Vec::new(), bits, offset: first, last_self: 0, length_bits, self_bits, parent_bits, hunk_bytes, end: (map_bytes * 8) as usize })
    }

    fn entry(&mut self, f: &mut (impl Read + Seek), n: u64) -> io::Result<Hunk> {
        if n >= self.kinds.len() as u64 {
            return Err(bad("hunk out of range"));
        }
        while self.entries.len() as u64 <= n {
            self.bits.fill(f, 128)?;
            let kind = self.kinds[self.entries.len()];
            // A parent's hunk is never read here: its numbers are taken off the stream and dropped.
            let entry = match kind {
                0..=3 => {
                    let length = self.bits.read(self.length_bits);
                    let e = Hunk::Codec { codec: kind, offset: self.offset, length };
                    self.offset += u64::from(length);
                    self.bits.read(16);
                    e
                }
                COMP_NONE => {
                    let e = Hunk::Plain { offset: self.offset };
                    self.offset += u64::from(self.hunk_bytes);
                    self.bits.read(16);
                    e
                }
                COMP_SELF => {
                    self.last_self = self.bits.read_wide(self.self_bits);
                    Hunk::Same { hunk: self.last_self }
                }
                COMP_SELF_0 => Hunk::Same { hunk: self.last_self },
                COMP_SELF_1 => {
                    self.last_self += 1;
                    Hunk::Same { hunk: self.last_self }
                }
                COMP_PARENT => {
                    self.bits.read_wide(self.parent_bits);
                    Hunk::Parent
                }
                COMP_PARENT_SELF | COMP_PARENT_0 | COMP_PARENT_1 => Hunk::Parent,
                _ => return Err(bad("map entry")),
            };
            if self.bits.at > self.end {
                return Err(bad("map cut short"));
            }
            self.entries.push(entry);
        }
        Ok(self.entries[n as usize])
    }
}

// ---- metadata: the CD's tracks -------------------------------------------------------------------------------------

/// The tracks the metadata lists (`CHT2`/`CHTR` for a CD, `CHGD` for a Dreamcast GD-ROM), each placed where `chdman`
/// puts it: one after another, each padded to a whole number of 4 frames.
fn cd_tracks(f: &mut (impl Read + Seek), mut at: u64, logical: u64) -> io::Result<Vec<Track>> {
    let mut texts = Vec::new();
    let mut seen = 0;
    while at != 0 && seen < 256 {
        seen += 1;
        let mut h = [0u8; 16];
        read_exact_at(f, at, &mut h)?;
        let kind = be(&h[0..4]) as u32;
        let length = be(&h[5..8]);
        let next = be(&h[8..16]);
        if [tag(b"CHT2"), tag(b"CHTR"), tag(b"CHGD")].contains(&kind) && length < 4096 {
            let mut text = vec![0u8; length as usize];
            read_exact_at(f, at + 16, &mut text)?;
            texts.push(String::from_utf8_lossy(&text).trim_end_matches('\0').to_string());
        }
        at = next;
    }
    Ok(place(texts.iter().filter_map(|t| parse_track(t)).collect(), logical))
}

/// The tracks in order, each where `chdman` puts it: one after another, padded to 4 frames.
fn place(mut tracks: Vec<Track>, logical: u64) -> Vec<Track> {
    tracks.sort_by_key(|t| t.number);
    // Each track where `chdman` puts it; a list that doesn't fit the image is no list (the image is then not read).
    let all = logical / CD_FRAME;
    let mut start: u64 = 0;
    for t in &mut tracks {
        t.start = start;
        let padded = t.frames.checked_add(3).map(|n| n / 4 * 4);
        match padded.and_then(|p| start.checked_add(p)) {
            // The last track's padding may reach past the image's frames, by less than 4.
            Some(end) if t.pregap <= t.frames && t.start.checked_add(t.frames).is_some_and(|e| e <= all) && end <= all + 4 => start = end,
            _ => return Vec::new(),
        }
    }
    tracks
}

/// "TRACK:1 TYPE:MODE2_RAW SUBTYPE:NONE FRAMES:12345 …": the number, kind and length (`start` is filled in later).
fn parse_track(text: &str) -> Option<Track> {
    let field = |key: &str| text.split_whitespace().find_map(|w| w.strip_prefix(key)).map(str::to_string);
    // A pregap whose type starts with V is in the image (as data before the track's own); others are not stored.
    let stored = field("PGTYPE:").is_some_and(|t| t.starts_with('V'));
    let pregap = if stored { field("PREGAP:").and_then(|p| p.parse().ok()).unwrap_or(0) } else { 0 };
    Some(Track { number: field("TRACK:")?.parse().ok()?, kind: field("TYPE:")?, start: 0, frames: field("FRAMES:")?.parse().ok()?, pregap })
}

// ---- codecs --------------------------------------------------------------------------------------------------------

fn inflate(src: &[u8], size: usize) -> io::Result<Vec<u8>> {
    let out = miniz_oxide::inflate::decompress_to_vec_with_limit(src, size).map_err(|_| bad("deflate"))?;
    Ok(out)
}

/// The `huff` codec (`chdman createdvd`'s default third): its tree, then each byte one code.
fn unhuff(src: &[u8], size: usize) -> io::Result<Vec<u8>> {
    let mut bits = Bits { data: src.to_vec(), at: 0, file_at: 0, left: 0 };
    let tree = Huffman::import_huffman(&mut bits)?;
    let out: Vec<u8> = (0..size).map(|_| tree.decode_checked(&mut bits).map(|b| b as u8)).collect::<Option<_>>().ok_or_else(|| bad("huff data"))?;
    if bits.at > src.len() * 8 {
        return Err(bad("huff data"));
    }
    Ok(out)
}

fn unlzma(src: &[u8], size: usize) -> io::Result<Vec<u8>> {
    // `chdman`'s settings: lc 3, lp 0, pb 2; any dictionary at least as large as the hunk reads it.
    let dict = (size as u32).max(1 << 12);
    let mut r = lzma_rust2::LzmaReader::new_with_props(src, size as u64, 3 + 2 * 45, dict, None).map_err(|_| bad("lzma"))?;
    let mut out = vec![0u8; size];
    r.read_exact(&mut out).map_err(|_| bad("lzma data"))?;
    Ok(out)
}

/// One hunk of `size` bytes from its compressed bytes.
fn decode(fourcc: u32, src: &[u8], size: usize) -> io::Result<Vec<u8>> {
    let out = if fourcc == tag(b"zlib") {
        inflate(src, size)?
    } else if fourcc == tag(b"lzma") {
        unlzma(src, size)?
    } else if fourcc == tag(b"huff") {
        unhuff(src, size)?
    } else if fourcc == tag(b"cdzl") {
        cd(src, size, inflate)?
    } else if fourcc == tag(b"cdlz") {
        cd(src, size, unlzma)?
    } else {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "chd: codec"));
    };
    // A hunk that unpacks short is damaged: never padded into bytes that look read.
    if out.len() != size {
        return Err(bad("hunk length"));
    }
    Ok(out)
}

/// The sync bytes of a CD sector's start, which the CD codecs leave out where they can be made again.
const CD_SYNC: [u8; 12] = [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00];

/// A CD codec's hunk: a bit per frame for its restored sync, the base's compressed length, the frames' sectors (with
/// `base`), then their subcode (deflate). Only the sectors matter here; the error-correction bytes are not made again.
fn cd(src: &[u8], size: usize, base: fn(&[u8], usize) -> io::Result<Vec<u8>>) -> io::Result<Vec<u8>> {
    let frames = size / CD_FRAME as usize;
    let len_bytes = if size < 65536 { 2 } else { 3 };
    let ecc_bytes = frames.div_ceil(8);
    let head = ecc_bytes + len_bytes;
    if src.len() < head {
        return Err(bad("cd hunk"));
    }
    let base_len = be(&src[ecc_bytes..head]) as usize;
    let sectors = base(src.get(head..head + base_len).ok_or_else(|| bad("cd hunk length"))?, frames * CD_SECTOR)?;
    if sectors.len() != frames * CD_SECTOR {
        return Err(bad("cd hunk sectors"));
    }
    let mut out = vec![0u8; size];
    for i in 0..frames {
        let frame = &mut out[i * CD_FRAME as usize..i * CD_FRAME as usize + CD_SECTOR];
        frame.copy_from_slice(&sectors[i * CD_SECTOR..(i + 1) * CD_SECTOR]);
        if src[i / 8] & (1 << (i % 8)) != 0 {
            frame[..12].copy_from_slice(&CD_SYNC);
        }
    }
    let _ = CD_SUBCODE;
    Ok(out)
}

// ---- building images: the fixtures of the tests here and in `disc_serial` -----------------------------------------

/// Writes bits from the top of each byte down (the other half of [`Bits`]).
#[cfg(test)]
struct BitsOut {
    data: Vec<u8>,
    n: usize,
}

#[cfg(test)]
impl BitsOut {
    fn write(&mut self, v: u64, bits: u32) {
        for i in (0..bits).rev() {
            if self.n % 8 == 0 {
                self.data.push(0);
            }
            if (v >> i) & 1 == 1 {
                let last = self.data.len() - 1;
                self.data[last] |= 1 << (7 - self.n % 8);
            }
            self.n += 1;
        }
    }
}

/// How a test image stores its hunks.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Packing {
    /// No codecs, a plain map.
    Plain,
    /// `cdzl` (CD) or `zlib` (DVD), with a compressed map.
    Deflate,
    /// `cdlz` (CD) or `lzma` (DVD), with a compressed map.
    Lzma,
    /// `cdfl`: what this reader doesn't have.
    Flac,
}

/// A CHD v5 image of `tracks` (each: its kind and its sectors, 2352 bytes each for a CD track) — or, with `dvd`, of
/// 2048-byte sectors with no tracks. Repeated hunks are stored as `Same`; the map is compressed as `chdman` does.
#[cfg(test)]
pub(crate) fn test_image(tracks: &[(&str, Vec<Vec<u8>>)], packing: Packing, dvd: bool) -> Vec<u8> {
    let (hunk_bytes, unit_bytes): (u32, u32) = if dvd { (4 * 2048, 2048) } else { (8 * CD_FRAME as u32, CD_FRAME as u32) };
    // The unpacked image: frames (or sectors), each track padded to 4 frames.
    let mut raw = Vec::new();
    let mut meta = Vec::new();
    for (i, (kind, sectors)) in tracks.iter().enumerate() {
        for s in sectors {
            raw.extend_from_slice(s);
            if !dvd {
                raw.extend_from_slice(&[0u8; CD_SUBCODE]);
            }
        }
        let frames = sectors.len();
        if !dvd {
            raw.resize(raw.len() + (frames.div_ceil(4) * 4 - frames) * CD_FRAME as usize, 0);
        }
        meta.push(format!("TRACK:{} TYPE:{kind} SUBTYPE:NONE FRAMES:{frames} PREGAP:0 PGTYPE:MODE1 PGSUB:NONE POSTGAP:0\0", i + 1));
    }
    let logical = raw.len() as u64;
    raw.resize(raw.len().div_ceil(hunk_bytes as usize) * hunk_bytes as usize, 0);
    let codec = match (packing, dvd) {
        (Packing::Plain, _) => 0,
        (Packing::Deflate, false) => tag(b"cdzl"),
        (Packing::Lzma, false) => tag(b"cdlz"),
        (Packing::Flac, false) => tag(b"cdfl"),
        (Packing::Deflate, true) => tag(b"zlib"),
        (Packing::Lzma, true) => tag(b"lzma"),
        (Packing::Flac, true) => tag(b"flac"),
    };
    let mut out = vec![0u8; 124];
    out[..8].copy_from_slice(b"MComprHD");
    out[8..12].copy_from_slice(&124u32.to_be_bytes());
    out[12..16].copy_from_slice(&5u32.to_be_bytes());
    out[16..20].copy_from_slice(&codec.to_be_bytes());
    out[32..40].copy_from_slice(&logical.to_be_bytes());
    out[56..60].copy_from_slice(&hunk_bytes.to_be_bytes());
    out[60..64].copy_from_slice(&unit_bytes.to_be_bytes());
    // Metadata first (a linked list), then the hunks, then the map.
    let meta_at = out.len() as u64;
    let mut at = meta_at;
    for (i, m) in meta.iter().enumerate() {
        if dvd {
            break;
        }
        let next = if i + 1 < meta.len() { at + 16 + m.len() as u64 } else { 0 };
        out.extend_from_slice(b"CHT2");
        out.push(1);
        out.extend_from_slice(&(m.len() as u32).to_be_bytes()[1..]);
        out.extend_from_slice(&next.to_be_bytes());
        out.extend_from_slice(m.as_bytes());
        at = next;
    }
    out[48..56].copy_from_slice(&(if dvd || meta.is_empty() { 0 } else { meta_at }).to_be_bytes());
    let hunks: Vec<&[u8]> = raw.chunks(hunk_bytes as usize).collect();
    // (kind, length) per hunk, as the compressed map has them.
    let mut entries: Vec<(u8, u64)> = Vec::new();
    let first = out.len() as u64;
    for (n, h) in hunks.iter().enumerate() {
        if packing != Packing::Plain {
            if let Some(same) = hunks[..n].iter().position(|e| e == h) {
                entries.push((COMP_SELF, same as u64));
                continue;
            }
        }
        let packed = match packing {
            Packing::Plain => h.to_vec(),
            _ if dvd => compress(packing, h),
            _ => cd_compress(packing, h),
        };
        out.extend_from_slice(&packed);
        entries.push((0, packed.len() as u64));
    }
    let map_at = out.len() as u64;
    out[40..48].copy_from_slice(&map_at.to_be_bytes());
    if packing == Packing::Plain {
        let mut place = first / u64::from(hunk_bytes);
        // A plain map counts in hunks: pad the hunks' start to a hunk.
        let pad = (first.div_ceil(u64::from(hunk_bytes)) * u64::from(hunk_bytes)) as usize;
        let body: Vec<u8> = out.split_off(first as usize);
        out.resize(pad, 0);
        out.extend_from_slice(&body);
        place = place.max(pad as u64 / u64::from(hunk_bytes));
        let map_at = out.len() as u64;
        out[40..48].copy_from_slice(&map_at.to_be_bytes());
        for i in 0..hunks.len() as u64 {
            out.extend_from_slice(&((place + i) as u32).to_be_bytes());
        }
        return out;
    }
    // The tree: every code 4 bits long (16 codes), written as run lengths: "1, 4, rep-3" = 16 times 4.
    let mut bits = BitsOut { data: Vec::new(), n: 0 };
    bits.write(1, 4);
    bits.write(4, 4);
    bits.write(16 - 3, 4);
    for (kind, _) in &entries {
        bits.write(u64::from(*kind), 4);
    }
    let length_bits = 24;
    for (kind, v) in &entries {
        if *kind == 0 {
            bits.write(*v, length_bits);
            bits.write(0, 16);
        } else {
            bits.write(*v, 32);
        }
    }
    let mut head = Vec::new();
    head.extend_from_slice(&(bits.data.len() as u32).to_be_bytes());
    head.extend_from_slice(&first.to_be_bytes()[2..]);
    head.extend_from_slice(&[0, 0, length_bits as u8, 32, 0, 0]);
    out.extend_from_slice(&head);
    out.extend_from_slice(&bits.data);
    out
}

#[cfg(test)]
fn compress(packing: Packing, data: &[u8]) -> Vec<u8> {
    match packing {
        Packing::Deflate => miniz_oxide::deflate::compress_to_vec(data, 6),
        Packing::Lzma => {
            use std::io::Write;
            let mut opts = lzma_rust2::LzmaOptions::with_preset(6);
            opts.lc = 3;
            opts.lp = 0;
            opts.pb = 2;
            let mut out = Vec::new();
            let mut w = lzma_rust2::LzmaWriter::new_no_header(&mut out, &opts, false).unwrap();
            w.write_all(data).unwrap();
            w.finish().unwrap();
            out
        }
        _ => vec![0x66; 16],
    }
}

#[cfg(test)]
fn cd_compress(packing: Packing, hunk: &[u8]) -> Vec<u8> {
    let frames = hunk.len() / CD_FRAME as usize;
    let mut sectors = Vec::new();
    let mut sub = Vec::new();
    let mut ecc = vec![0u8; frames.div_ceil(8)];
    for i in 0..frames {
        let mut s = hunk[i * CD_FRAME as usize..i * CD_FRAME as usize + CD_SECTOR].to_vec();
        // As `chdman`: a sector whose sync can be made again goes without it.
        if s[..12] == CD_SYNC {
            s[..12].fill(0);
            ecc[i / 8] |= 1 << (i % 8);
        }
        sectors.extend_from_slice(&s);
        sub.extend_from_slice(&hunk[i * CD_FRAME as usize + CD_SECTOR..(i + 1) * CD_FRAME as usize]);
    }
    let base = compress(packing, &sectors);
    let mut out = ecc;
    out.extend_from_slice(&(base.len() as u16).to_be_bytes());
    out.extend_from_slice(&base);
    out.extend_from_slice(&miniz_oxide::deflate::compress_to_vec(&sub, 6));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn sector(n: u8, raw: bool) -> Vec<u8> {
        let mut user = vec![n; 2048];
        user[..4].copy_from_slice(b"SECT");
        if !raw {
            return user;
        }
        let mut s = vec![0u8; CD_SECTOR];
        s[..12].copy_from_slice(&CD_SYNC);
        s[15] = 2;
        s[24..24 + 2048].copy_from_slice(&user);
        s
    }

    #[test]
    fn a_data_track_reads_as_a_plain_iso_in_every_packing_this_reader_has() {
        // 30 sectors (several hunks, some the same: `Same` entries), MODE2/2352 as a PlayStation dump.
        let sectors: Vec<Vec<u8>> = (0..30u8).map(|n| sector(n % 7, true)).collect();
        for packing in [Packing::Plain, Packing::Deflate, Packing::Lzma] {
            let img = test_image(&[("MODE2_RAW", sectors.clone())], packing, false);
            let chd = Chd::open(Cursor::new(img)).unwrap();
            assert_eq!(chd.tracks.len(), 1, "{packing:?}");
            let mut iso = chd.track_view(None).unwrap();
            for n in [0u64, 5, 13, 29] {
                let mut buf = vec![0u8; 2048];
                iso.seek(SeekFrom::Start(n * 2048)).unwrap();
                iso.read_exact(&mut buf).unwrap();
                assert_eq!(buf, sector((n % 7) as u8, false), "{packing:?} sector {n}");
            }
        }
    }

    #[test]
    fn the_third_track_of_a_gd_rom_is_found_past_the_padding_of_the_ones_before() {
        let one: Vec<Vec<u8>> = (0..5u8).map(|n| sector(n, true)).collect();
        let audio: Vec<Vec<u8>> = (0..3).map(|_| vec![0x11; CD_SECTOR]).collect();
        let mut three: Vec<Vec<u8>> = (0..6u8).map(|n| sector(100 + n, false)).collect();
        three[0][..4].copy_from_slice(b"KATA");
        let img = test_image(&[("MODE2_RAW", one), ("AUDIO", audio), ("MODE1", three.iter().map(|s| { let mut f = s.clone(); f.resize(CD_SECTOR, 0); f }).collect())], Packing::Lzma, false);
        let chd = Chd::open(Cursor::new(img)).unwrap();
        assert_eq!(chd.tracks.iter().map(|t| t.start).collect::<Vec<_>>(), vec![0, 8, 12]);
        let mut iso = chd.track_view(Some(3)).unwrap();
        let mut buf = [0u8; 4];
        iso.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"KATA");
        // An audio track has no user data to read.
        let img = test_image(&[("AUDIO", vec![vec![0; CD_SECTOR]; 4])], Packing::Deflate, false);
        assert!(Chd::open(Cursor::new(img)).unwrap().track_view(None).is_none());
    }

    #[test]
    fn a_dvd_image_reads_from_its_start() {
        let sectors: Vec<Vec<u8>> = (0..9u8).map(|n| sector(n, false)).collect();
        for packing in [Packing::Plain, Packing::Deflate, Packing::Lzma] {
            let img = test_image(&[("DVD", sectors.clone())], packing, true);
            let mut iso = Chd::open(Cursor::new(img)).unwrap().track_view(None).unwrap();
            let mut buf = vec![0u8; 2048];
            iso.seek(SeekFrom::Start(8 * 2048)).unwrap();
            iso.read_exact(&mut buf).unwrap();
            assert_eq!(buf, sector(8, false), "{packing:?}");
        }
    }

    #[test]
    fn a_hunk_that_unpacks_short_is_an_error_not_a_panic() {
        // A CD hunk of 8 frames whose sectors' stream ends after one sector.
        let one = miniz_oxide::deflate::compress_to_vec(&[7u8; CD_SECTOR], 6);
        let mut src = vec![0u8];
        src.extend_from_slice(&(one.len() as u16).to_be_bytes());
        src.extend_from_slice(&one);
        src.extend_from_slice(&miniz_oxide::deflate::compress_to_vec(&[0u8; 8 * CD_SUBCODE], 6));
        assert!(decode(tag(b"cdzl"), &src, 8 * CD_FRAME as usize).is_err());
        assert!(decode(tag(b"zlib"), &miniz_oxide::deflate::compress_to_vec(&[1u8; 100], 6), 4096).is_err());
        assert!(decode(tag(b"cdlz"), &[0u8; 3], 8 * CD_FRAME as usize).is_err());
        assert_eq!(decode(tag(b"cdzs"), &[0u8; 3], 4096).unwrap_err().kind(), io::ErrorKind::Unsupported);
        // A huff stream whose trees have no codes (review round 2): an error, never a hunk of zeros.
        assert!(decode(tag(b"huff"), &[0x03, 0xff, 0x70], 4096).is_err());
    }

    #[test]
    fn track_lists_that_dont_fit_the_image_are_no_list() {
        let t = |number, frames, pregap| Track { number, kind: "MODE1_RAW".into(), start: 0, frames, pregap };
        let logical = 100 * CD_FRAME;
        assert_eq!(place(vec![t(2, 10, 0), t(1, 5, 0)], logical).iter().map(|t| (t.number, t.start)).collect::<Vec<_>>(), vec![(1, 0), (2, 8)]);
        assert!(place(vec![t(1, u64::MAX, 0)], logical).is_empty());
        assert!(place(vec![t(1, 1000, 0)], logical).is_empty());
        assert!(place(vec![t(1, 10, 11)], logical).is_empty());
        assert!(place(vec![t(1, 60, 0), t(2, 60, 0)], logical).is_empty(), "the second ends past the image");
        assert!(place(vec![t(1, 60, 0), t(2, 60, 0)], 119 * CD_FRAME).is_empty(), "its last frame missing");
        assert_eq!(place(vec![t(1, 60, 0), t(2, 58, 0)], 118 * CD_FRAME).len(), 2, "only the last track's padding may be missing");
        // XA tracks stored without sync and header: the data after the 8-byte subheader.
        assert_eq!(Track { kind: "MODE2_FORM_MIX".into(), ..t(1, 1, 0) }.data_at(), Some(8));
        assert_eq!(Track { kind: "MODE2_RAW".into(), ..t(1, 1, 0) }.data_at(), Some(24));
    }

    #[test]
    fn what_this_reader_cannot_unpack_is_an_error_never_wrong_bytes() {
        let sectors: Vec<Vec<u8>> = (0..4u8).map(|n| sector(n, true)).collect();
        let img = test_image(&[("MODE2_RAW", sectors)], Packing::Flac, false);
        let mut iso = Chd::open(Cursor::new(img)).unwrap().track_view(None).unwrap();
        let mut buf = [0u8; 16];
        assert_eq!(iso.read(&mut buf).unwrap_err().kind(), io::ErrorKind::Unsupported);
        // Not a CHD, an old version, a cut file.
        assert!(Chd::open(Cursor::new(vec![0u8; 200])).is_err());
        let mut v4 = test_image(&[("MODE1", vec![vec![0; CD_SECTOR]])], Packing::Plain, false);
        v4[12..16].copy_from_slice(&4u32.to_be_bytes());
        assert!(Chd::open(Cursor::new(v4)).is_err());
        let full = test_image(&[("MODE2_RAW", vec![sector(1, true); 20])], Packing::Deflate, false);
        assert!(Chd::open(Cursor::new(full[..full.len() - 3].to_vec())).is_err() || {
            let mut iso = Chd::open(Cursor::new(full[..full.len() - 3].to_vec())).unwrap().track_view(None).unwrap();
            let mut b = vec![0u8; 2048 * 20];
            iso.read_exact(&mut b).is_err() || b.chunks(2048).all(|s| s == sector(1, false))
        });
    }
}
