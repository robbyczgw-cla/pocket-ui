//! Reads one ROM out of a .zip for cores that leave archive extraction to the frontend.
//! The caller can pass the extracted ROM in memory or stage it for a file-based core. Stored and deflated
//! entries; no ZIP64, no encryption. A .7z is read the same way by `seven_zip` (`extract_rom`, `rom_crc`, `refusal_in`
//! hand it over by its name).
//!
//! Which entry is the game is not decided by archive order: one file of the system's extensions is the game, and
//! readmes, pictures and checksum files next to it do not count; two or more candidates are refused. The unpacked
//! bytes are checked against the entry's CRC-32. These refusals (`is_refusal`) are plain sentences for the player, who
//! sees them where a game that did not start is shown (`notice`); RetroArch is not tried after them, it would only
//! pick by archive order or play a damaged file (`fallback::should_retry`).
//!
//! `rom_crc` reads only the directory at the end of a zip: the game's CRC-32 as the zip states it, for recognising the
//! game by its checksum (`rom_id`) without unpacking it.

use std::path::Path;

/// Largest ROM we unpack into memory.
pub(crate) const MAX_ROM: usize = 64 << 20;
/// Largest zip read into memory to unpack it: the ROM inside is at most [`MAX_ROM`]; this leaves room for a manual or
/// pictures beside it. Checked on the opened file handle before reading.
pub const MAX_ZIP: u64 = 128 << 20;
/// Largest game file a core that takes the game in memory gets (the largest cartridges, a Nintendo DS card, are 512 MB);
/// also checked before reading. Cores that read the file themselves (`need_fullpath`: discs) are not bounded here.
pub const MAX_IN_MEMORY: u64 = 512 << 20;
/// Hard cap on archive entries in launch extraction and streaming hash checks so a zip/7z full of tiny entries never stalls.
pub(crate) const MAX_ENTRIES: usize = 1024;

fn format_too_big(path: &Path, len: u64, max: u64) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    format!("{name} is too big to load ({} MB; at most {} MB)", len >> 20, max >> 20)
}

/// Checks an opened file handle's length against `max`, avoiding a path-to-open TOCTOU race.
pub(crate) fn check_file_size(file: &std::fs::File, path: &Path, max: u64) -> Result<u64, String> {
    let len = file.metadata().map_err(|e| format!("{}: {e}", path.display()))?.len();
    if len > max {
        return Err(format_too_big(path, len, max));
    }
    Ok(len)
}

/// The whole of `path`, refused on the opened handle when it is larger than `max` bytes.
pub fn read_bounded(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    check_file_size(&file, path, max)?;
    let mut out = Vec::new();
    (&mut file)
        .take(max.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if out.len() as u64 > max {
        return Err(format_too_big(path, out.len() as u64, max));
    }
    Ok(out)
}

/// The archive type of `path` by its name, "zip" or "7z", when pocket-core unpacks the game out of it for a core that
/// doesn't open that type itself (`extract_rom`); None for any other file.
pub fn archive_type(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?;
    ["zip", "7z"].into_iter().find(|t| ext.eq_ignore_ascii_case(t))
}

fn le16(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?) as usize)
}

fn le32(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

struct Entry {
    name: String,
    flags: usize,
    method: usize,
    crc: u32,
    csize: usize,
    usize: usize,
    local: usize,
    unix_mode: usize,
}

/// The end-of-central-directory record in `tail` (the last bytes of a zip): how many entries the directory has, where
/// it starts in the file and how long it is.
fn end_record(tail: &[u8]) -> Result<(usize, usize, usize), String> {
    let bad = || "not a valid zip file".to_string();
    let eocd = find_end(tail).ok_or_else(bad)?;
    Ok((le16(tail, eocd + 10).ok_or_else(bad)?, le32(tail, eocd + 16).ok_or_else(bad)?, le32(tail, eocd + 12).ok_or_else(bad)?))
}

/// Where the end-of-central-directory record is: the last 22+ bytes, signature PK\5\6. None for a file that was cut
/// off on the way (a copy or a download that stopped) or is no zip at all.
fn find_end(tail: &[u8]) -> Option<usize> {
    let from = tail.len().saturating_sub(22 + 65535);
    (from..tail.len().saturating_sub(21)).rev().find(|&i| tail[i..].starts_with(b"PK\x05\x06"))
}

/// The `count` entries of a central directory; `z` starts at its first entry.
fn directory(z: &[u8], count: usize) -> Result<Vec<Entry>, String> {
    let bad = || "not a valid zip file".to_string();
    let mut at = 0;
    let mut out = Vec::new();
    for _ in 0..count {
        if !z.get(at..).is_some_and(|s| s.starts_with(b"PK\x01\x02")) {
            return Err(bad());
        }
        let (name_len, extra, comment) = (
            le16(z, at + 28).ok_or_else(bad)?,
            le16(z, at + 30).ok_or_else(bad)?,
            le16(z, at + 32).ok_or_else(bad)?,
        );
        let name = String::from_utf8_lossy(z.get(at + 46..at + 46 + name_len).ok_or_else(bad)?).into_owned();
        out.push(Entry {
            name,
            flags: le16(z, at + 8).ok_or_else(bad)?,
            method: le16(z, at + 10).ok_or_else(bad)?,
            crc: le32(z, at + 16).ok_or_else(bad)? as u32,
            csize: le32(z, at + 20).ok_or_else(bad)?,
            usize: le32(z, at + 24).ok_or_else(bad)?,
            local: le32(z, at + 42).ok_or_else(bad)?,
            unix_mode: le32(z, at + 38).ok_or_else(bad)? >> 16,
        });
        at += 46 + name_len + extra + comment;
    }
    Ok(out)
}

fn entries(z: &[u8]) -> Result<Vec<Entry>, String> {
    let (count, at, _) = end_record(z)?;
    directory(z.get(at..).ok_or_else(|| "not a valid zip file".to_string())?, count)
}

/// What follows the first sentence of each refusal: what the player can do about it.
const ADVICE: [&str; 5] = [
    "Unpack it on a computer and keep only the one you want.",
    "Unpack it on a computer and copy the game file itself.",
    "Pack it again as a normal zip file, or copy the game file itself.",
    "Copy the file to the SD card again.",
    "Check that it is the right file.",
];

/// A refusal: `what` happened to the zip, then the matching advice.
fn refusal(what: String, advice: usize) -> String {
    format!("{what} {}", ADVICE[advice])
}

/// The refusals' sentences, by name: `extract_rom` returns them, and the snapshots (`notice:<kind>`) show them.
pub fn message(kind: &str, zip_name: &str) -> String {
    match kind {
        "several" => refusal(format!("{zip_name} holds 2 game files."), 0),
        "password" => refusal(format!("{zip_name} is password-protected, and pocket-core can't open it."), 1),
        "packing" => refusal(format!("{zip_name} is packed in a way pocket-core can't open."), 2),
        "checksum" => refusal(format!("{zip_name} is damaged: the game inside doesn't match its checksum."), 3),
        "incomplete" => refusal(format!("{zip_name} is damaged or not complete."), 3),
        "empty" => refusal(format!("{zip_name} is empty."), 4),
        _ => refusal(format!("There is no game file in {zip_name}."), 4),
    }
}

/// Whether `message` (from `extract_rom`) is one of its refusals: the zip was read and is not to be played, so
/// another emulator would not do better.
pub fn is_refusal(message: &str) -> bool {
    ADVICE.iter().any(|a| message.ends_with(a))
}

/// What other systems leave in a zip next to the files: never the game, whatever the extension ("._Sonic.md").
pub(crate) fn is_junk(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path);
    path.starts_with("__MACOSX/")
        || file.starts_with("._")
        || ["Thumbs.db", ".DS_Store", "desktop.ini"].iter().any(|n| file.eq_ignore_ascii_case(n))
}

/// Files in a zip that are not the game unless the core's list names their extension: texts, pictures, checksums.
pub(crate) fn is_clutter(ext: &str) -> bool {
    [
        "txt", "nfo", "diz", "doc", "rtf", "pdf", "jpg", "jpeg", "png", "gif", "bmp", "url", "htm", "html", "xml", "ini", "sfv", "md5", "sha1", "crc", "log", "lnk",
    ]
    .contains(&ext)
}

/// The game among a zip's entries: the one file whose extension is in `wanted`, else the one file that is not a readme,
/// picture or checksum; a refusal for the player otherwise (`extract_rom`).
fn pick<'a>(list: &'a [Entry], wanted: &[&str], zip_name: &str) -> Result<&'a Entry, String> {
    let names: Vec<&str> = list.iter().map(|e| e.name.as_str()).collect();
    pick_name(&names, wanted, zip_name).map(|i| &list[i])
}

/// `pick` over an archive's entry names (folders end in '/'): the game's place in `names`. Also the 7z's (`seven_zip`).
pub(crate) fn pick_name(names: &[&str], wanted: &[&str], zip_name: &str) -> Result<usize, String> {
    let ext_of = |n: &str| {
        Path::new(n)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default()
    };
    let files: Vec<usize> = (0..names.len()).filter(|&i| !names[i].ends_with('/') && !is_junk(names[i])).collect();
    let mut candidates: Vec<usize> = files.iter().copied().filter(|&i| wanted.contains(&ext_of(names[i]).as_str())).collect();
    if candidates.is_empty() {
        candidates = files.iter().copied().filter(|&i| !is_clutter(&ext_of(names[i]))).collect();
    }
    match candidates[..] {
        [] if files.is_empty() => Err(message("empty", zip_name)),
        [] => Err(message("none", zip_name)),
        [i] => Ok(i),
        _ => Err(refusal(format!("{zip_name} holds {} game files.", candidates.len()), 0)),
    }
}

/// The largest central directory `rom_crc` reads (a zip of one game has a few hundred bytes of it).
const MAX_DIRECTORY: usize = 4 << 20;

/// The CRC-32 and unpacked size of the game in `zip_path` as the zip's own directory states them, read from the end
/// of the file: nothing is unpacked, so a 30 MB zip costs one or two small reads (`rom_id`). The game is the entry
/// `extract_rom` would take; None when it would refuse (several games, no game) or the file is no zip it can read.
pub fn rom_crc(zip_path: &Path, wanted: &[&str]) -> Option<(u32, u64)> {
    rom_crc_until(zip_path, wanted, || false)
}

pub(crate) fn rom_crc_until(zip_path: &Path, wanted: &[&str], stop: impl Fn() -> bool) -> Option<(u32, u64)> {
    let mut file = crate::background_io::open_until(zip_path, stop).ok()?;
    if crate::seven_zip::is_7z(zip_path) {
        return crate::seven_zip::rom_crc_in(&mut file, wanted);
    }
    let list = directory_in(&mut file).ok()??;
    let e = pick(&list, wanted, "").ok()?;
    Some((e.crc, e.usize as u64))
}

/// A ZIP's entries, read from the end of a file or an open Android document.
fn directory_in(f: &mut (impl std::io::Read + std::io::Seek)) -> Result<Option<Vec<Entry>>, String> {
    directory_in_bounded(f, None)
}

/// Like [`directory_in`], rejecting central directories with more than `max_entries` before allocating or parsing them.
fn directory_in_bounded(f: &mut (impl std::io::Read + std::io::Seek), max_entries: Option<usize>) -> Result<Option<Vec<Entry>>, String> {
    use std::io::SeekFrom;
    let bad = |e: std::io::Error| e.to_string();
    let len = f.seek(SeekFrom::End(0)).map_err(bad)?;
    let tail_len = len.min(22 + 65535);
    let mut tail = vec![0; tail_len as usize];
    f.seek(SeekFrom::Start(len - tail_len)).map_err(bad)?;
    f.read_exact(&mut tail).map_err(bad)?;
    if find_end(&tail).is_none() {
        return Ok(None);
    }
    let (count, at, size) = end_record(&tail)?;
    if max_entries.is_some_and(|cap| count > cap) {
        return Err("the zip's directory is too big".into());
    }
    let tail_at = (len - tail_len) as usize;
    let cd = if at >= tail_at {
        tail.get(at - tail_at..).ok_or("not a valid zip file")?.to_vec()
    } else {
        if size > MAX_DIRECTORY {
            return Err("the zip's directory is too big".into());
        }
        let mut cd = vec![0; size];
        f.seek(SeekFrom::Start(at as u64)).map_err(bad)?;
        f.read_exact(&mut cd).map_err(bad)?;
        cd
    };
    directory(&cd, count).map(Some)
}

/// The stored (not compressed) files of a zip: name, where its bytes start in the file and how many there are. For the
/// update file on the card (`update::card`), which keeps the app's .tar.gz as it is, so it is read straight from the card.
/// None: no directory at the end (a copy that stopped on the way, or no zip). Compressed, encrypted and ZIP64 entries, and
/// ones whose bytes would end past the file, are left out.
pub fn stored_entries(zip_path: &Path) -> Result<Option<Vec<(String, u64, u64)>>, String> {
    let mut f = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    stored_entries_in(&mut f)
}

