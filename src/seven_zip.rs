//! Reads one ROM out of a .7z, as `archive` does out of a .zip, for the cores that take ROM data but don't open archives
//! (the R36S's card comes with every GBA game as a 7z). The game is picked among the files the same way
//! (`archive::pick_name`: the one file of the system's extensions, readmes and pictures not counted), within the same
//! limits, and a 7z that is not to be played is refused with the same sentences (`archive::message`, `is_refusal`).
//!
//! LZMA, LZMA2 and PPMd with 7-Zip's filters, through sevenz-rust2 (pure Rust). A password, or another method (BZip2,
//! Deflate, Zstandard), is refused: "packed in a way pocket-core can't open". The header (at the end of the file, often
//! packed itself) names the files with their sizes and CRC-32s: `rom_crc` and `refusal_in` read only that. In a solid 7z
//! the files share one stream, so the bytes in front of the game are unpacked on the way to it (and not kept).

use std::io::{Read, Seek};
use std::path::Path;

use sevenz_rust2::{Archive, BlockDecoder, EncoderMethod, Error, Password};

use crate::archive::{message, MAX_ROM, MAX_ZIP};

/// The largest dictionary or model a 7z may ask for, in KiB: refused before it is allocated ("packed in a way pocket-core
/// can't open"). 7-Zip makes the dictionary no bigger than the files when they are smaller, so a game's is at most about
/// the game ([`MAX_ROM`]); 7-Zip's strongest setting asks for 64 MB.
const MEMORY_KB: usize = 256 << 10;
/// The same on a Pocket with about 1 GB and no swap (the H700s, the RK3326s, the Brick): 7-Zip's strongest setting and
/// a little over, so every 7z of one game still opens. 256 MiB there, beside the game's 64 MiB, the core and pocket-ui,
/// could end pocket-core for want of memory.
const SMALL_MEMORY_KB: usize = 80 << 10;
/// Below this much memory (`MemTotal`, KiB) a Pocket gets [`SMALL_MEMORY_KB`]: a 1 GB board shows about 0.9 GB.
const SMALL_DEVICE_KB: u64 = 1536 << 10;

/// The limit for a Pocket with `mem_total_kb` of memory; unknown: the larger one.
fn memory_limit_kb(mem_total_kb: Option<u64>) -> usize {
    match mem_total_kb {
        Some(total) if total < SMALL_DEVICE_KB => SMALL_MEMORY_KB,
        _ => MEMORY_KB,
    }
}

/// [`memory_limit_kb`] of this Pocket, from sysinfo(2) (what `/proc/meminfo` calls `MemTotal`), asked once.
fn memory_limit() -> usize {
    static LIMIT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| {
        // SAFETY: a plain C struct of numbers, all zero is a valid value.
        let mut info: libc::sysinfo = unsafe { std::mem::zeroed() };
        // SAFETY: sysinfo(2) fills the struct it is given and touches nothing else.
        let total = (unsafe { libc::sysinfo(&mut info) } == 0).then(|| info.totalram as u64 * info.mem_unit.max(1) as u64 / 1024);
        memory_limit_kb(total.filter(|kb| *kb > 0))
    })
}

/// The methods this reader unpacks (sevenz-rust2 without its default features, with PPMd).
const METHODS: [&[u8]; 13] = [
    EncoderMethod::ID_COPY,
    EncoderMethod::ID_LZMA,
    EncoderMethod::ID_LZMA2,
    EncoderMethod::ID_PPMD,
    EncoderMethod::ID_BCJ_X86,
    EncoderMethod::ID_BCJ_ARM,
    EncoderMethod::ID_BCJ_ARM64,
    EncoderMethod::ID_BCJ_ARM_THUMB,
    EncoderMethod::ID_BCJ_PPC,
    EncoderMethod::ID_BCJ_IA64,
    EncoderMethod::ID_BCJ_SPARC,
    EncoderMethod::ID_BCJ_RISCV,
    EncoderMethod::ID_DELTA,
];

/// Whether `path` is a 7z by its name: what `archive` hands over here.
pub fn is_7z(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("7z"))
}

/// What the player is told when the 7z could not be read: a refusal (`archive::is_refusal`) for a fault of the file, a
/// plain error for one of the card (it could not be read at all).
fn why(e: Error, name: &str) -> String {
    match e {
        Error::PasswordRequired | Error::MaybeBadPassword(_) => message("password", name),
        // Without sevenz-rust2's AES feature an encrypted 7z (also one with encrypted names) is an unknown method.
        Error::UnsupportedCompressionMethod(m) if m.contains("AES") => message("password", name),
        Error::UnsupportedCompressionMethod(_) | Error::Unsupported(_) | Error::ExternalUnsupported | Error::MaxMemLimited { .. } | Error::UnsupportedVersion { .. } => {
            message("packing", name)
        }
        Error::ChecksumVerificationFailed => message("checksum", name),
        Error::Io(e, _) | Error::FileOpen(e, _) => match e.get_ref().and_then(|inner| inner.downcast_ref::<Error>()) {
            Some(Error::ChecksumVerificationFailed) => message("checksum", name),
            _ if matches!(e.kind(), std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::InvalidData | std::io::ErrorKind::Other) => message("incomplete", name),
            _ => format!("{name}: {e}"),
        },
        // A bad signature (no 7z at all), a header that doesn't read as one, sizes that don't add up.
        _ => message("incomplete", name),
    }
}

/// The 7z's header: its files with their names, sizes and CRC-32s. Nothing of the files is unpacked.
fn header(f: &mut (impl Read + Seek)) -> Result<Archive, Error> {
    Archive::read_with_memory_limit(f, &Password::empty(), memory_limit())
}

/// The game among the 7z's files, by its place in `a.files` (`archive::pick_name`, as for a zip).
fn choose(a: &Archive, wanted: &[&str], name: &str) -> Result<usize, String> {
    // Anti-items (marks of deleted files in an update archive) are no files.
    let (at, names): (Vec<usize>, Vec<String>) = a
        .files
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.is_anti_item)
        .map(|(i, e)| {
            let n = e.name.replace('\\', "/");
            (i, if e.is_directory { format!("{n}/") } else { n })
        })
        .unzip();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    crate::archive::pick_name(&names, wanted, name).map(|i| at[i])
}

/// Whether this reader can unpack the file at `at`: every method of its stream is one of [`METHODS`]. True for a file
/// without a stream (an empty one).
fn unpacks(a: &Archive, at: usize) -> bool {
    let Some(block) = a.stream_map.file_block_index.get(at).copied().flatten() else { return true };
    a.blocks.get(block).is_some_and(|b| b.coders.iter().all(|c| METHODS.contains(&c.encoder_method_id())))
}

fn shown_name(path: &Path) -> &str {
    path.file_name().and_then(|n| n.to_str()).unwrap_or("The 7z file")
}

/// The ROM inside the 7z at `path` (`archive::extract_rom` for a 7z): its name inside the archive (without folders) and
/// its bytes, checked against the CRC-32 the 7z states. Refused with a sentence for the player (`archive::is_refusal`):
/// several games or none, a password, a method this reader lacks, a damaged or cut-off file.
pub fn extract_rom(path: &Path, wanted: &[&str]) -> Result<(String, Vec<u8>), String> {
    extract_rom_within(path, wanted, memory_limit())
}

/// [`extract_rom`] with at most `memory_kb` for the dictionary or model ([`memory_limit_kb`]).
fn extract_rom_within(path: &Path, wanted: &[&str], memory_kb: usize) -> Result<(String, Vec<u8>), String> {
    let name = shown_name(path);
    // Check archive size directly on the opened handle before reading the 7z header.
    let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    crate::archive::check_file_size(&f, path, MAX_ZIP)?;
    let a = header(&mut f).map_err(|e| why(e, name))?;
    if a.files.len() > crate::archive::MAX_ENTRIES {
        return Err("the zip's directory is too big".into());
    }
    let at = choose(&a, wanted, name)?;
    let entry = &a.files[at];
    if a.is_file_encrypted(at) {
        return Err(message("password", name));
    }
    if !unpacks(&a, at) {
        return Err(message("packing", name));
    }
    if entry.size > MAX_ROM as u64 {
        return Err(format!("{} is too big to unpack", entry.name));
    }
    let file_name = entry.name.rsplit(['/', '\\']).next().unwrap_or(&entry.name).to_string();
    let Some(block) = a.stream_map.file_block_index[at] else {
        // An empty file: no stream to unpack. The core says what it makes of it, as for an empty file in a zip.
        return Ok((file_name, Vec::new()));
    };
    // Only the game's block is unpacked, up to the game; the files before it in a solid block are read and dropped.
    let mut got: Option<Result<Vec<u8>, String>> = None;
    let no_password = Password::empty();
    let decoder = BlockDecoder::new_with_memory_limit(1, memory_kb, block, &a, &no_password, &mut f);
    let walked = decoder.for_each_entries(&mut |e, r| {
        if !std::ptr::eq(e, entry) {
            return Ok(true);
        }
        let mut data = Vec::new();
        got = Some(match data.try_reserve_exact(e.size as usize) {
            Err(_) => Err(format!("{} is too big to unpack", e.name)),
            // Reading to its end makes the reader check the CRC-32 (an error if it doesn't match).
            Ok(()) => (&mut *r).take(MAX_ROM as u64 + 1).read_to_end(&mut data).map(|_| data).map_err(|err| why(Error::from(err), name)),
        });
        Ok(false)
    });
    let data = match (got, walked) {
        (Some(result), _) => result?,
        (None, Err(e)) => return Err(why(e, name)),
        (None, Ok(_)) => return Err(message("incomplete", name)),
    };
    if data.len() as u64 != entry.size || (entry.has_crc && crc32fast::hash(&data) != entry.crc as u32) {
        return Err(message("checksum", name));
    }
    Ok((file_name, data))
}