/// [`stored_entries`] for an already-opened regular file descriptor so callers can enforce `O_NOFOLLOW`.
pub fn stored_entries_in(f: &mut std::fs::File) -> Result<Option<Vec<(String, u64, u64)>>, String> {
    use std::io::{Read, Seek, SeekFrom};
    let meta = f.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Ok(None);
    }
    let len = meta.len();
    let Some(list) = directory_in(f)? else { return Ok(None) };
    let mut out = Vec::new();
    for e in list {
        if e.method != 0 || e.flags & 1 != 0 || e.csize != e.usize || e.csize == 0xFFFF_FFFF || e.name.ends_with('/') {
            continue;
        }
        let mut head = [0u8; 30];
        if f.seek(SeekFrom::Start(e.local as u64)).is_err() || f.read_exact(&mut head).is_err() || !head.starts_with(b"PK\x03\x04") {
            continue;
        }
        let at = e.local as u64 + 30 + le16(&head, 26).unwrap_or(0) as u64 + le16(&head, 28).unwrap_or(0) as u64;
        if at.checked_add(e.csize as u64).is_none_or(|end| end > len) {
            continue;
        }
        out.push((e.name, at, e.csize as u64));
    }
    Ok(Some(out))
}

/// The sentence a zip would be refused with, from its directory alone (Settings → Games → Game check, `game_check`):
/// `extract_rom`'s refusals without unpacking anything, so the checksum of the game inside is not looked at. With
/// `only_cut_off` just a zip cut off on the way counts: an arcade set is many files by design. None: nothing against it,
/// or a rare kind of zip that is not this reader's to judge (RetroArch still tries those).
pub fn refusal_of(zip_path: &Path, wanted: &[&str], only_cut_off: bool) -> Option<String> {
    let zip_name = zip_path.file_name().and_then(|n| n.to_str()).unwrap_or("The zip file");
    refusal_in(&mut std::fs::File::open(zip_path).ok()?, zip_name, wanted, only_cut_off)
}

/// `refusal_of` for a zip that is open already; `zip_name` is how the sentence calls it.
pub fn refusal_in(zip: &mut (impl std::io::Read + std::io::Seek), zip_name: &str, wanted: &[&str], only_cut_off: bool) -> Option<String> {
    if crate::seven_zip::is_7z(Path::new(zip_name)) {
        return crate::seven_zip::refusal_in(zip, zip_name, wanted, only_cut_off);
    }
    let list = match directory_in(zip) {
        Ok(Some(list)) => list,
        Ok(None) => return Some(message("incomplete", zip_name)),
        Err(_) => return None,
    };
    if only_cut_off {
        return None;
    }
    let e = match pick(&list, wanted, zip_name) {
        Ok(e) => e,
        Err(why) => return Some(why),
    };
    if e.flags & 1 != 0 || e.method == 99 {
        return Some(message("password", zip_name));
    }
    (!matches!(e.method, 0 | 8)).then(|| message("packing", zip_name))
}

/// The ROM inside `zip_path`: the one file whose extension is in `wanted` (lower case, no dot), else the one file
/// that is not a readme, picture or checksum. Several candidates, an encrypted or unsupported entry, or bytes that do
/// not match the entry's CRC-32 are refused with a message for the player (`is_refusal`). Returns its name inside the
/// archive and its contents (capped at `MAX_ROM` in memory and `MAX_ZIP` on the opened file handle, with at most
/// `MAX_ENTRIES` directory entries). A .7z goes to `seven_zip`, which enforces the same limits.
pub fn extract_rom(zip_path: &Path, wanted: &[&str]) -> Result<(String, Vec<u8>), String> {
    if crate::seven_zip::is_7z(zip_path) {
        return crate::seven_zip::extract_rom(zip_path, wanted);
    }
    let mut file = std::fs::File::open(zip_path).map_err(|e| format!("{}: {e}", zip_path.display()))?;
    extract_rom_from_file(&mut file, zip_path, wanted)
}

/// What [`extract_rom`] would take out of the zip at `zip_path`, from its directory alone (nothing unpacked, the
/// file not read whole): the entry's name, its declared unpacked size, and whether it is a link or a folder rather
/// than a plain file (by the Unix type bits of its attributes, or a name ending in '/').
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickedEntry {
    pub name: String,
    pub size: u64,
    pub link_or_dir: bool,
}

pub fn picked_entry(zip_path: &Path, wanted: &[&str]) -> Result<PickedEntry, String> {
    let mut f = std::fs::File::open(zip_path).map_err(|e| format!("{}: {e}", zip_path.display()))?;
    let list = directory_in(&mut f)?.ok_or_else(|| "not a valid zip file".to_string())?;
    let zip_name = zip_path.file_name().and_then(|n| n.to_str()).unwrap_or("The zip file");
    let e = pick(&list, wanted, zip_name)?;
    Ok(PickedEntry { name: e.name.clone(), size: e.usize as u64, link_or_dir: link_or_dir(e) })
}

fn link_or_dir(e: &Entry) -> bool {
    let kind = e.unix_mode & 0o170000;
    kind == 0o120000 || kind == 0o040000 || e.name.ends_with('/')
}

/// [`extract_rom`] for a small handheld: the zip opened only when it is at most `max_zip` bytes, the game refused
/// when its entry is a link or a folder or declares more than `max_rom` bytes. The entry is then streamed as
/// [`extract_rom`] streams it, which never unpacks past the size the entry declares. Zip files only.
pub fn extract_rom_capped(zip_path: &Path, wanted: &[&str], max_zip: u64, max_rom: usize) -> Result<(String, Vec<u8>), String> {
    let zip_name = zip_path.file_name().and_then(|n| n.to_str()).unwrap_or("The zip file");
    let mut file = std::fs::File::open(zip_path).map_err(|e| format!("{}: {e}", zip_path.display()))?;
    let len = file.metadata().map_err(|e| format!("{}: {e}", zip_path.display()))?.len();
    if len > max_zip {
        return Err(format_too_big(zip_path, len, max_zip));
    }
    let list = directory_in_bounded(&mut file, Some(MAX_ENTRIES))?.ok_or_else(|| message("incomplete", zip_name))?;
    let e = pick(&list, wanted, zip_name)?;
    if link_or_dir(e) {
        return Err(format!("{} in {zip_name} is a link or a folder, not a game file", e.name));
    }
    if e.usize > max_rom.min(MAX_ROM) {
        return Err(format!("{} is too big to unpack", e.name));
    }
    extract_rom_from_file(&mut file, zip_path, wanted)
}

/// Unpacks one ROM from an already-opened zip handle, checking the archive size directly on `file.metadata()`
/// and keeping in-memory output bounded to [`MAX_ROM`] (64 MiB) with at most [`MAX_ENTRIES`] entries.
fn extract_rom_from_file(file: &mut std::fs::File, zip_path: &Path, wanted: &[&str]) -> Result<(String, Vec<u8>), String> {
    let zip_name = zip_path.file_name().and_then(|n| n.to_str()).unwrap_or("The zip file");
    let is_nds = wanted.iter().any(|ext| ext.eq_ignore_ascii_case("nds"));
    let file_len = file.metadata().map_err(|e| format!("{}: {e}", zip_path.display()))?.len();
    if file_len > MAX_ZIP {
        return Err(if is_nds {
            format!("{zip_name} is too big to unpack. Unzip the .nds file to play it.")
        } else {
            format_too_big(zip_path, file_len, MAX_ZIP)
        });
    }
    // No end record: the file was cut off (a copy or a download that stopped). Nothing opens it, RetroArch neither (its
    // reader starts from that record too), and a fall back would keep the game on RetroArch after a good copy.
    let Some(list) = directory_in_bounded(file, Some(MAX_ENTRIES))? else {
        return Err(message("incomplete", zip_name));
    };
    let e = pick(&list, wanted, zip_name)?;
    // Bit 0: encrypted; method 99: WinZip's AES. Neither can be read without a password.
    if e.flags & 1 != 0 || e.method == 99 {
        return Err(message("password", zip_name));
    }
    if !matches!(e.method, 0 | 8) {
        return Err(message("packing", zip_name));
    }
    if e.csize == 0xFFFF_FFFF || e.usize == 0xFFFF_FFFF {
        return Err("not a valid zip file".into());
    }
    let nds_entry = is_nds || Path::new(&e.name).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("nds"));
    let too_big_unpacked = || {
        if nds_entry {
            format!("{zip_name} is too big to unpack. Unzip the .nds file to play it.")
        } else {
            format!("{} is too big to unpack", e.name)
        }
    };
    if e.usize > MAX_ROM {
        return Err(too_big_unpacked());
    }
    let bad = || "not a valid zip file".to_string();
    use std::io::{Read, Seek, SeekFrom};
    let mut head = [0u8; 30];
    file.seek(SeekFrom::Start(e.local as u64)).map_err(|_| bad())?;
    file.read_exact(&mut head).map_err(|_| bad())?;
    if !head.starts_with(b"PK\x03\x04") {
        return Err(bad());
    }
    let start = (e.local as u64)
        .checked_add(30)
        .and_then(|n| n.checked_add(le16(&head, 26)? as u64))
        .and_then(|n| n.checked_add(le16(&head, 28)? as u64))
        .ok_or_else(bad)?;
    if start.checked_add(e.csize as u64).is_none_or(|end| end > file_len) {
        return Err(bad());
    }
    file.seek(SeekFrom::Start(start)).map_err(|_| bad())?;
    let mut data = Vec::new();
    data.try_reserve_exact(e.usize).map_err(|_| too_big_unpacked())?;
    let mut budget = StreamBudget { input_left: e.csize as u64, output_left: MAX_ROM as u64 };
    let mut in_buf = vec![0u8; STREAM_BUF];
    let checked = match e.method {
        0 => {
            if e.csize != e.usize {
                return Err("the zip file is damaged".into());
            }
            stream_stored(file, e.csize as u64, e.usize as u64, &mut budget, &mut in_buf, &mut |chunk| {
                data.extend_from_slice(chunk);
            })
        }
        _ => {
            let mut out_buf = vec![0u8; STREAM_BUF];
            let mut inf = miniz_oxide::inflate::stream::InflateState::new_boxed(miniz_oxide::DataFormat::Raw);
            stream_deflate(file, e.csize as u64, e.usize as u64, &mut budget, &mut inf, &mut in_buf, &mut out_buf, &mut |chunk| {
                data.extend_from_slice(chunk);
            })
        }
    };
    let Some((len, crc)) = checked else {
        return Err("the zip file is damaged".into());
    };
    if len != e.usize as u64 || data.len() != e.usize {
        return Err("the zip file is damaged".into());
    }
    // Checksum checked incrementally while streaming.
    if crc != e.crc {
        return Err(message("checksum", zip_name));
    }
    let name = Path::new(&e.name).file_name().and_then(|n| n.to_str()).unwrap_or(&e.name).to_string();
    Ok((name, data))
}

/// The first `head` unpacked bytes of each entry of the zip in `z` whose name `wanted` accepts (stored or deflated;
/// others are skipped): enough for a phone game's manifest or a picture's size (`j2me_size`) without unpacking the
/// rest. Nothing for a file that is no zip this reader understands.
pub fn heads(z: &[u8], wanted: impl Fn(&str) -> bool, head: usize) -> Vec<(String, Vec<u8>)> {
    let Ok(list) = entries(z) else { return Vec::new() };
    list.iter()
        .filter(|e| wanted(&e.name) && e.flags & 1 == 0)
        .filter_map(|e| {
            let start = e.local + 30 + le16(z, e.local + 26)? + le16(z, e.local + 28)?;
            let raw = z.get(start..start.checked_add(e.csize)?)?;
            let data = match e.method {
                0 => raw[..raw.len().min(head)].to_vec(),
                // Over the limit the inflate stops with what it has: the first `head` bytes and a few more.
                8 => match miniz_oxide::inflate::decompress_to_vec_with_limit(raw, head) {
                    Ok(d) => d,
                    Err(e) => e.output,
                },
                _ => return None,
            };
            Some((e.name.clone(), data))
        })
        .collect()
}

/// Extract the pinned Python runtime without relying on stock firmware's optional unzip applet.
/// The generic extractor keeps all regular files; the CLI uses the headless Python policy below.
/// Every policy validates all entry paths, headers and size limits before writing.
pub fn unpack_runtime(zip_path: &Path, destination: &Path) -> Result<(), String> {
    unpack_runtime_filtered(zip_path, destination, |_| false, &|_, _| {})
}

/// The headless store needs the standard library, but not Python's test suite, pip or GUI/development files.
pub fn unpack_python_runtime(zip_path: &Path, destination: &Path) -> Result<(), String> {
    unpack_python_runtime_with_progress(zip_path, destination, &|_, _| {}).map_err(|e| e.to_string())
}

/// A runtime refused during validation or stopped by a card write failure.
#[derive(Debug)]
pub struct RuntimeError(String);

impl std::fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(&self.0) }
}
impl std::error::Error for RuntimeError {}

/// Worker/CLI only: report durable extracted bytes, including materialized aliases.
pub fn unpack_python_runtime_with_progress(zip_path: &Path, destination: &Path, progress: &dyn Fn(u64, u64)) -> Result<(), RuntimeError> {
    unpack_runtime_filtered(zip_path, destination, |name| {
        ["include/", "share/", "lib/python3.11/site-packages/", "lib/python3.11/test/",
         "lib/python3.11/idlelib/", "lib/python3.11/turtledemo/", "lib/python3.11/ensurepip/",
         "lib/python3.11/ctypes/test/", "lib/python3.11/distutils/tests/", "lib/python3.11/unittest/test/",
         "lib/python3.11/lib2to3/tests/"].iter().any(|prefix| name.starts_with(prefix))
    }, progress).map_err(RuntimeError)
}

const RUNTIME_MAX_ENTRY: usize = 128 << 20;
const RUNTIME_MAX_TOTAL: usize = 700 << 20;
const RUNTIME_MAX_OUTPUTS: usize = 100_000;
const RUNTIME_MAX_NAMES: usize = 16 << 20;

enum RuntimeNode { Directory, File(usize), Link(String) }

struct RuntimePlan<'a> {
    entries: &'a [Entry],
    outputs: Vec<(String, Option<usize>)>,
    expanded: usize,
    name_bytes: usize,
}

fn unpack_runtime_filtered(zip_path: &Path, destination: &Path, skip: impl Fn(&str) -> bool, progress: &dyn Fn(u64, u64)) -> Result<(), String> {
    #[cfg(not(feature = "brick"))]
    use std::io::Write;
    #[cfg(feature = "brick")]
    let _idle = crate::update::brick_io::IdleIo::enter().map_err(|e| e.to_string())?;
    #[cfg(feature = "brick")]
    let mut pacer = crate::update::brick_io::Pacer::new();
    let bytes = read_bounded(zip_path, MAX_ZIP)?;
    let bad = || "The runtime zip is damaged or unsupported.".to_string();
    let end = find_end(&bytes).ok_or_else(bad)?;
    let (count, directory_at, directory_size) = end_record(&bytes)?;
    if le16(&bytes, end + 4) != Some(0) || le16(&bytes, end + 6) != Some(0)
        || le16(&bytes, end + 8) != Some(count)
        || directory_at.checked_add(directory_size) != Some(end)
        || end.checked_add(22).and_then(|n| n.checked_add(le16(&bytes, end + 20)?)) != Some(bytes.len()) {
        return Err(bad());
    }
    if directory_size > MAX_DIRECTORY { return Err("The runtime zip directory is too big.".into()); }
    let list = entries(&bytes)?;
    let mut namespace_bytes = 0usize;
    let mut names = std::collections::HashMap::<String, String>::new();
    let mut explicit = std::collections::HashSet::new();
    let mut tree = std::collections::BTreeMap::new();
    tree.insert(String::new(), RuntimeNode::Directory);
    let mut total = 0usize;
    let mut existing = RuntimeDestination::default();
    existing.check_root(destination)?;
    // Validate the complete namespace and every header before creating any destination file.
    for (index, entry) in list.iter().enumerate() {
        let relative = runtime_path(&entry.name)?.to_string_lossy().into_owned();
        if !explicit.insert(relative.clone()) { return Err("The runtime zip repeats a path.".into()); }
        let kind = entry.unix_mode & 0o170000;
        if !matches!(kind, 0 | 0o100000 | 0o040000 | 0o120000) { return Err("The runtime zip contains a special file.".into()); }
        if entry.usize == u32::MAX as usize || entry.csize == u32::MAX as usize {
            return Err("Runtime ZIP64 files are unsupported; FAT32 files must be smaller than 4 GiB.".into());
        }
        if entry.usize > RUNTIME_MAX_ENTRY { return Err("A runtime file exceeds the 128 MiB unpacking size limit.".into()); }
        if entry.usize as u64 > (entry.csize as u64).saturating_mul(1000).saturating_add(65536) {
            return Err("The runtime zip exceeds the compression ratio limit.".into());
        }
        let directory = entry.name.ends_with('/') || kind == 0o040000;
        if entry.flags & 0x41 != 0 || !matches!(entry.method, 0 | 8)
            || directory && (entry.usize != 0 || kind == 0o100000 || kind == 0o120000) {
            return Err(bad());
        }
        total = total.checked_add(entry.usize).filter(|n| *n <= RUNTIME_MAX_TOTAL).ok_or("The runtime zip expands beyond its size limit.")?;
        runtime_raw(&bytes, entry, directory_at)?;
        let node = if directory { RuntimeNode::Directory } else if kind == 0o120000 {
            if entry.usize > 4096 { return Err("A runtime link target is too long.".into()); }
            let data = runtime_data(&bytes, entry, directory_at)?;
            let target = std::str::from_utf8(&data).map_err(|_| "The runtime zip contains an invalid link target.")?;
            RuntimeNode::Link(runtime_link_target(&relative, target)?)
        } else { RuntimeNode::File(index) };
        let parts: Vec<_> = relative.split('/').collect();
        let mut prefix = String::new();
        for (at, part) in parts.iter().enumerate() {
            if !prefix.is_empty() { prefix.push('/'); }
            prefix.push_str(part);
            let folded = runtime_case_key(&prefix);
            if let Some(previous) = names.get(&folded) {
                if previous != &prefix { return Err("The runtime zip contains conflicting case-insensitive names.".into()); }
            } else {
                namespace_bytes = namespace_bytes.checked_add(prefix.len()).filter(|n| *n <= RUNTIME_MAX_NAMES).ok_or("The runtime zip namespace exceeds its size limit.")?;
                names.insert(folded, prefix.clone());
            }
            if at + 1 < parts.len() {
                match tree.get(&prefix) {
                    Some(RuntimeNode::Directory) => {}
                    Some(_) => return Err("The runtime zip uses a file or link as a parent folder.".into()),
                    None => { tree.insert(prefix.clone(), RuntimeNode::Directory); }
                }
            }
        }
        if tree.get(&relative).is_some_and(|previous| !matches!((previous, &node), (RuntimeNode::Directory, RuntimeNode::Directory))) {
            return Err("The runtime zip uses one name as both a file and a folder.".into());
        }
        tree.insert(relative, node);
    }
    let mut children = std::collections::HashMap::<String, Vec<String>>::new();
    for name in tree.keys().filter(|name| !name.is_empty()) {
        let parent = name.rsplit_once('/').map_or("", |(parent, _)| parent);
        children.entry(parent.to_string()).or_default().push(name.clone());
    }
    let mut plan = RuntimePlan { entries: &list, outputs: Vec::new(), expanded: 0, name_bytes: 0 };
    runtime_walk("", "", &tree, &children, &mut std::collections::HashSet::new(), &mut plan)?;
    for (name, _) in &plan.outputs { existing.check_entry(destination, Path::new(name))?; }
    let total = plan.outputs.iter().filter(|(name, _)| !skip(name))
        .filter_map(|(_, source)| source.map(|index| list[index].usize as u64)).sum();
    let mut done = 0;
    progress(done, total);
    std::fs::create_dir_all(destination).map_err(|e| e.to_string())?;
    for (name, source) in plan.outputs {
        if skip(&name) || source.is_none() && skip(&format!("{name}/")) { continue; }
        let path = destination.join(&name);
        let Some(index) = source else {
            std::fs::create_dir_all(path).map_err(|e| e.to_string())?;
            continue;
        };
        let data = runtime_data(&bytes, &list[index], directory_at)?;
        std::fs::create_dir_all(path.parent().ok_or_else(bad)?).map_err(|e| e.to_string())?;
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| e.to_string())?;
        for block in data.chunks(256 << 10) {
            #[cfg(feature = "brick")]
            pacer.write(block, &mut file).map_err(|e| e.to_string())?;
            #[cfg(not(feature = "brick"))]
            file.write_all(block).map_err(|e| e.to_string())?;
            done += block.len() as u64;
            progress(done, total);
        }
        // FAT/exFAT own modes and creation times. Never restore Unix modes or archive timestamps.
    }
    Ok(())
}

fn runtime_component(part: &str) -> bool {
    !part.is_empty() && !matches!(part, "." | "..") && !part.ends_with(['.', ' ']) && part.len() <= 255
        && !part.chars().any(|ch| ch.is_control() || "\\:*?\"<>|".contains(ch))
}

fn runtime_path(name: &str) -> Result<std::path::PathBuf, String> {
    let name = name.strip_suffix('/').unwrap_or(name);
    if name.len() > 4096 || !name.split('/').all(runtime_component) {
        return Err("The runtime zip contains an unsafe path or a name unsupported by FAT32/exFAT.".into());
    }
    Ok(name.into())
}

fn runtime_case_key(name: &str) -> String {
    name.chars().flat_map(char::to_lowercase).flat_map(char::to_uppercase).flat_map(char::to_lowercase).collect()
}

fn runtime_link_target(name: &str, target: &str) -> Result<String, String> {
    let mut parts: Vec<_> = name.split('/').collect();
    parts.pop();
    let target = target.strip_suffix('/').unwrap_or(target);
    if target.is_empty() || target.len() > 4096 || target.starts_with('/') { return Err("The runtime zip contains an external or invalid link.".into()); }
    for part in target.split('/') {
        match part {
            "." => {}
            ".." => { if parts.pop().is_none() { return Err("A runtime link escapes the archive.".into()); } }
            _ if runtime_component(part) => parts.push(part),
            _ => return Err("The runtime zip contains an external or invalid link.".into()),
        }
    }
    Ok(parts.join("/"))
}

/// A target may name a file below an archive directory link (copy/file, where copy -> data).
/// Resolve each linked prefix before looking up the remaining suffix, without touching the filesystem.
fn runtime_resolve_link(target: &str, tree: &std::collections::BTreeMap<String, RuntimeNode>) -> Result<String, String> {
    let mut path = target.to_string();
    let mut links = std::collections::HashSet::new();
    for _ in 0..128 {
        if path.len() > 4096 { return Err("A materialized runtime link path is too long.".into()); }
        if matches!(tree.get(&path), Some(RuntimeNode::File(_) | RuntimeNode::Directory)) { return Ok(path); }
        let parts: Vec<_> = path.split('/').collect();
        let mut prefix = String::new();
        let mut replacement = None;
        for (at, part) in parts.iter().enumerate() {
            if !prefix.is_empty() { prefix.push('/'); }
            prefix.push_str(part);
            match tree.get(&prefix) {
                Some(RuntimeNode::Link(next)) => {
                    if !links.insert(prefix.clone()) { return Err("The runtime zip contains a link cycle.".into()); }
                    let suffix = parts[at + 1..].join("/");
                    replacement = Some(if suffix.is_empty() { next.clone() } else if next.is_empty() { suffix } else { format!("{next}/{suffix}") });
                    break;
                }
                Some(RuntimeNode::Directory) => {}
                Some(RuntimeNode::File(_)) => return Err("A runtime link target uses a file as a folder.".into()),
                None => return Err("A runtime link target is missing from the archive.".into()),
            }
        }
        path = replacement.ok_or("A runtime link target is missing from the archive.")?;
    }
    Err("The runtime zip contains a link cycle or an excessive link depth.".into())
}

fn runtime_walk(source: &str, destination: &str, tree: &std::collections::BTreeMap<String, RuntimeNode>, children: &std::collections::HashMap<String, Vec<String>>, visiting: &mut std::collections::HashSet<String>, plan: &mut RuntimePlan<'_>) -> Result<(), String> {
    if visiting.len() >= 128 || !visiting.insert(source.to_string()) { return Err("The runtime zip contains a link cycle or an excessive folder depth.".into()); }
    match tree.get(source).ok_or("A runtime link target is missing from the archive.")? {
        RuntimeNode::Link(target) => runtime_walk(&runtime_resolve_link(target, tree)?, destination, tree, children, visiting, plan)?,
        node => {
            if !destination.is_empty() {
                if plan.outputs.len() >= RUNTIME_MAX_OUTPUTS { return Err("The runtime zip expands beyond its entry count limit.".into()); }
                let entry = if let RuntimeNode::File(index) = node {
                    plan.expanded = plan.expanded.checked_add(plan.entries[*index].usize).filter(|n| *n <= RUNTIME_MAX_TOTAL).ok_or("The runtime zip expands beyond its size limit.")?;
                    Some(*index)
                } else { None };
                plan.name_bytes = plan.name_bytes.checked_add(destination.len()).filter(|n| *n <= RUNTIME_MAX_NAMES).ok_or("The runtime zip materialized names exceed their size limit.")?;
                plan.outputs.push((destination.to_string(), entry));
            }
            if matches!(node, RuntimeNode::Directory) {
                for child in children.get(source).into_iter().flatten() {
                    let name = child.rsplit('/').next().unwrap_or(child);
                    let output = if destination.is_empty() { name.to_string() } else { format!("{destination}/{name}") };
                    if output.len() > 4096 { return Err("A materialized runtime link path is too long.".into()); }
                    runtime_walk(child, &output, tree, children, visiting, plan)?;
                }
            }
        }
    }
    visiting.remove(source);
    Ok(())
}