/// The CRC-32 and unpacked size of the game in the 7z at `path` as its header states them (`archive::rom_crc` for a 7z):
/// nothing is unpacked. None when `extract_rom` would refuse it for its files (several games, none) or the header doesn't
/// read, or states no CRC.
pub fn rom_crc(path: &Path, wanted: &[&str]) -> Option<(u32, u64)> {
    rom_crc_in(&mut crate::background_io::open(path).ok()?, wanted)
}

pub(crate) fn rom_crc_in(file: &mut (impl Read + Seek), wanted: &[&str]) -> Option<(u32, u64)> {
    let a = header(file).ok()?;
    let e = &a.files[choose(&a, wanted, "").ok()?];
    e.has_crc.then_some((e.crc as u32, e.size))
}

/// The sentence the 7z would be refused with, from its header alone (`archive::refusal_in` for a 7z; the Game check):
/// the game inside is not unpacked. With `only_cut_off` just a damaged or cut-off file counts. None: nothing against it,
/// or the file could not be read (the card, not the 7z).
pub fn refusal_in(f: &mut (impl Read + Seek), name: &str, wanted: &[&str], only_cut_off: bool) -> Option<String> {
    let a = match header(f) {
        Ok(a) => a,
        Err(e) => {
            let said = why(e, name);
            let damaged = said == message("incomplete", name);
            return (crate::archive::is_refusal(&said) && (damaged || !only_cut_off)).then_some(said);
        }
    };
    if only_cut_off {
        return None;
    }
    let at = match choose(&a, wanted, name) {
        Ok(at) => at,
        Err(why) => return Some(why),
    };
    if a.is_file_encrypted(at) {
        return Some(message("password", name));
    }
    (!unpacks(&a, at)).then(|| message("packing", name))
}

/// Hard cap on blocks in a 7z archive inspected by [`selected_entry_matches`].
pub(crate) const MAX_STREAM_BLOCKS: usize = 1024;

/// `Read + Seek` wrapper enforcing a shared compressed-input byte budget across header and block reads.
struct BudgetReader<'a, R> {
    inner: R,
    left: &'a std::cell::Cell<u64>,
    exhausted: &'a std::cell::Cell<bool>,
}

impl<R: Read> Read for BudgetReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let left = self.left.get();
        if left == 0 {
            let mut probe = [0u8; 1];
            return match self.inner.read(&mut probe)? {
                0 => Ok(0),
                _ => {
                    self.exhausted.set(true);
                    Err(std::io::Error::from(std::io::ErrorKind::InvalidData))
                }
            };
        }
        let max = buf.len().min(left as usize);
        let n = self.inner.read(&mut buf[..max])?;
        self.left.set(left - n as u64);
        Ok(n)
    }
}

impl<R: Seek> Seek for BudgetReader<'_, R> {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// One-time O(N) index of a 7z archive's block-to-entry mapping and entry pointers, avoiding O(N*M) scans.
struct BlockIndex {
    block_files: Vec<Vec<usize>>,
    ptr_to_index: std::collections::HashMap<usize, usize>,
}

impl BlockIndex {
    fn build(a: &Archive) -> Self {
        let mut block_files = vec![Vec::new(); a.blocks.len()];
        let mut ptr_to_index = std::collections::HashMap::with_capacity(a.files.len());
        for (i, e) in a.files.iter().enumerate() {
            ptr_to_index.insert(std::ptr::from_ref(e) as usize, i);
            if let Some(block) = a.stream_map.file_block_index.get(i).copied().flatten() {
                if let Some(files) = block_files.get_mut(block) {
                    files.push(i);
                }
            }
        }
        Self { block_files, ptr_to_index }
    }

    /// Declared uncompressed bytes in `block` up to and including `target_idx`.
    fn prefix_bytes(&self, a: &Archive, block: usize, target_idx: usize) -> Option<u64> {
        let files = self.block_files.get(block)?;
        let mut sum = 0u64;
        for &i in files {
            sum = sum.saturating_add(a.files[i].size);
            if i == target_idx {
                return Some(sum);
            }
        }
        None
    }

    fn index_of<T>(&self, entry: &T) -> Option<usize> {
        self.ptr_to_index.get(&(std::ptr::from_ref(entry) as usize)).copied()
    }
}

/// Streams only the single ROM entry that [`extract_rom`] would select for `wanted` inside a `.7z` archive,
/// enforcing a shared compressed-input and decompressed-output byte budget up to `max_bytes`, entry/block caps,
/// and `memory_limit()`. Never loads an entry into memory; returns `true` only when the selected entry ends with
/// intact size and CRC-32 and `done` returns `true`.
pub fn selected_entry_matches<S>(
    path: &Path,
    wanted: &[&str],
    max_bytes: u64,
    mut make: impl FnMut() -> S,
    mut feed: impl FnMut(&mut S, &[u8]),
    mut done: impl FnMut(S) -> bool,
) -> bool {
    let Ok(f) = std::fs::File::open(path) else { return false };
    let mem = memory_limit();
    let input_left = std::cell::Cell::new(max_bytes);
    let input_exhausted = std::cell::Cell::new(false);
    let mut reader = BudgetReader { inner: f, left: &input_left, exhausted: &input_exhausted };
    let Ok(a) = Archive::read_with_memory_limit(&mut reader, &Password::empty(), mem) else { return false };
    if input_exhausted.get() || a.files.len() > crate::archive::MAX_STREAM_ENTRIES || a.blocks.len() > MAX_STREAM_BLOCKS {
        return false;
    }
    let Ok(at) = choose(&a, wanted, "") else { return false };
    let entry = &a.files[at];
    if entry.is_directory || entry.is_anti_item || entry.size > max_bytes || a.is_file_encrypted(at) || !unpacks(&a, at) {
        return false;
    }
    let Some(block) = a.stream_map.file_block_index.get(at).copied().flatten() else {
        return entry.size == 0 && done(make());
    };
    let index = BlockIndex::build(&a);
    let mut output_left = max_bytes;
    let Some(prefix) = index.prefix_bytes(&a, block, at) else { return false };
    if prefix > output_left {
        return false;
    }
    let no_password = Password::empty();
    let mut buf = vec![0u8; 64 << 10];
    let mut matched = false;
    let mut seen_entries = 0usize;
    let decoder = BlockDecoder::new_with_memory_limit(1, mem, block, &a, &no_password, &mut reader);
    let _ = decoder.for_each_entries(&mut |e, r| {
        seen_entries += 1;
        if seen_entries > crate::archive::MAX_STREAM_ENTRIES || input_exhausted.get() {
            return Ok(false);
        }
        let Some(idx) = index.index_of(e) else { return Ok(false) };
        let is_target = idx == at;
        if e.size > output_left {
            return Ok(false);
        }
        let limit = e.size.min(output_left);
        let mut state = is_target.then(&mut make);
        let mut crc = crc32fast::Hasher::new();
        let mut total = 0u64;
        let mut ok = true;
        loop {
            let n = match r.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => {
                    ok = false;
                    break;
                }
            };
            if input_exhausted.get() {
                ok = false;
                break;
            }
            total = total.saturating_add(n as u64);
            if n as u64 > output_left || total > limit {
                output_left = 0;
                ok = false;
                break;
            }
            output_left -= n as u64;
            if let Some(s) = state.as_mut() {
                let chunk = &buf[..n];
                crc.update(chunk);
                feed(s, chunk);
            }
        }
        if !ok || input_exhausted.get() {
            return Ok(false);
        }
        if let Some(s) = state {
            if total == e.size && (!e.has_crc || crc.finalize() == e.crc as u32) && done(s) {
                matched = true;
            }
            return Ok(false);
        }
        Ok(output_left > 0)
    });
    matched && !input_exhausted.get()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::archive::is_refusal;
    use crate::testutil::TestDir;

    fn write_7z_u64(out: &mut Vec<u8>, val: u64) {
        let mut mask = 0x80u8;
        let mut extra = 0usize;
        for i in 0..8 {
            if val < (1u64 << (7 * (i + 1))) {
                extra = i;
                break;
            }
            mask = (mask >> 1) | 0x80;
            extra = i + 1;
        }
        if extra == 0 {
            out.push(val as u8);
        } else if extra == 8 {
            out.push(0xFF);
            out.extend_from_slice(&val.to_le_bytes());
        } else {
            let first_mask = 0xFFu8 << (8 - extra);
            out.push(first_mask | ((val >> (8 * extra)) as u8));
            out.extend_from_slice(&val.to_le_bytes()[..extra]);
        }
    }

    /// Builds a valid uncompressed (Copy-method) `.7z` archive in memory for tests.
    /// `solid = true` packs all non-empty entries into one solid block; `solid = false` puts each non-empty entry in its own block.
    pub(crate) fn copy_7z(files: &[(&str, &[u8])], solid: bool) -> Vec<u8> {
        let mut packed = Vec::new();
        let non_empty: Vec<usize> = files.iter().enumerate().filter(|(_, (_, d))| !d.is_empty()).map(|(i, _)| i).collect();
        for &i in &non_empty {
            packed.extend_from_slice(files[i].1);
        }

        let mut header = Vec::new();
        header.push(0x01); // kHeader
        if !non_empty.is_empty() {
            let groups: Vec<Vec<usize>> = if solid {
                vec![non_empty.clone()]
            } else {
                non_empty.iter().map(|&i| vec![i]).collect()
            };
            header.push(0x04); // kMainStreamsInfo

            // kPackInfo
            header.push(0x06);
            write_7z_u64(&mut header, 0); // PackPos
            write_7z_u64(&mut header, groups.len() as u64); // NumPackStreams
            header.push(0x09); // kSize
            for g in &groups {
                let sz: u64 = g.iter().map(|&i| files[i].1.len() as u64).sum();
                write_7z_u64(&mut header, sz);
            }
            header.push(0x00); // kEnd PackInfo

            // kUnPackInfo
            header.push(0x07);
            header.push(0x0B); // kFolder
            write_7z_u64(&mut header, groups.len() as u64);
            header.push(0x00); // External = 0
            for _ in &groups {
                write_7z_u64(&mut header, 1); // NumCoders = 1
                header.push(0x01); // CodecIdSize = 1, simple coder, no properties
                header.push(0x00); // MethodID = Copy (0x00)
            }
            header.push(0x0C); // kCodersUnPackSize
            for g in &groups {
                let sz: u64 = g.iter().map(|&i| files[i].1.len() as u64).sum();
                write_7z_u64(&mut header, sz);
            }
            header.push(0x00); // kEnd UnPackInfo

            // kSubStreamsInfo
            header.push(0x08);
            if groups.iter().any(|g| g.len() != 1) {
                header.push(0x0D); // kNumUnPackStream
                for g in &groups {
                    write_7z_u64(&mut header, g.len() as u64);
                }
                header.push(0x09); // kSize (first n-1 streams per folder)
                for g in &groups {
                    for &i in g.iter().take(g.len().saturating_sub(1)) {
                        write_7z_u64(&mut header, files[i].1.len() as u64);
                    }
                }
            }
            header.push(0x0A); // kCRC
            header.push(0x01); // AllAreDefined = 1
            for g in &groups {
                for &i in g {
                    header.extend_from_slice(&crc32fast::hash(files[i].1).to_le_bytes());
                }
            }
            header.push(0x00); // kEnd SubStreamsInfo
            header.push(0x00); // kEnd MainStreamsInfo
        }

        // kFilesInfo
        header.push(0x05);
        write_7z_u64(&mut header, files.len() as u64);
        if non_empty.len() != files.len() {
            let mut bits = vec![0u8; files.len().div_ceil(8)];
            for (idx, (_, d)) in files.iter().enumerate() {
                if d.is_empty() {
                    bits[idx / 8] |= 1 << (7 - (idx % 8));
                }
            }
            header.push(0x0E); // kEmptyStream
            write_7z_u64(&mut header, bits.len() as u64);
            header.extend_from_slice(&bits);
        }
        let mut names = vec![0x00u8]; // External = 0
        for (name, _) in files {
            for u in name.encode_utf16() {
                names.extend_from_slice(&u.to_le_bytes());
            }
            names.extend_from_slice(&[0, 0]);
        }
        header.push(0x11); // kName
        write_7z_u64(&mut header, names.len() as u64);
        header.extend_from_slice(&names);
        header.push(0x00); // kEnd FilesInfo
        header.push(0x00); // kEnd Header

        let mut start_header = Vec::with_capacity(20);
        start_header.extend_from_slice(&(packed.len() as u64).to_le_bytes());
        start_header.extend_from_slice(&(header.len() as u64).to_le_bytes());
        start_header.extend_from_slice(&crc32fast::hash(&header).to_le_bytes());

        let mut out = Vec::with_capacity(32 + packed.len() + header.len());
        out.extend_from_slice(b"7z\xBC\xAF\x27\x1C\x00\x04");
        out.extend_from_slice(&crc32fast::hash(&start_header).to_le_bytes());
        out.extend_from_slice(&start_header);
        out.extend_from_slice(&packed);
        out.extend_from_slice(&header);
        out
    }

    /// The "game" of testdata/7z (make.sh): a pattern, no real ROM.
    fn fake_rom() -> Vec<u8> {
        (0..4096u32).map(|i| ((i * 31 + i / 7) & 255) as u8).collect()
    }

    /// The test 7z `file` of testdata/7z, written into `d` under `as_name`.
    fn put(d: &TestDir, file: &str, as_name: &str) -> std::path::PathBuf {
        let bytes = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/7z").join(file)).unwrap();
        let p = d.join(as_name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn the_game_comes_out_of_a_solid_7z_past_the_readme_and_of_one_stream_per_file() {
        let d = TestDir::new("7z-game");
        for file in ["game.7z", "separate.7z"] {
            let p = put(&d, file, file);
            let (name, data) = extract_rom(&p, &["gba"]).unwrap_or_else(|e| panic!("{file}: {e}"));
            assert_eq!(name, "Pocket Demo (World).gba", "{file}");
            assert!(data == fake_rom(), "{file}: the game's bytes");
            // No list of extensions (achievements): the one file that is no readme.
            assert_eq!(extract_rom(&p, &[]).unwrap().0, "Pocket Demo (World).gba", "{file}");
        }
    }

    #[test]
    fn lzma_and_ppmd_open_too() {
        let d = TestDir::new("7z-methods");
        for file in ["lzma.7z", "ppmd.7z"] {
            let (name, data) = extract_rom(&put(&d, file, file), &["gba"]).unwrap_or_else(|e| panic!("{file}: {e}"));
            assert_eq!((name.as_str(), data == fake_rom()), ("Demo.gba", true), "{file}");
        }
    }

    #[test]
    fn several_games_no_game_a_password_and_other_packing_are_refused_as_a_zips() {
        let d = TestDir::new("7z-refusals");
        let said = |file: &str| extract_rom(&put(&d, file, file), &["gba"]).unwrap_err();
        for (file, starts) in [
            ("two.7z", "two.7z holds 2 game files."),
            ("text.7z", "There is no game file in text.7z."),
            ("locked.7z", "locked.7z is password-protected"),
            ("locked-names.7z", "locked-names.7z is password-protected"),
            ("bzip2.7z", "bzip2.7z is packed in a way pocket-core can't open."),
        ] {
            let m = said(file);
            assert!(m.starts_with(starts) && is_refusal(&m), "{file}: {m}");
        }
    }

    #[test]
    fn a_damaged_or_cut_off_7z_is_refused_and_a_big_game_is_not_unpacked() {
        let d = TestDir::new("7z-damaged");
        let good = std::fs::read(put(&d, "game.7z", "game.7z")).unwrap();
        // A byte of the packed stream (after the 32-byte signature header) changed.
        let mut bad = good.clone();
        bad[40] ^= 0x55;
        std::fs::write(d.join("Bad.7z"), &bad).unwrap();
        let m = extract_rom(&d.join("Bad.7z"), &["gba"]).unwrap_err();
        assert!(m.starts_with("Bad.7z is damaged") && is_refusal(&m), "{m}");
        // A copy that stopped on the way: the header at the end is missing.
        std::fs::write(d.join("Cut.7z"), &good[..good.len() / 2]).unwrap();
        let m = extract_rom(&d.join("Cut.7z"), &["gba"]).unwrap_err();
        assert_eq!(m, message("incomplete", "Cut.7z"));
        // 65 MB unpacked: over MAX_ROM, said before anything is unpacked; not a refusal (RetroArch may still take it).
        let m = extract_rom(&put(&d, "big.7z", "big.7z"), &["gba"]).unwrap_err();
        assert_eq!(m, "Big.gba is too big to unpack");
        assert!(!is_refusal(&m));
        // A file over MAX_ZIP is not opened at all.
        let huge = d.join("Huge.7z");
        std::fs::File::create(&huge).unwrap().set_len(MAX_ZIP + 1).unwrap();
        assert!(extract_rom(&huge, &["gba"]).unwrap_err().starts_with("Huge.7z is too big to load"));
    }

    /// 21.11.2026: a 7z could ask for 256 MiB of dictionary on every Pocket, also on the 1 GB ones without swap,
    /// beside the game's 64 MiB, the core and pocket-ui. There it is 80 MiB now (7-Zip's strongest setting and a little
    /// over); a Pocket with more memory keeps 256 MiB, and every 7z of the test set opens on both.
    #[test]
    fn a_pocket_with_1_gb_refuses_a_7z_that_asks_for_too_much_memory_and_opens_the_rest() {
        let gb = |n: f64| Some((n * (1 << 20) as f64) as u64);
        // MemTotal of a 1 GB board (H700, RK3326, Brick), of the Mini V2 and of a desktop; and none (unknown).
        let small = memory_limit_kb(gb(0.95));
        assert_eq!(small, SMALL_MEMORY_KB);
        assert!(small >= (64 << 10) + 1024, "7-Zip's strongest setting (a 64 MB dictionary) must still open");
        for big in [gb(3.6), gb(15.5), None] {
            assert_eq!(memory_limit_kb(big), MEMORY_KB);
        }
        let d = TestDir::new("7z-memory");
        let p = put(&d, "big-dictionary.7z", "big-dictionary.7z");
        let m = extract_rom_within(&p, &["gba"], small).unwrap_err();
        assert_eq!(m, message("packing", "big-dictionary.7z"), "a 128 MiB dictionary on a 1 GB Pocket");
        let (name, data) = extract_rom_within(&p, &["gba"], MEMORY_KB).unwrap();
        assert_eq!((name.as_str(), data == fake_rom()), ("Demo.gba", true), "the same file where there is memory for it");
        for file in ["game.7z", "separate.7z", "lzma.7z", "ppmd.7z"] {
            assert!(extract_rom_within(&put(&d, file, file), &["gba"], small).is_ok(), "{file} on a 1 GB Pocket");
        }
    }

    #[test]
    fn the_crc_comes_from_the_header_and_only_for_one_game() {
        let d = TestDir::new("7z-crc");
        let rom = fake_rom();
        assert_eq!(rom_crc(&put(&d, "game.7z", "game.7z"), &["gba"]), Some((crc32fast::hash(&rom), rom.len() as u64)));
        assert_eq!(rom_crc(&put(&d, "separate.7z", "separate.7z"), &[]), Some((crc32fast::hash(&rom), rom.len() as u64)));
        assert_eq!(rom_crc(&put(&d, "two.7z", "two.7z"), &["gba"]), None);
        assert_eq!(rom_crc(&d.join("missing.7z"), &["gba"]), None);
    }

    #[test]
    fn the_game_check_sees_the_refusals_from_the_header() {
        let d = TestDir::new("7z-check");
        let check = |file: &str, only_cut_off: bool| {
            let p = put(&d, file, file);
            refusal_in(&mut std::fs::File::open(&p).unwrap(), file, &["gba"], only_cut_off)
        };
        assert_eq!(check("game.7z", false), None);
        assert_eq!(check("ppmd.7z", false), None);
        assert_eq!(check("two.7z", false).as_deref(), Some(message("several", "two.7z").as_str()));
        assert_eq!(check("locked.7z", false).as_deref(), Some(message("password", "locked.7z").as_str()));
        assert_eq!(check("locked-names.7z", false).as_deref(), Some(message("password", "locked-names.7z").as_str()));
        assert_eq!(check("bzip2.7z", false).as_deref(), Some(message("packing", "bzip2.7z").as_str()));
        // An arcade set is many files by design: only a cut-off file counts there.
        assert_eq!(check("two.7z", true), None);
        let good = std::fs::read(d.join("game.7z")).unwrap();
        let mut cut = std::io::Cursor::new(good[..good.len() / 2].to_vec());
        assert_eq!(refusal_in(&mut cut, "Cut.7z", &["gba"], true), Some(message("incomplete", "Cut.7z")));
    }

    #[test]
    fn selected_entry_matches_enforces_selection_budgets_and_many_small_entries() {
        let d = TestDir::new("7z-selected-budget");

        // 1. Multi-file 7z: core picks Hack.gba (wrong hash); Stock.bin has matching hash -> MUST NOT match.
        let hack = b"HACKED-GBA-ROM";
        let stock = b"STOCK-GBA-ROM!";
        let stock_md5 = crate::md5::hex(stock);
        let multi_path = d.join("multi.7z");
        std::fs::write(&multi_path, copy_7z(&[("Hack.gba", hack), ("Stock.bin", stock)], true)).unwrap();
        assert_eq!(extract_rom(&multi_path, &["gba"]).unwrap().0, "Hack.gba");
        assert!(
            !selected_entry_matches(
                &multi_path,
                &["gba"],
                1 << 20,
                crate::md5::Md5::default,
                |m, c| m.update(c),
                |m| m.finish_hex() == stock_md5,
            ),
            "unselected Stock.bin must never match when Hack.gba is what launch picks",
        );

        // 2. Many small entries in separate blocks (within cap): one-time BlockIndex resolves cleanly and fast.
        let rom = b"REAL-GBA-ROM-CONTENT";
        let rom_md5 = crate::md5::hex(rom);
        let names_500: Vec<String> = (0..500).map(|i| format!("docs/note-{i:04}.txt")).collect();
        let mut entries_500: Vec<(&str, &[u8])> = names_500.iter().map(|s| (s.as_str(), &b"tiny"[..])).collect();
        entries_500.push(("Game.gba", rom));
        let many_blocks_path = d.join("many-blocks.7z");
        std::fs::write(&many_blocks_path, copy_7z(&entries_500, false)).unwrap();
        assert!(selected_entry_matches(
            &many_blocks_path,
            &["gba"],
            256 << 10,
            crate::md5::Md5::default,
            |m, c| m.update(c),
            |m| m.finish_hex() == rom_md5,
        ));

        // 3. Exceeding MAX_STREAM_ENTRIES / MAX_STREAM_BLOCKS is rejected cleanly.
        let names_over: Vec<String> = (0..crate::archive::MAX_STREAM_ENTRIES).map(|i| format!("docs/n-{i:04}.txt")).collect();
        let mut entries_over: Vec<(&str, &[u8])> = names_over.iter().map(|s| (s.as_str(), &b"x"[..])).collect();
        entries_over.push(("Game.gba", rom));
        let over_path = d.join("too-many-entries.7z");
        std::fs::write(&over_path, copy_7z(&entries_over, false)).unwrap();
        assert!(
            !selected_entry_matches(
                &over_path,
                &["gba"],
                1 << 20,
                crate::md5::Md5::default,
                |m, c| m.update(c),
                |m| m.finish_hex() == rom_md5,
            ),
            "7z exceeding entry/block caps must be rejected",
        );

        // 4. Shared output budget across a solid block: preceding clutter bytes + ROM exceeding max_bytes is rejected.
        let padding = vec![b'P'; 8192];
        let solid_budget_path = d.join("solid-budget.7z");
        std::fs::write(&solid_budget_path, copy_7z(&[("readme.txt", &padding), ("Game.gba", rom)], true)).unwrap();
        assert!(
            !selected_entry_matches(
                &solid_budget_path,
                &["gba"],
                4096,
                crate::md5::Md5::default,
                |m, c| m.update(c),
                |m| m.finish_hex() == rom_md5,
            ),
            "solid block whose prefix + ROM exceeds output budget must be rejected",
        );
        assert!(selected_entry_matches(
            &solid_budget_path,
            &["gba"],
            64 << 10,
            crate::md5::Md5::default,
            |m, c| m.update(c),
            |m| m.finish_hex() == rom_md5,
        ));
    }
}