fn runtime_data(bytes: &[u8], entry: &Entry, directory_at: usize) -> Result<Vec<u8>, String> {
    let raw = runtime_raw(bytes, entry, directory_at)?;
    let data = if entry.method == 0 { raw.to_vec() } else {
        miniz_oxide::inflate::decompress_to_vec_with_limit(raw, entry.usize).map_err(|_| "The runtime zip is damaged or unsupported.")?
    };
    if data.len() != entry.usize || crc32fast::hash(&data) != entry.crc { return Err("The runtime zip failed its checksum check.".into()); }
    Ok(data)
}

/// A preflight snapshot of the existing namespace. Prefixes/directories are read once even for
/// thousands of Python files on a slow FAT card; the complete output plan has no aliases of its own.
#[derive(Default)]
struct RuntimeDestination {
    checked: std::collections::HashSet<std::path::PathBuf>,
    children: std::collections::HashMap<std::path::PathBuf, std::collections::HashMap<String, Option<std::ffi::OsString>>>,
}

impl RuntimeDestination {
    /// Verifies the caller-chosen destination and its ancestors without scanning unrelated OS
    /// parent mounts for case aliases (e.g. BaseOS keeps `/mnt/SDCARD -> /mnt/sdcard` beside
    /// `/mnt/sdcard` in `/mnt`).
    fn check_root(&mut self, destination: &Path) -> Result<(), String> {
        let mut checked = std::path::PathBuf::new();
        for component in destination.components() {
            if matches!(component, std::path::Component::ParentDir | std::path::Component::CurDir | std::path::Component::Prefix(_)) {
                return Err("The runtime destination is unsafe.".into());
            }
            checked.push(component.as_os_str());
            if !self.checked.insert(checked.clone()) { continue; }
            match std::fs::symlink_metadata(&checked) {
                Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => return Err("The runtime destination contains a symbolic link or existing file.".into()),
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.to_string()),
            }
        }
        Ok(())
    }

    fn check_entry(&mut self, destination: &Path, relative: &Path) -> Result<(), String> {
        let mut checked = destination.to_path_buf();
        for component in relative.components() {
            if matches!(component, std::path::Component::ParentDir | std::path::Component::CurDir | std::path::Component::Prefix(_) | std::path::Component::RootDir) {
                return Err("The runtime destination is unsafe.".into());
            }
            checked.push(component.as_os_str());
            if !self.checked.insert(checked.clone()) { continue; }
            if let (Some(parent), Some(name)) = (checked.parent(), checked.file_name()) {
                if let std::collections::hash_map::Entry::Vacant(slot) = self.children.entry(parent.to_path_buf()) {
                    let mut names = std::collections::HashMap::new();
                    match std::fs::read_dir(if parent.as_os_str().is_empty() { Path::new(".") } else { parent }) {
                        Ok(entries) => for entry in entries {
                            let name = entry.map_err(|e| e.to_string())?.file_name();
                            let key = runtime_case_key(&name.to_string_lossy());
                            names.entry(key).and_modify(|existing| *existing = None).or_insert(Some(name));
                        },
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error.to_string()),
                    }
                    slot.insert(names);
                }
                if self.children[parent].get(&runtime_case_key(&name.to_string_lossy())).is_some_and(|existing| existing.as_deref() != Some(name)) {
                    return Err("The runtime destination contains a conflicting case-insensitive name.".into());
                }
            }
            match std::fs::symlink_metadata(&checked) {
                Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => return Err("The runtime destination contains a symbolic link or existing file.".into()),
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.to_string()),
            }
        }
        Ok(())
    }
}

fn runtime_raw<'a>(bytes: &'a [u8], entry: &Entry, directory_at: usize) -> Result<&'a [u8], String> {
    let bad = || "The runtime zip is damaged or unsupported.".to_string();
    let at = entry.local;
    if !bytes.get(at..).is_some_and(|data| data.starts_with(b"PK\x03\x04"))
        || le16(bytes, at + 6) != Some(entry.flags) || le16(bytes, at + 8) != Some(entry.method) { return Err(bad()); }
    let name_len = le16(bytes, at + 26).ok_or_else(bad)?;
    let name_at = at.checked_add(30).ok_or_else(bad)?;
    let name_end = name_at.checked_add(name_len).ok_or_else(bad)?;
    if bytes.get(name_at..name_end) != Some(entry.name.as_bytes()) { return Err(bad()); }
    let start = name_end.checked_add(le16(bytes, at + 28).ok_or_else(bad)?).ok_or_else(bad)?;
    let end = start.checked_add(entry.csize).filter(|n| *n <= directory_at).ok_or_else(bad)?;
    if entry.flags & 8 == 0 && (le32(bytes, at + 14) != Some(entry.crc as usize) || le32(bytes, at + 18) != Some(entry.csize) || le32(bytes, at + 22) != Some(entry.usize)) {
        return Err(bad());
    }
    if entry.method == 0 && entry.csize != entry.usize { return Err(bad()); }
    bytes.get(start..end).ok_or_else(bad)
}

/// What a zip says about itself without unpacking it: every entry's name and unpacked size, the zip's comment, and the
/// unpacked bytes of the first entry `wanted` accepts (stored or deflated, at most 1 MB). For a PortMaster game or a
/// runtime package put on the card (`ports_card`): its `port.json`, and PortMaster's architecture in the comment.
pub struct Listing {
    pub entries: Vec<(String, u64)>,
    pub comment: String,
    pub picked: Option<(String, Vec<u8>)>,
}

/// [`Listing`] of the zip at `path`. None: no zip directory at the end (no zip, or cut off on the way).
pub fn listing(path: &Path, wanted: impl Fn(&str) -> bool) -> Result<Option<Listing>, String> {
    use std::io::{Read, Seek, SeekFrom};
    const MAX_PICKED: usize = 1 << 20;
    let bad = |e: std::io::Error| e.to_string();
    let mut f = std::fs::File::open(path).map_err(bad)?;
    let Some(list) = directory_in(&mut f)? else { return Ok(None) };
    let len = f.seek(SeekFrom::End(0)).map_err(bad)?;
    let tail_len = len.min(22 + 65535);
    let mut tail = vec![0; tail_len as usize];
    f.seek(SeekFrom::Start(len - tail_len)).map_err(bad)?;
    f.read_exact(&mut tail).map_err(bad)?;
    let comment = find_end(&tail)
        .and_then(|at| tail.get(at + 22..at + 22 + le16(&tail, at + 20)?))
        .map(|c| String::from_utf8_lossy(c).trim().to_string())
        .unwrap_or_default();
    let mut picked = None;
    if let Some(e) = list.iter().find(|e| wanted(&e.name) && e.flags & 1 == 0 && e.csize <= MAX_PICKED && e.usize <= MAX_PICKED) {
        let mut head = [0u8; 30];
        f.seek(SeekFrom::Start(e.local as u64)).map_err(bad)?;
        f.read_exact(&mut head).map_err(bad)?;
        if !head.starts_with(b"PK\x03\x04") { return Err("not a valid zip file".into()); }
        let skip = le16(&head, 26).unwrap_or(0) + le16(&head, 28).unwrap_or(0);
        f.seek(SeekFrom::Current(skip as i64)).map_err(bad)?;
        let mut raw = vec![0; e.csize];
        f.read_exact(&mut raw).map_err(bad)?;
        let data = match e.method {
            0 => raw,
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(&raw, MAX_PICKED).map_err(|_| "not a valid zip file".to_string())?,
            _ => return Err("not a valid zip file".into()),
        };
        if crc32fast::hash(&data) != e.crc { return Err("not a valid zip file".into()); }
        picked = Some((e.name.clone(), data));
    }
    Ok(Some(Listing { entries: list.into_iter().map(|e| (e.name, e.usize as u64)).collect(), comment, picked }))
}

/// Fixed buffer size for streaming archive entries without loading a ROM into memory.
const STREAM_BUF: usize = 64 << 10;
/// Hard cap on entries in an archive scanned by [`selected_entry_matches`], shared with [`MAX_ENTRIES`].
pub(crate) const MAX_STREAM_ENTRIES: usize = MAX_ENTRIES;

/// Shared byte budget for streaming archive inspection: bounds both compressed input bytes read from disk
/// and decompressed output bytes emitted so neither zip bombs nor zero-output compressed streams can stall a check.
#[derive(Clone, Copy, Debug)]
struct StreamBudget {
    input_left: u64,
    output_left: u64,
}

impl StreamBudget {
    fn new(max_bytes: u64) -> Self {
        Self { input_left: max_bytes, output_left: max_bytes }
    }

    fn consume_in(&mut self, n: u64) -> bool {
        if n > self.input_left {
            self.input_left = 0;
            return false;
        }
        self.input_left -= n;
        true
    }

    fn consume_out(&mut self, n: u64) -> bool {
        if n > self.output_left {
            self.output_left = 0;
            return false;
        }
        self.output_left -= n;
        true
    }
}

/// Streams only the single ROM entry that [`extract_rom`] would select for `wanted` inside a `.zip` or `.7z` archive,
/// using small fixed buffers and a shared input/output byte budget up to `max_bytes`. Calls `make`, `feed` per
/// decompressed chunk, and `done` once that selected entry ends with its declared size and CRC-32 intact.
/// Returns `false` when the archive would be refused (zero or multiple candidate ROMs), exceeds the entry/block/byte
/// budgets, or the selected entry fails verification or `done`.
pub fn selected_entry_matches<S>(
    path: &Path,
    wanted: &[&str],
    max_bytes: u64,
    mut make: impl FnMut() -> S,
    mut feed: impl FnMut(&mut S, &[u8]),
    mut done: impl FnMut(S) -> bool,
) -> bool {
    if crate::seven_zip::is_7z(path) {
        return crate::seven_zip::selected_entry_matches(path, wanted, max_bytes, make, feed, done);
    }
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let Ok(file_len) = f.metadata().map(|m| m.len()) else { return false };
    let Ok(Some(list)) = directory_in_bounded(&mut f, Some(MAX_STREAM_ENTRIES)) else { return false };

    let Ok(e) = pick(&list, wanted, "") else { return false };
    if e.name.ends_with('/')
        || is_junk(&e.name)
        || e.flags & 1 != 0
        || !matches!(e.method, 0 | 8)
        || e.csize == 0xFFFF_FFFF
        || e.usize == 0xFFFF_FFFF
        || (e.method == 0 && e.csize != e.usize)
    {
        return false;
    }

    let expected = e.usize as u64;
    let compressed = e.csize as u64;
    let mut budget = StreamBudget::new(max_bytes);
    if expected > budget.output_left || compressed > budget.input_left {
        return false;
    }

    let mut head = [0u8; 30];
    if f.seek(SeekFrom::Start(e.local as u64)).is_err() || f.read_exact(&mut head).is_err() || !head.starts_with(b"PK\x03\x04") {
        return false;
    }
    let Some(data_start) = (e.local as u64)
        .checked_add(30)
        .and_then(|n| n.checked_add(le16(&head, 26)? as u64))
        .and_then(|n| n.checked_add(le16(&head, 28)? as u64))
    else {
        return false;
    };
    if data_start.checked_add(compressed).is_none_or(|end| end > file_len) {
        return false;
    }
    if f.seek(SeekFrom::Start(data_start)).is_err() {
        return false;
    }

    let mut in_buf = vec![0u8; STREAM_BUF];
    let mut state = make();
    let checked = match e.method {
        0 => stream_stored(&mut f, compressed, expected, &mut budget, &mut in_buf, &mut |chunk| feed(&mut state, chunk)),
        8 => {
            let mut out_buf = vec![0u8; STREAM_BUF];
            let mut inf = miniz_oxide::inflate::stream::InflateState::new_boxed(miniz_oxide::DataFormat::Raw);
            stream_deflate(&mut f, compressed, expected, &mut budget, &mut inf, &mut in_buf, &mut out_buf, &mut |chunk| feed(&mut state, chunk))
        }
        _ => None,
    };
    checked.is_some_and(|(len, crc)| len == expected && crc == e.crc) && done(state)
}

/// Hard cap on `rom_head` output bytes so a caller can never accidentally request megabytes.
const MAX_HEAD_BYTES: usize = 64 << 10;

/// Reads up to the first `max_bytes` unpacked bytes of the single ROM entry inside a `.zip` file that
/// [`extract_rom`] would select for `wanted`, using streaming inflate without unpacking the full ROM.
///
/// Bounded against corrupt archives, zip bombs, encrypted entries, multi-ROM archives, and oversized directories.
/// Returns `None` for `.7z` or any archive that cannot be safely read.
pub fn rom_head(zip_path: &Path, wanted: &[&str], max_bytes: usize) -> Option<Vec<u8>> {
    if max_bytes == 0 || crate::seven_zip::is_7z(zip_path) {
        return None;
    }
    let mut f = std::fs::File::open(zip_path).ok()?;
    rom_head_in(&mut f, wanted, max_bytes)
}

/// [`rom_head`] over an already-opened seekable zip stream.
pub fn rom_head_in(f: &mut (impl std::io::Read + std::io::Seek), wanted: &[&str], max_bytes: usize) -> Option<Vec<u8>> {
    use miniz_oxide::inflate::stream::{inflate, InflateState};
    use miniz_oxide::{DataFormat, MZFlush, MZStatus};
    use std::io::SeekFrom;

    if max_bytes == 0 {
        return None;
    }
    let file_len = f.seek(SeekFrom::End(0)).ok()?;
    let list = directory_in_bounded(f, Some(MAX_STREAM_ENTRIES)).ok()??;
    let e = pick(&list, wanted, "").ok()?;
    if e.name.ends_with('/')
        || is_junk(&e.name)
        || e.flags & 1 != 0
        || !matches!(e.method, 0 | 8)
        || e.csize == 0xFFFF_FFFF
        || e.usize == 0xFFFF_FFFF
        || (e.method == 0 && e.csize != e.usize)
    {
        return None;
    }
    let want = max_bytes.min(e.usize).min(MAX_HEAD_BYTES);
    if want == 0 {
        return Some(Vec::new());
    }
    let compressed = e.csize as u64;
    let mut head = [0u8; 30];
    f.seek(SeekFrom::Start(e.local as u64)).ok()?;
    f.read_exact(&mut head).ok()?;
    if !head.starts_with(b"PK\x03\x04") {
        return None;
    }
    let data_start = (e.local as u64)
        .checked_add(30)
        .and_then(|n| n.checked_add(le16(&head, 26)? as u64))
        .and_then(|n| n.checked_add(le16(&head, 28)? as u64))?;
    if data_start.checked_add(compressed).is_none_or(|end| end > file_len) {
        return None;
    }
    f.seek(SeekFrom::Start(data_start)).ok()?;

    if e.method == 0 {
        let mut out = vec![0u8; want];
        f.read_exact(&mut out).ok()?;
        return Some(out);
    }

    // Streaming deflate: cap compressed input read so zero-output streams or malformed zips cannot stall.
    let max_in = compressed.min((want as u64).saturating_mul(8).max(4096).min(MAX_HEAD_BYTES as u64));
    let mut remaining_in = max_in;
    let mut in_buf = [0u8; 4096];
    let mut out_buf = vec![0u8; want.clamp(64, 4096)];
    let mut out = Vec::with_capacity(want);
    let mut state = InflateState::new_boxed(DataFormat::Raw);
    let mut in_pos = 0usize;
    let mut in_len = 0usize;

    while out.len() < want {
        if in_pos == in_len && remaining_in > 0 {
            let chunk = (remaining_in as usize).min(in_buf.len());
            let n = f.read(&mut in_buf[..chunk]).ok()?;
            if n == 0 {
                return None;
            }
            in_pos = 0;
            in_len = n;
            remaining_in -= n as u64;
        }
        let res = inflate(&mut state, &in_buf[in_pos..in_len], &mut out_buf, MZFlush::None);
        in_pos += res.bytes_consumed;
        if res.bytes_written > 0 {
            let need = want - out.len();
            let take = res.bytes_written.min(need);
            out.extend_from_slice(&out_buf[..take]);
            if out.len() >= want {
                return Some(out);
            }
        }
        match res.status {
            Ok(MZStatus::StreamEnd) => return Some(out),
            Ok(MZStatus::Ok) => {
                if res.bytes_consumed == 0 && res.bytes_written == 0 {
                    if remaining_in == 0 {
                        return None;
                    }
                    let left = in_len - in_pos;
                    if left == in_buf.len() {
                        return None;
                    }
                    in_buf.copy_within(in_pos..in_len, 0);
                    in_pos = 0;
                    in_len = left;
                    let chunk = (remaining_in as usize).min(in_buf.len() - in_len);
                    let n = f.read(&mut in_buf[in_len..in_len + chunk]).ok()?;
                    if n == 0 {
                        return None;
                    }
                    in_len += n;
                    remaining_in -= n as u64;
                }
            }
            Ok(MZStatus::NeedDict) | Err(_) => return None,
        }
    }
    Some(out)
}

fn stream_stored(
    f: &mut std::fs::File,
    mut remaining_in: u64,
    expected_out: u64,
    budget: &mut StreamBudget,
    buf: &mut [u8],
    on_chunk: &mut impl FnMut(&[u8]),
) -> Option<(u64, u32)> {
    use std::io::Read;
    if remaining_in != expected_out || expected_out > budget.output_left || remaining_in > budget.input_left {
        return None;
    }
    let mut total = 0u64;
    let mut crc = crc32fast::Hasher::new();
    while remaining_in > 0 {
        let want = (remaining_in as usize).min(buf.len());
        let n = f.read(&mut buf[..want]).ok()?;
        if n == 0 || !budget.consume_in(n as u64) || !budget.consume_out(n as u64) {
            return None;
        }
        remaining_in -= n as u64;
        total += n as u64;
        let chunk = &buf[..n];
        crc.update(chunk);
        on_chunk(chunk);
    }
    (total == expected_out).then(|| (total, crc.finalize()))
}

#[allow(clippy::too_many_arguments)]
fn stream_deflate(
    f: &mut std::fs::File,
    mut remaining_in: u64,
    expected_out: u64,
    budget: &mut StreamBudget,
    state: &mut miniz_oxide::inflate::stream::InflateState,
    in_buf: &mut [u8],
    out_buf: &mut [u8],
    on_chunk: &mut impl FnMut(&[u8]),
) -> Option<(u64, u32)> {
    use miniz_oxide::inflate::stream::inflate;
    use miniz_oxide::{DataFormat, MZFlush, MZStatus};
    use std::io::Read;

    if expected_out > budget.output_left || remaining_in > budget.input_left {
        return None;
    }
    state.reset(DataFormat::Raw);
    let limit = expected_out.min(budget.output_left);
    let mut total_out = 0u64;
    let mut crc = crc32fast::Hasher::new();
    let mut in_pos = 0usize;
    let mut in_len = 0usize;

    loop {
        if in_pos == in_len && remaining_in > 0 {
            let want = (remaining_in as usize).min(in_buf.len());
            let n = f.read(&mut in_buf[..want]).ok()?;
            if n == 0 || !budget.consume_in(n as u64) {
                return None;
            }
            in_pos = 0;
            in_len = n;
            remaining_in -= n as u64;
        }
        let res = inflate(state, &in_buf[in_pos..in_len], out_buf, MZFlush::None);
        in_pos += res.bytes_consumed;
        if res.bytes_written > 0 {
            total_out = total_out.checked_add(res.bytes_written as u64)?;
            if !budget.consume_out(res.bytes_written as u64) || total_out > limit {
                return None;
            }
            let chunk = &out_buf[..res.bytes_written];
            crc.update(chunk);
            on_chunk(chunk);
        }
        match res.status {
            Ok(MZStatus::StreamEnd) => {
                return (total_out == expected_out).then(|| (total_out, crc.finalize()));
            }
            Ok(MZStatus::Ok) => {
                if res.bytes_consumed == 0 && res.bytes_written == 0 {
                    if remaining_in == 0 {
                        return None;
                    }
                    let left = in_len - in_pos;
                    if left == in_buf.len() {
                        return None;
                    }
                    in_buf.copy_within(in_pos..in_len, 0);
                    in_pos = 0;
                    in_len = left;
                    let want = (remaining_in as usize).min(in_buf.len() - in_len);
                    let n = f.read(&mut in_buf[in_len..in_len + want]).ok()?;
                    if n == 0 || !budget.consume_in(n as u64) {
                        return None;
                    }
                    in_len += n;
                    remaining_in -= n as u64;
                }
            }
            Ok(MZStatus::NeedDict) | Err(_) => return None,
        }
    }
}

#[cfg(test)]
mod bounded_tests {
    use super::*;

    /// A huge file is refused by its size, before it is read into memory.
    #[test]
    fn a_huge_zip_or_rom_is_refused_before_it_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let big = dir.path().join("Huge.zip");
        std::fs::File::create(&big).unwrap().set_len(MAX_ZIP + 1).unwrap();
        let e = extract_rom(&big, &["gba"]).unwrap_err();
        assert!(e.contains("too big to load"), "{e}");
        let rom = dir.path().join("Huge.gba");
        std::fs::File::create(&rom).unwrap().set_len(MAX_IN_MEMORY + 1).unwrap();
        assert!(read_bounded(&rom, MAX_IN_MEMORY).unwrap_err().contains("too big"));
        std::fs::write(dir.path().join("Small.gba"), b"rom").unwrap();
        assert_eq!(read_bounded(&dir.path().join("Small.gba"), MAX_IN_MEMORY).unwrap(), b"rom");
        // Oversized DS zips also obey MAX_ZIP on the open handle and give clear unzip guidance instead of allocating >64 MiB.
        let huge_ds = dir.path().join("HugeDS.zip");
        std::fs::File::create(&huge_ds).unwrap().set_len(MAX_ZIP + 1).unwrap();
        let e = extract_rom(&huge_ds, &["nds", "ids", "dsi"]).unwrap_err();
        assert_eq!(e, "HugeDS.zip is too big to unpack. Unzip the .nds file to play it.");
    }

    #[test]
    fn zipped_ds_roms_keep_the_64_mib_ram_cap_and_refuse_larger_archives_clearly() {
        let dir = crate::testutil::TestDir::new("zip-ds-ram-cap");

        // Regular DS zips within MAX_ROM (64 MiB) unpack cleanly for melonDS DS without double-buffering.
        let small_raw = vec![0x5Au8; 64 << 10];
        let small_packed = miniz_oxide::deflate::compress_to_vec(&small_raw, 1);
        let small_zip = dir.join("SmallDS.zip");
        let small_entry = tests::F {
            name: "SmallDS.nds",
            method: 8,
            flags: 0,
            stored: small_packed,
            size: small_raw.len(),
            crc: crc32fast::hash(&small_raw),
        };
        std::fs::write(&small_zip, tests::zip(&[small_entry])).unwrap();
        let (name, data) = extract_rom(&small_zip, &["nds", "ids", "dsi"]).expect("DS zip within 64 MiB must unpack");
        assert_eq!(name, "SmallDS.nds");
        assert_eq!(data, small_raw);

        // DS zips over 64 MiB unpacked are refused before allocating a large Vec<u8> in RAM.
        let size = MAX_ROM + (1 << 20); // 65 MiB: above the safe 64 MiB in-memory cap.
        let raw = vec![0u8; size];
        let packed = miniz_oxide::deflate::compress_to_vec(&raw, 1);
        let crc = crc32fast::hash(&raw);
        drop(raw);
        let make = |zip_name: &str, inner: &'static str| {
            let p = dir.join(zip_name);
            let f = tests::F { name: inner, method: 8, flags: 0, stored: packed.clone(), size, crc };
            std::fs::write(&p, tests::zip(&[f])).unwrap();
            p
        };
        let ds_zip = make("BigDS.zip", "BigDS.nds");
        let err = match extract_rom(&ds_zip, &["nds", "ids", "dsi"]) {
            Err(e) => e,
            Ok((name, data)) => panic!("expected >64 MiB DS zip refusal, got Ok({name:?}, {} bytes)", data.len()),
        };
        assert_eq!(err, "BigDS.zip is too big to unpack. Unzip the .nds file to play it.");

        let gba_zip = make("BigGBA.zip", "BigGBA.gba");
        let err = match extract_rom(&gba_zip, &["gba"]) {
            Err(e) => e,
            Ok((name, data)) => panic!("expected >64 MiB GBA zip refusal, got Ok({name:?}, {} bytes)", data.len()),
        };
        assert_eq!(err, "BigGBA.gba is too big to unpack");
    }

    #[test]
    fn extract_rom_enforces_entry_cap_and_checks_opened_file_handle_size() {
        let dir = crate::testutil::TestDir::new("zip-launch-hardening");

        // 1. Launch path accepts up to MAX_ENTRIES (1024) entries and rejects MAX_ENTRIES + 1 (1025).
        let rom_bytes = b"VALID-GBA-ROM";
        let names_at_cap: Vec<&'static str> = (0..MAX_ENTRIES - 1)
            .map(|i| &*Box::leak(format!("notes/n-{i:04}.txt").into_boxed_str()))
            .collect();
        let mut files_at_cap: Vec<tests::F> = names_at_cap
            .iter()
            .map(|n| tests::F { name: n, method: 0, flags: 0, stored: b"x".to_vec(), size: 1, crc: crc32fast::hash(b"x") })
            .collect();
        files_at_cap.push(tests::F {
            name: "Game.gba",
            method: 0,
            flags: 0,
            stored: rom_bytes.to_vec(),
            size: rom_bytes.len(),
            crc: crc32fast::hash(rom_bytes),
        });
        assert_eq!(files_at_cap.len(), MAX_ENTRIES);
        let at_cap_path = dir.join("at-cap.zip");
        std::fs::write(&at_cap_path, tests::zip(&files_at_cap)).unwrap();
        let (name, data) = extract_rom(&at_cap_path, &["gba"]).expect("exactly MAX_ENTRIES entries must succeed");
        assert_eq!((name.as_str(), data.as_slice()), ("Game.gba", rom_bytes.as_slice()));

        files_at_cap.push(tests::F { name: "notes/extra.txt", method: 0, flags: 0, stored: b"x".to_vec(), size: 1, crc: crc32fast::hash(b"x") });
        assert_eq!(files_at_cap.len(), MAX_ENTRIES + 1);
        let over_cap_path = dir.join("over-cap.zip");
        std::fs::write(&over_cap_path, tests::zip(&files_at_cap)).unwrap();
        let err = extract_rom(&over_cap_path, &["gba"]).unwrap_err();
        assert!(err.contains("directory is too big"), "launch path must enforce MAX_ENTRIES: {err}");

        // 2. TOCTOU-free handle size check: even when the path on disk now points to a tiny valid zip,
        //    an already-opened handle whose underlying file exceeds MAX_ZIP is refused by its own metadata.
        let swapped = dir.join("Swapped.zip");
        let tiny_zip = tests::zip_of(&[("Small.gba", rom_bytes)]);
        std::fs::write(&swapped, &tiny_zip).unwrap();
        let mut open_handle = std::fs::OpenOptions::new().read(true).write(true).open(&swapped).unwrap();
        open_handle.set_len(MAX_ZIP + 1).unwrap();
        std::fs::remove_file(&swapped).unwrap();
        std::fs::write(&swapped, &tiny_zip).unwrap();
        let err = extract_rom_from_file(&mut open_handle, &swapped, &["gba"]).unwrap_err();
        assert!(err.contains("too big to load"), "size limit must be enforced on the opened handle: {err}");
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// A zip of stored files, for other modules' tests.
    pub(crate) fn zip_of(files: &[(&'static str, &[u8])]) -> Vec<u8> {
        zip(&files.iter().map(|(n, d)| stored(n, d)).collect::<Vec<_>>())
    }

    /// One entry of a test zip: its stored bytes, original size and CRC-32 as the archive claims them.
    pub(super) struct F {
        pub(super) name: &'static str,
        pub(super) method: u16,
        pub(super) flags: u16,
        pub(super) stored: Vec<u8>,
        pub(super) size: usize,
        pub(super) crc: u32,
    }

    /// A stored entry with the right size and CRC.
    fn stored(name: &'static str, data: &[u8]) -> F {
        F { name, method: 0, flags: 0, stored: data.to_vec(), size: data.len(), crc: crc32fast::hash(data) }
    }

    pub(super) fn zip(files: &[F]) -> Vec<u8> {
        let (mut out, mut central) = (Vec::new(), Vec::new());
        for f in files {
            let off = out.len() as u32;
            out.extend_from_slice(b"PK\x03\x04\x14\0");
            out.extend_from_slice(&f.flags.to_le_bytes());
            out.extend_from_slice(&f.method.to_le_bytes());
            out.extend_from_slice(&[0; 4]);
            out.extend_from_slice(&f.crc.to_le_bytes());
            out.extend_from_slice(&(f.stored.len() as u32).to_le_bytes());
            out.extend_from_slice(&(f.size as u32).to_le_bytes());
            out.extend_from_slice(&(f.name.len() as u16).to_le_bytes());
            out.extend_from_slice(&[0, 0]);
            out.extend_from_slice(f.name.as_bytes());
            out.extend_from_slice(&f.stored);
            central.extend_from_slice(b"PK\x01\x02\x14\0\x14\0");
            central.extend_from_slice(&f.flags.to_le_bytes());
            central.extend_from_slice(&f.method.to_le_bytes());
            central.extend_from_slice(&[0; 4]);
            central.extend_from_slice(&f.crc.to_le_bytes());
            central.extend_from_slice(&(f.stored.len() as u32).to_le_bytes());
            central.extend_from_slice(&(f.size as u32).to_le_bytes());
            central.extend_from_slice(&(f.name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]);
            central.extend_from_slice(&off.to_le_bytes());
            central.extend_from_slice(f.name.as_bytes());
        }
        let cd_at = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_at.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }

    /// Writes the zip to a file called `name` of its own and reads it with `extract_rom`.
    fn run(name: &str, files: &[F], wanted: &[&str]) -> Result<(String, Vec<u8>), String> {
        let dir = TestDir::new(&format!("zip-{name}"));
        let p = dir.join(format!("{name}.zip"));
        std::fs::write(&p, zip(files)).unwrap();
        extract_rom(&p, wanted)
    }

    fn rom() -> Vec<u8> {
        (0..5000u32).map(|i| (i * 7 % 251) as u8).collect()
    }

    fn runtime_extract(files: &[F]) -> (TestDir, Result<(), String>) {
        let dir = TestDir::new("runtime-zip");
        let source = dir.join("runtime.zip");
        std::fs::write(&source, zip(files)).unwrap();
        let result = unpack_runtime(&source, &dir.join("out"));
        (dir, result)
    }

    #[test]
    #[cfg(feature = "brick")]
    fn runtime_extraction_obeys_the_card_write_budget_across_files() {
        let data = vec![83; (256 << 10) * 2 + 17];
        let files = [stored("bin/python3", &data), stored("lib/alias", &data[..4096])];
        let start = std::time::Instant::now();
        let (dir, result) = runtime_extract(&files);
        result.unwrap();
        assert!(start.elapsed() >= std::time::Duration::from_secs_f64(
            (data.len() + 4096) as f64 / crate::update::brick_io::WRITE_RATE as f64),
            "unpacking must not burst onto the Brick card");
        assert_eq!(std::fs::read(dir.join("out/bin/python3")).unwrap(), data);
    }

    #[test]
    fn runtime_progress_reports_output_bytes_while_preparing_the_python_tree() {
        let dir = TestDir::new("runtime-progress");
        let source = dir.join("runtime.zip");
        let data = vec![83; (256 << 10) * 2 + 17];
        std::fs::write(&source, zip(&[stored("bin/python3", &data), stored("include/skip", b"header")])).unwrap();
        let seen = std::cell::RefCell::new(Vec::new());
        unpack_python_runtime_with_progress(&source, &dir.join("out"), &|done, total| seen.borrow_mut().push((done, total))).unwrap();
        assert_eq!(*seen.borrow(), vec![(0, 524305), (262144, 524305), (524288, 524305), (524305, 524305)]);
    }

    #[test]
    fn runtime_zip_extracts_all_nested_python_files_and_checks_deflated_data() {
        let data = b"binary python runtime";
        let files = [stored("bin/", b""), stored("bin/python3", data), F { name: "lib/python3.11/os.py", method: 8, stored: miniz_oxide::deflate::compress_to_vec(b"import sys", 6), ..stored("lib/python3.11/os.py", b"import sys") }, stored("README", b"licence")];
        let (dir, result) = runtime_extract(&files);
        result.unwrap();
        assert_eq!(std::fs::read(dir.join("out/bin/python3")).unwrap(), data);
        assert_eq!(std::fs::read(dir.join("out/lib/python3.11/os.py")).unwrap(), b"import sys");
        assert_eq!(std::fs::read(dir.join("out/README")).unwrap(), b"licence");
    }

    #[test]
    fn headless_runtime_skips_tests_and_build_tools_but_keeps_standard_library_caches() {
        let dir = TestDir::new("runtime-headless");
        let source = dir.join("runtime.zip");
        let files = [stored("include/python.h", b"header"), stored("share/man/python", b"manual"),
            stored("lib/python3.11/test/__pycache__/test_os.pyc", b"tests"), stored("lib/python3.11/idlelib/editor.py", b"gui"),
            stored("lib/python3.11/site-packages/pip/main.py", b"pip"), stored("lib/python3.11/os.py", b"os"),
            stored("lib/python3.11/__pycache__/os.pyc", b"cached"), stored("bin/python3", b"binary")];
        std::fs::write(&source, zip(&files)).unwrap();
        unpack_python_runtime(&source, &dir.join("out")).unwrap();
        for skipped in ["include", "share", "lib/python3.11/test", "lib/python3.11/idlelib", "lib/python3.11/site-packages"] {
            assert!(!dir.join("out").join(skipped).exists(), "avoid writing and deleting {skipped} on FAT");
        }
        assert_eq!(std::fs::read(dir.join("out/lib/python3.11/__pycache__/os.pyc")).unwrap(), b"cached");
        assert_eq!(std::fs::read(dir.join("out/lib/python3.11/os.py")).unwrap(), b"os");
        std::fs::write(&source, zip(&[stored("include/../escape", b"bad")])).unwrap();
        assert!(unpack_python_runtime(&source, &dir.join("bad")).is_err(), "excluded trees still have their paths checked");
        let mut malformed = zip(&[stored("include/python.h", b"header")]);
        malformed[0] = 0;
        std::fs::write(&source, malformed).unwrap();
        assert!(unpack_python_runtime(&source, &dir.join("bad")).is_err(), "excluded entries still have their local headers checked");
    }

    #[test]
    fn runtime_zip_rejects_unsafe_paths_before_creating_any_files() {
        for name in ["../outside", "/absolute", "a/../../outside", "a\\outside", "a/./file", "a//file", "C:/file", "bad\0file"] {
            let (dir, result) = runtime_extract(&[stored("good", b"good"), stored(name, b"bad")]);
            assert!(result.is_err(), "reject {name:?}");
            assert!(!dir.join("out/good").exists(), "validate the entire directory before writing");
        }
    }

    #[test]
    fn runtime_zip_refuses_crc_damage_and_expansion_bombs() {
        let mut corrupt = stored("bin/python3", b"binary");
        corrupt.crc ^= 1;
        assert!(runtime_extract(&[corrupt]).1.is_err());
        let oversized = F { method: 8, size: (128 << 20) + 1, ..stored("large", b"tiny") };
        assert!(runtime_extract(&[oversized]).1.is_err());
        let files: Vec<_> = ["a", "b", "c", "d", "e", "f"].into_iter().map(|name| F { method: 8, size: 128 << 20, ..stored(name, b"tiny") }).collect();
        let (dir, result) = runtime_extract(&files);
        assert!(result.is_err());
        assert!(!dir.join("out/a").exists(), "reject the total expansion before unpacking any entry");
        let corrupt = F { method: 8, stored: vec![1, 2, 3], ..stored("broken", b"binary") };
        assert!(runtime_extract(&[corrupt]).1.is_err());
    }

    #[test]
    fn runtime_zip_refuses_external_links_and_symlinks_in_existing_destinations() {
        let dir = TestDir::new("runtime-link");
        let source = dir.join("runtime.zip");
        let mut bytes = zip(&[stored("bin/python3", b"../../outside")]);
        let central = bytes.windows(4).position(|p| p == b"PK\x01\x02").unwrap();
        bytes[central + 38..central + 42].copy_from_slice(&(0o120777u32 << 16).to_le_bytes());
        std::fs::write(&source, bytes).unwrap();
        assert!(unpack_runtime(&source, &dir.join("out")).is_err());
        std::fs::write(&source, zip(&[stored("bin/python3", b"binary")])).unwrap();
        std::fs::create_dir_all(dir.join("out")).unwrap();
        std::fs::create_dir_all(dir.join("outside")).unwrap();
        #[cfg(unix)] {
            std::os::unix::fs::symlink(dir.join("outside"), dir.join("out/bin")).unwrap();
            assert!(unpack_runtime(&source, &dir.join("out")).is_err());
            assert!(!dir.join("outside/python3").exists(), "never follow an existing destination symlink");
        }
    }

    fn portable_zip(files: &[F], links: &[usize]) -> Vec<u8> {
        let mut bytes = zip(files);
        let (_, mut at, _) = end_record(&bytes).unwrap();
        for (index, file) in files.iter().enumerate() {
            if links.contains(&index) { bytes[at + 38..at + 42].copy_from_slice(&(0o120777u32 << 16).to_le_bytes()); }
            at += 46 + file.name.len();
        }
        bytes
    }

    fn portable_extract(files: &[F], links: &[usize]) -> (TestDir, Result<(), String>) {
        let dir = TestDir::new("portable-runtime");
        let source = dir.join("runtime.zip");
        std::fs::write(&source, portable_zip(files, links)).unwrap();
        let result = unpack_runtime(&source, &dir.join("out"));
        (dir, result)
    }

    #[test]
    fn portable_runtime_materializes_internal_file_links_and_forward_chains() {
        let files = [stored("lib/alias.so", b"next.so"), stored("lib/next.so", b"real.so"), stored("lib/real.so", b"library"),
            stored("bin/python3", b"../lib/real.so")];
        let (dir, result) = portable_extract(&files, &[0, 1, 3]);
        result.unwrap();
        for name in ["lib/alias.so", "lib/next.so", "lib/real.so", "bin/python3"] {
            assert_eq!(std::fs::read(dir.join("out").join(name)).unwrap(), b"library");
            assert!(!std::fs::symlink_metadata(dir.join("out").join(name)).unwrap().file_type().is_symlink(), "{name} must work without filesystem links");
        }
    }

    #[test]
    fn portable_runtime_materializes_internal_directory_links() {
        let files = [stored("alias", b"real"), stored("real/lib/module.so", b"module"), stored("real/lib/config.ini", b"config")];
        let (dir, result) = portable_extract(&files, &[0]);
        result.unwrap();
        assert_eq!(std::fs::read(dir.join("out/alias/lib/module.so")).unwrap(), b"module");
        assert_eq!(std::fs::read(dir.join("out/alias/lib/config.ini")).unwrap(), b"config");
        assert!(!std::fs::symlink_metadata(dir.join("out/alias")).unwrap().file_type().is_symlink());
    }

    #[test]
    fn portable_runtime_resolves_files_below_directory_link_prefixes() {
        let files = [stored("game/data/file", b"game data"), stored("game/copy", b"data"), stored("game/chain", b"copy/file"),
            stored("game/lib/lib.so", b"lib.so.1"), stored("game/lib/lib.so.1", b"library")];
        let (dir, result) = portable_extract(&files, &[1, 2, 3]);
        result.unwrap();
        assert_eq!(std::fs::read(dir.join("out/game/chain")).unwrap(), b"game data");
        assert_eq!(std::fs::read(dir.join("out/game/copy/file")).unwrap(), b"game data");
        assert_eq!(std::fs::read(dir.join("out/game/lib/lib.so")).unwrap(), b"library");
        assert!(!std::fs::symlink_metadata(dir.join("out/game/chain")).unwrap().file_type().is_symlink());
        let (dir, result) = portable_extract(&[stored("good", b"good"), stored("a", b"b/file"), stored("b", b"a")], &[1, 2]);
        assert!(result.unwrap_err().contains("cycle"), "directory-prefix alias cycles remain bounded");
        assert!(!dir.join("out/good").exists());
    }

    #[test]
    fn portable_runtime_refuses_external_missing_cyclic_and_damaged_links_before_writing() {
        for target in ["/outside", "../../outside", "missing", "C:/outside", "..\\outside"] {
            let (dir, result) = portable_extract(&[stored("good", b"good"), stored("lib/link", target.as_bytes())], &[1]);
            assert!(result.is_err(), "reject link target {target}");
            assert!(!dir.join("out/good").exists(), "validate all links before copying files");
        }
        let (dir, result) = portable_extract(&[stored("good", b"good"), stored("a", b"b"), stored("b", b"a")], &[1, 2]);
        assert!(result.unwrap_err().to_lowercase().contains("cycle"));
        assert!(!dir.join("out/good").exists());
        let (dir, result) = portable_extract(&[stored("real/file", b"good"), stored("real/loop", b"..")], &[1]);
        assert!(result.is_err(), "a directory alias must not recurse into its own ancestor");
        assert!(!dir.join("out/real/file").exists());
        let mut bad = stored("link", b"real"); bad.crc ^= 1;
        let (dir, result) = portable_extract(&[stored("good", b"good"), bad, stored("real", b"payload")], &[1]);
        assert!(result.is_err()); assert!(!dir.join("out/good").exists());
    }

    #[test]
    fn portable_runtime_refuses_fat_names_and_case_aliases_before_writing() {
        for name in ["bad:name", "bad*name", "bad?name", "bad\"name", "bad<name", "bad>name", "bad|name", "bad.", "bad ", "dir./file", "dir /file", "bad\tname"] {
            let (dir, result) = portable_extract(&[stored("good", b"good"), stored(name, b"bad")], &[]);
            assert!(result.is_err(), "reject FAT name {name:?}");
            assert!(!dir.join("out/good").exists());
        }
        for files in [[stored("lib/A.so", b"one"), stored("lib/a.so", b"two")], [stored("LIB/one", b"one"), stored("lib/two", b"two")], [stored("lib/ß.so", b"one"), stored("lib/ẞ.so", b"two")]] {
            let (dir, result) = portable_extract(&files, &[]);
            assert!(result.unwrap_err().to_lowercase().contains("case"), "explain case-insensitive path conflicts");
            assert!(!dir.join("out").exists());
        }
    }

    #[test]
    fn portable_runtime_refuses_case_aliases_of_existing_destination_names() {
        for folder_alias in [true, false] {
            let dir = TestDir::new("runtime-existing-case");
            let source = dir.join("runtime.zip");
            let existing = if folder_alias { "LIB" } else { "lib" };
            std::fs::create_dir_all(dir.join("out").join(existing)).unwrap();
            std::fs::write(dir.join("out").join(existing).join("One.so"), b"keep").unwrap();
            let name = if folder_alias { "lib/new.so" } else { "lib/one.so" };
            std::fs::write(&source, zip(&[stored("good", b"good"), stored(name, b"replace")])).unwrap();
            let error = unpack_runtime(&source, &dir.join("out")).unwrap_err();
            assert!(error.to_lowercase().contains("case"), "explain the existing case alias: {error}");
            assert_eq!(std::fs::read(dir.join("out").join(existing).join("One.so")).unwrap(), b"keep");
            assert!(!dir.join("out/good").exists(), "refuse the collision before copying any new files");
        }
    }

    #[cfg(unix)]
    #[test]
    fn portable_runtime_allows_case_alias_sibling_above_destination() {
        let dir = TestDir::new("runtime-parent-case-alias");
        let mnt = dir.join("mnt");
        let sdcard = mnt.join("sdcard");
        let dest = sdcard.join("pocket-ui/portmaster/.stage/runtime");
        std::fs::create_dir_all(&dest).unwrap();
        // Mirrors BaseOS's `/mnt/SDCARD -> /mnt/sdcard` compatibility symlink beside `/mnt/sdcard`.
        std::os::unix::fs::symlink(&sdcard, mnt.join("SDCARD")).unwrap();
        let source = dir.join("runtime.zip");
        std::fs::write(&source, zip(&[stored("bin/python3", b"elf"), stored("lib/libpython.so", b"so")])).unwrap();
        unpack_runtime(&source, &dest).unwrap();
        assert_eq!(std::fs::read(dest.join("bin/python3")).unwrap(), b"elf");
        assert_eq!(std::fs::read(dest.join("lib/libpython.so")).unwrap(), b"so");
        // Unpacking through the symlinked alias itself is still refused.
        let alias_dest = mnt.join("SDCARD/pocket-ui/portmaster/.stage/runtime2");
        assert!(unpack_runtime(&source, &alias_dest).is_err());
    }

    #[test]
    fn portable_runtime_explains_fat_and_compression_limits_before_writing() {
        let huge = F { method: 8, size: u32::MAX as usize, ..stored("huge", b"tiny") };
        let (dir, result) = portable_extract(&[stored("good", b"good"), huge], &[]);
        assert!(result.unwrap_err().contains("4 GiB"));
        assert!(!dir.join("out/good").exists());
        let bomb = F { method: 8, size: 1000 + 65536 + 1, stored: vec![0], ..stored("bomb", b"tiny") };
        let (dir, result) = portable_extract(&[stored("good", b"good"), bomb], &[]);
        assert!(result.unwrap_err().contains("compression ratio"));
        assert!(!dir.join("out/good").exists());
    }

    #[test]
    fn portable_runtime_limits_directory_metadata_before_building_its_link_graph() {
        let names: Vec<&'static str> = (0..70).map(|i| &*Box::leak(format!("file{i}").into_boxed_str())).collect();
        let files: Vec<_> = names.iter().map(|name| stored(name, b"tiny")).collect();
        let mut bytes = zip(&files);
        let (_, at, _) = end_record(&bytes).unwrap();
        let end = find_end(&bytes).unwrap();
        let mut central = Vec::new();
        let mut cursor = at;
        for file in &files {
            let mut entry = bytes[cursor..cursor + 46 + file.name.len()].to_vec();
            entry[32..34].copy_from_slice(&65535u16.to_le_bytes());
            central.extend(entry);
            central.extend(std::iter::repeat_n(b'x', 65535));
            cursor += 46 + file.name.len();
        }
        let mut tail = bytes[end..].to_vec();
        tail[12..16].copy_from_slice(&(central.len() as u32).to_le_bytes());
        bytes.truncate(at); bytes.extend(central); bytes.extend(tail);
        let dir = TestDir::new("runtime-metadata-limit");
        std::fs::write(dir.join("runtime.zip"), bytes).unwrap();
        let error = unpack_runtime(&dir.join("runtime.zip"), &dir.join("out")).unwrap_err();
        assert!(error.contains("directory"), "bound metadata allocations before expanding the namespace: {error}");
        assert!(!dir.join("out").exists());
    }

    #[test]
    fn portable_runtime_counts_materialized_link_copies_toward_the_expansion_limit() {
        let large = F { method: 8, size: 128 << 20, stored: vec![0; 135000], ..stored("real", b"tiny") };
        let files = [large, stored("alias1", b"real"), stored("alias2", b"real"), stored("alias3", b"real"), stored("alias4", b"real"), stored("alias5", b"real")];
        let (dir, result) = portable_extract(&files, &[1, 2, 3, 4, 5]);
        assert!(result.unwrap_err().contains("size limit"));
        assert!(!dir.join("out").exists());
    }

    #[test]
    fn refusals_are_read_from_the_directory_alone() {
        let dir = TestDir::new("zip-refusal-of");
        let put = |name: &str, bytes: &[u8]| {
            let p = dir.join(name);
            std::fs::write(&p, bytes).unwrap();
            p
        };
        assert_eq!(refusal_of(&put("Good.zip", &zip(&[stored("Good.gba", b"ROM")])), &["gba"], false), None);
        let readme = put("Readme only.zip", &zip(&[stored("readme.txt", b"hi")]));
        assert_eq!(refusal_of(&readme, &["gba"], false).as_deref(), Some(message("none", "Readme only.zip").as_str()));
        assert_eq!(refusal_of(&readme, &["gba"], true), None, "an arcade set is many files by design");
        let cut = zip(&[stored("Cut.gba", &[7; 100])]);
        let cut = put("Cut.zip", &cut[..40]);
        assert_eq!(refusal_of(&cut, &["gba"], true).as_deref(), Some(message("incomplete", "Cut.zip").as_str()));
        assert!(refusal_of(&put("Two.zip", &zip(&[stored("A.gba", b"A"), stored("B.gba", b"B")])), &["gba"], false).unwrap().contains("holds 2 game files"));
    }

    #[test]
    fn a_valid_zip_with_one_rom_comes_out_whole() {
        let rom = rom();
        let packed = miniz_oxide::deflate::compress_to_vec(&rom, 6);
        let f = F { name: "Games/Sonic.md", method: 8, flags: 0, stored: packed, size: rom.len(), crc: crc32fast::hash(&rom) };
        let (name, data) = run("one", &[f], &["md", "bin"]).unwrap();
        assert_eq!((name.as_str(), data == rom), ("Sonic.md", true), "deflated, without its folder");
        assert_eq!(run("stored", &[stored("only.rom", b"abc")], &["md"]).unwrap(), ("only.rom".to_string(), b"abc".to_vec()), "stored; no wanted extension: the one file");
    }

    #[test]
    fn a_readme_or_pictures_next_to_the_rom_do_not_matter() {
        let rom = rom();
        let files = [
            stored("readme.txt", b"hi"),
            stored("__MACOSX/._Sonic.md", b"x"),
            stored("Sonic.md", &rom),
            stored("cover.JPG", b"jpeg"),
            stored("Sonic.nfo", b"info"),
        ];
        let (name, data) = run("readme", &files, &["md"]).unwrap();
        assert_eq!((name.as_str(), data == rom), ("Sonic.md", true));
        // The same when the core's list does not name the extension: the one file that is no readme.
        let (name, _) = run("readme2", &files, &["bin"]).unwrap();
        assert_eq!(name, "Sonic.md");
    }

    #[test]
    fn two_games_in_one_zip_are_refused_whatever_their_order() {
        let files = [stored("Game (USA).md", b"one"), stored("Game (Europe).md", b"two")];
        let e = run("multi", &files, &["md"]).unwrap_err();
        assert_eq!(e, "multi.zip holds 2 game files. Unpack it on a computer and keep only the one you want.");
        assert!(is_refusal(&e));
        // A readme does not make it two; a third game makes it three.
        let files = [stored("a.md", b"1"), stored("b.md", b"2"), stored("c.md", b"3"), stored("readme.txt", b"r")];
        assert!(run("multi3", &files, &["md"]).unwrap_err().starts_with("multi3.zip holds 3 game files."));
        // No wanted extension and two unknown files: still not a guess.
        let files = [stored("a.rom", b"1"), stored("b.rom", b"2")];
        assert!(is_refusal(&run("multi4", &files, &["md"]).unwrap_err()));
    }

    #[test]
    fn the_crc_comes_from_the_directory_without_unpacking() {
        let rom = rom();
        let packed = miniz_oxide::deflate::compress_to_vec(&rom, 6);
        let dir = TestDir::new("zipcrc");
        let p = dir.join("game.zip");
        // The stored CRC is what counts: a made-up one comes back as it is, so nothing was unpacked to work it out.
        let files = [stored("readme.txt", b"hi"), F { name: "Game (USA).gba", method: 8, flags: 0, stored: packed, size: rom.len(), crc: 0x1234_5678 }];
        std::fs::write(&p, zip(&files)).unwrap();
        assert_eq!(rom_crc(&p, &[]), Some((0x1234_5678, rom.len() as u64)));
        // A directory longer than the last 64 KB read first: 3,000 readmes with long names and the game.
        let names: Vec<&'static str> = (0..3000).map(|i| &*Box::leak(format!("docs/a-rather-long-folder-name/readme-{i:04}.txt").into_boxed_str())).collect();
        let mut files: Vec<F> = names.iter().map(|n| stored(n, b"r")).collect();
        files.push(stored("Game (USA).gba", &rom));
        let z = zip(&files);
        assert!(z.len() > 3 * 65536);
        std::fs::write(&p, z).unwrap();
        assert_eq!(rom_crc(&p, &[]), Some((crc32fast::hash(&rom), rom.len() as u64)));
        // Two games, no zip at all, no file: no checksum.
        std::fs::write(&p, zip(&[stored("a.gba", b"1"), stored("b.gba", b"2")])).unwrap();
        assert_eq!(rom_crc(&p, &[]), None);
        std::fs::write(&p, b"not a zip").unwrap();
        assert_eq!(rom_crc(&p, &[]), None);
        assert_eq!(rom_crc(&dir.join("gone.zip"), &[]), None);
    }

    #[test]
    fn a_zip_without_a_game_says_so() {
        let e = run("texts", &[stored("readme.txt", b"hi"), stored("cover.png", b"p")], &["md"]).unwrap_err();
        assert_eq!(e, "There is no game file in texts.zip. Check that it is the right file.");
        assert!(is_refusal(&e));
        let e = run("empty", &[], &["md"]).unwrap_err();
        assert_eq!(e, "empty.zip is empty. Check that it is the right file.");
    }

    #[test]
    fn bytes_that_do_not_match_the_crc_are_refused() {
        let mut f = stored("x.md", b"some game");
        f.crc ^= 1;
        let e = run("crc", &[f], &["md"]).unwrap_err();
        assert_eq!(e, "crc.zip is damaged: the game inside doesn't match its checksum. Copy the file to the SD card again.");
        assert!(is_refusal(&e));
        // One flipped byte in a stored entry, the claimed CRC being the original's.
        let mut f = stored("x.md", &rom());
        f.stored[100] ^= 0x40;
        assert!(run("crc2", &[f], &["md"]).unwrap_err().contains("checksum"));
        // Deflated data that unpacks to something else of the same length.
        let mut other = rom();
        other[7] ^= 1;
        let f = F { name: "x.md", method: 8, flags: 0, stored: miniz_oxide::deflate::compress_to_vec(&other, 6), size: other.len(), crc: crc32fast::hash(&rom()) };
        assert!(run("crc3", &[f], &["md"]).unwrap_err().contains("checksum"));
    }

    #[test]
    fn an_unsupported_method_is_named_not_guessed() {
        for method in [9, 12, 14, 93, 98] {
            let f = F { method, ..stored("x.md", b"abc") };
            let e = run("method", &[f], &["md"]).unwrap_err();
            assert_eq!(e, "method.zip is packed in a way pocket-core can't open. Pack it again as a normal zip file, or copy the game file itself.");
            assert!(is_refusal(&e));
        }
    }

    #[test]
    fn an_encrypted_entry_is_named_not_unpacked_to_noise() {
        // The traditional password flag, and WinZip's AES (method 99).
        for (flags, method) in [(1, 8), (1, 0), (0x41, 99), (0, 99)] {
            let f = F { flags, method, ..stored("x.md", b"abc") };
            let e = run("secret", &[f], &["md"]).unwrap_err();
            assert_eq!(e, "secret.zip is password-protected, and pocket-core can't open it. Unpack it on a computer and copy the game file itself.");
            assert!(is_refusal(&e));
        }
    }

    #[test]
    fn damaged_zips_are_errors_not_crashes() {
        let dir = TestDir::new("zip-bad");
        let p = dir.join("c.zip");
        std::fs::write(&p, b"PK\x03\x04 not really").unwrap();
        let e = extract_rom(&p, &[]).unwrap_err();
        assert_eq!(e, "c.zip is damaged or not complete. Copy the file to the SD card again.");
        assert!(is_refusal(&e), "no end record: cut off on the way, nothing would open it (VDEV-ROUND-2026-10-25)");
        // A good zip cut short, as an interrupted copy leaves it.
        let whole = zip(&[stored("Pipes.sfc", &[7; 4000])]);
        std::fs::write(&p, &whole[..whole.len() / 2]).unwrap();
        assert!(is_refusal(&extract_rom(&p, &["sfc"]).unwrap_err()));
        // An end record whose directory can't be read (ZIP64 and the like): RetroArch may still open it.
        let mut odd = whole.clone();
        let at = odd.len() - 22 + 16;
        odd[at..at + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        std::fs::write(&p, &odd).unwrap();
        let e = extract_rom(&p, &["sfc"]).unwrap_err();
        assert_eq!(e, "not a valid zip file");
        assert!(!is_refusal(&e), "an unreadable zip may still open elsewhere (RetroArch)");
        let f = F { method: 8, stored: vec![1, 2, 3], size: 100, ..stored("x.md", b"") };
        let e = run("short", &[f], &["md"]).unwrap_err();
        assert_eq!(e, "the zip file is damaged");
        assert!(!is_refusal(&e));
        assert!(!is_refusal("Final Quest could not load /storage/roms/md/x.md"));
    }

    #[test]
    fn selected_entry_matches_enforces_entry_cap_and_input_output_budgets() {
        let dir = TestDir::new("zip-stream-budget");

        // 1. Archive with many small clutter entries (within MAX_STREAM_ENTRIES) + 1 ROM still verifies cleanly.
        let rom_bytes = b"VALID-GBA-ROM-BYTES";
        let rom_md5 = crate::md5::hex(rom_bytes);
        let names_ok: Vec<&'static str> = (0..500).map(|i| &*Box::leak(format!("notes/note-{i:04}.txt").into_boxed_str())).collect();
        let mut ok_files: Vec<F> = names_ok.iter().map(|n| stored(n, b"tiny")).collect();
        ok_files.push(stored("Game.gba", rom_bytes));
        let ok_path = dir.join("many-ok.zip");
        std::fs::write(&ok_path, zip(&ok_files)).unwrap();
        assert!(selected_entry_matches(
            &ok_path,
            &["gba"],
            64 << 10,
            crate::md5::Md5::default,
            |m, c| m.update(c),
            |m| m.finish_hex() == rom_md5,
        ));

        // 2. Archive exceeding MAX_STREAM_ENTRIES tiny entries is rejected immediately.
        let names_over: Vec<&'static str> = (0..MAX_STREAM_ENTRIES).map(|i| &*Box::leak(format!("notes/x-{i:04}.txt").into_boxed_str())).collect();
        let mut over_files: Vec<F> = names_over.iter().map(|n| stored(n, b"a")).collect();
        over_files.push(stored("Game.gba", rom_bytes));
        assert!(over_files.len() > MAX_STREAM_ENTRIES);
        let over_path = dir.join("too-many.zip");
        std::fs::write(&over_path, zip(&over_files)).unwrap();
        assert!(
            !selected_entry_matches(
                &over_path,
                &["gba"],
                1 << 20,
                crate::md5::Md5::default,
                |m, c| m.update(c),
                |m| m.finish_hex() == rom_md5,
            ),
            "archives above MAX_STREAM_ENTRIES must be rejected",
        );

        // 3. Shared input budget: deflate stream made of many 0-output stored blocks + tiny payload
        //    (uncompressed size = 5 bytes, compressed size > 4 KiB) is aborted when max_bytes < compressed size.
        let mut padded_deflate = Vec::new();
        for _ in 0..1000 {
            // Non-final stored block of length 0: header 0x00, LEN=0x0000, NLEN=0xFFFF (5 compressed bytes, 0 output bytes).
            padded_deflate.extend_from_slice(&[0x00, 0x00, 0x00, 0xFF, 0xFF]);
        }
        // Final stored block containing b"hello" (5 bytes).
        padded_deflate.extend_from_slice(&[0x01, 0x05, 0x00, 0xFA, 0xFF]);
        padded_deflate.extend_from_slice(b"hello");
        let padded_entry = F {
            name: "Padded.gba",
            method: 8,
            flags: 0,
            stored: padded_deflate.clone(),
            size: 5,
            crc: crc32fast::hash(b"hello"),
        };
        let padded_path = dir.join("padded-deflate.zip");
        std::fs::write(&padded_path, zip(&[padded_entry])).unwrap();
        let hello_md5 = crate::md5::hex(b"hello");
        assert!(
            !selected_entry_matches(
                &padded_path,
                &["gba"],
                1024,
                crate::md5::Md5::default,
                |m, c| m.update(c),
                |m| m.finish_hex() == hello_md5,
            ),
            "deflate stream exceeding compressed input budget must be rejected even with tiny output",
        );
        assert!(
            selected_entry_matches(
                &padded_path,
                &["gba"],
                padded_deflate.len() as u64,
                crate::md5::Md5::default,
                |m, c| m.update(c),
                |m| m.finish_hex() == hello_md5,
            ),
            "same stream succeeds once compressed input fits the budget",
        );
    }

    #[test]
    fn rom_head_reads_prefix_safely_and_rejects_corrupt_or_oversized_streams() {
        let dir = crate::testutil::TestDir::new("archive-rom-head");
        let mut rom = vec![0xCDu8; 256 << 10];
        rom[..8].copy_from_slice(&[0x80, 0x37, 0x12, 0x40, 0xAA, 0xBB, 0xCC, 0xDD]);
        let crc = crc32fast::hash(&rom);

        // Stored zip: returns exact 64-byte prefix.
        let stored_zip = dir.join("Stored.zip");
        std::fs::write(&stored_zip, zip(&[F { name: "Game.z64", method: 0, flags: 0, stored: rom.clone(), size: rom.len(), crc }])).unwrap();
        assert_eq!(rom_head(&stored_zip, &["z64", "v64", "n64"], 64).as_deref(), Some(&rom[..64]));

        // Deflated zip with readme alongside: streams only the 64-byte prefix of the ROM entry.
        let packed = miniz_oxide::deflate::compress_to_vec(&rom, 6);
        let deflated_zip = dir.join("Deflated.zip");
        std::fs::write(
            &deflated_zip,
            zip(&[
                F { name: "readme.txt", method: 0, flags: 0, stored: b"notes".to_vec(), size: 5, crc: crc32fast::hash(b"notes") },
                F { name: "Game.z64", method: 8, flags: 0, stored: packed.clone(), size: rom.len(), crc },
            ]),
        )
        .unwrap();
        assert_eq!(rom_head(&deflated_zip, &["z64", "v64", "n64"], 64).as_deref(), Some(&rom[..64]));

        // Multi-game zip and encrypted zip are refused.
        let multi_zip = dir.join("Multi.zip");
        std::fs::write(
            &multi_zip,
            zip(&[
                F { name: "A.z64", method: 0, flags: 0, stored: rom[..64].to_vec(), size: 64, crc: crc32fast::hash(&rom[..64]) },
                F { name: "B.z64", method: 0, flags: 0, stored: rom[..64].to_vec(), size: 64, crc: crc32fast::hash(&rom[..64]) },
            ]),
        )
        .unwrap();
        assert_eq!(rom_head(&multi_zip, &["z64"], 64), None);

        let enc_zip = dir.join("Encrypted.zip");
        std::fs::write(&enc_zip, zip(&[F { name: "A.z64", method: 8, flags: 1, stored: packed, size: rom.len(), crc }])).unwrap();
        assert_eq!(rom_head(&enc_zip, &["z64"], 64), None);

        // Zero-output deflate stream exceeding the head input budget (64 KiB) is rejected instead of stalling.
        let mut bomb = Vec::with_capacity(20_000 * 5 + 10);
        for _ in 0..20_000 {
            bomb.extend_from_slice(&[0x00, 0x00, 0x00, 0xFF, 0xFF]);
        }
        bomb.extend_from_slice(&[0x01, 0x04, 0x00, 0xFB, 0xFF]);
        bomb.extend_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        let bomb_zip = dir.join("Bomb.zip");
        std::fs::write(
            &bomb_zip,
            zip(&[F { name: "Bomb.z64", method: 8, flags: 0, stored: bomb, size: 4, crc: crc32fast::hash(&[0x80, 0x37, 0x12, 0x40]) }]),
        )
        .unwrap();
        assert_eq!(rom_head(&bomb_zip, &["z64"], 64), None, "zero-output deflate stream over head budget must fail fast");

        // Zero max_bytes returns None.
        assert_eq!(rom_head(&stored_zip, &["z64"], 0), None);
    }
}
