//! PlayStation discs recognised by the **serial on the disc** instead of its file name: a PlayStation 1 or 2 image
//! whose file is called by its serial or by junk ("SLES_556.73.Something.iso", "SLUS_209.46.iso") shows the game's
//! name ("Final Fantasy VII"), gets its facts and is looked up in the libretro thumbnail collection under that name —
//! the same flow as a cartridge recognised by its checksum (`rom_id`).
//!
//! **The serial.** A PlayStation disc says which program it boots in its ISO 9660 file `SYSTEM.CNF`:
//! `BOOT = cdrom0:\SLES_556.73;1` (PS1) or `BOOT2 = cdrom0:\SLUS_209.46;1` (PS2), which is `SLES-55673` the way the
//! lists write it ([`normalize`]). Read from the image with a few sector reads: the layout of the image (one 37 KB
//! read at the start), the volume descriptor at sector 16, the root directory and that one file — tens of KB, never
//! the whole image, no matter how big it is. Supported are a plain `.iso`, a `.bin` (2048-byte sectors, or a
//! MODE2/2352 PlayStation dump with its 2048 bytes of user data inside the sector), a `.cue` and an `.m3u` that
//! name them. A `.chd`, `.cso` or `.pbp` is not opened (its packing would have to be undone first): such a game
//! keeps its file name, cleaned up ([`clean_stem`]). Done by the thread that recognises the cartridges
//! ([`crate::rom_id::run_until`]), never on the UI thread, and kept in `<data>/identify/discs.tsv` by path, size and
//! modification time, so each image is read once.
//!
//! **The name.** libretro-database's Redump DAT of the system ("Sony - PlayStation", "Sony - PlayStation 2") names
//! every release with its serial (`game ( name "…" serial "SLUS-20946" … )`). It is downloaded once when the Pocket
//! is online, kept as `<data>/identify/<list>.serials.tsv` (serial, name) and fetched again after
//! [`DAT_MAX_AGE`], exactly like the No-Intro lists of the cartridge systems. The name it gives is the one the
//! thumbnail collection files the pictures under (`covers::pick`) and the one the offline game list matches best
//! (`gamedb`); the shelf shows it without its region tags ([`shelf_name`]). A serial no list knows leaves the file
//! name, without a serial prefix in front of it.

use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::rom_id::{Names, DAT_MAX_AGE};

/// The libretro-database Redump DAT of a disc system — also the name of its folder in the libretro thumbnail
/// collection — or None for a system this reader does not know.
pub fn dat(system: &str) -> Option<&'static str> {
    match system {
        "psx" => Some("Sony - PlayStation"),
        "ps2" => Some("Sony - PlayStation 2"),
        _ => None,
    }
}

/// Whether `dat` is one of the Redump lists (which the serial reader maps, while `rom_id` maps the No-Intro ones).
pub fn is_disc_dat(dat: &str) -> bool {
    ["Sony - PlayStation", "Sony - PlayStation 2"].contains(&dat)
}

const SOURCE: &str = "https://raw.githubusercontent.com/libretro/libretro-database/master/metadat/redump";

/// Where libretro-database keeps that list.
pub fn dat_url(dat: &str) -> String {
    format!("{SOURCE}/{}.dat", crate::covers::percent_encode(dat))
}

/// How a system's discs say their serial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// PlayStation 1 and 2: `SYSTEM.CNF`'s boot line (a `.pbp`: its `DISC_ID`).
    PlayStation,
    /// PSP: `UMD_DATA.BIN` in the root ("ULUS-10041|…"), a `.pbp`'s `DISC_ID`.
    Psp,
    /// Sega Saturn: the product number at 0x20 of sector 0 ("SEGA SEGASATURN ").
    Saturn,
    /// Sega CD / Mega-CD: the product code at 0x183 of sector 0 ("SEGADISCSYSTEM  ", "GM T-93175 -00").
    SegaCd,
    /// Dreamcast: the product number at 0x40 of `IP.BIN`, sector 0 of track 3 ("SEGA SEGAKATANA ").
    Dreamcast,
    /// GameCube and Wii: the disc's six-letter id at 0 ("GALE01"), checked by the disc's magic word.
    Nintendo,
    /// Nintendo 3DS: the NCCH product code at 0x150 of partition 0 ("CTR-P-AMKP", "KTR-P-BFGE").
    Nintendo3ds,
    /// Nintendo DS: the 4-byte game code at 0x0C, checked by the Nintendo logo CRC at 0x15C ("NTR-IPKE", "TWL-IRBO").
    NintendoDs,
}

/// The family of a system whose media this reader reads a serial off; None for one it doesn't (PC Engine CD, Neo Geo
/// CD, 3DO: no serial on the disc; such games are looked up by their name).
pub fn family(system: &str) -> Option<Family> {
    Some(match system {
        "psx" | "ps1" | "playstation" | "ps2" => Family::PlayStation,
        "psp" => Family::Psp,
        "saturn" => Family::Saturn,
        "segacd" | "megacd" | "megacdjp" => Family::SegaCd,
        "dreamcast" => Family::Dreamcast,
        "gamecube" | "gc" | "wii" => Family::Nintendo,
        "3ds" | "n3ds" => Family::Nintendo3ds,
        "nds" => Family::NintendoDs,
        _ => return None,
    })
}

/// A product code off a Sega or Nintendo disc: uppercase letters, digits and dashes, 4 to 16 of them, with a digit.
fn product_code(raw: &[u8]) -> Option<String> {
    let text: String = String::from_utf8_lossy(raw).trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_ascii_uppercase();
    let code: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let fine = (4..=16).contains(&code.len()) && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && code.chars().any(|c| c.is_ascii_digit());
    fine.then_some(code)
}

/// The serial as ScreenScraper's `serialnum` is sent: a PlayStation or PSP serial with its dash back ("SLUS20946" →
/// "SLUS-20946", the way Redump and the boxes write it); the Sega and Nintendo codes as the disc has them.
pub fn api_serial(system: &str, serial: &str) -> String {
    match family(system) {
        Some(Family::PlayStation | Family::Psp) => {
            let letters = serial.bytes().take_while(u8::is_ascii_alphabetic).count();
            if letters > 0 && letters < serial.len() {
                format!("{}-{}", &serial[..letters], &serial[letters..])
            } else {
                serial.to_string()
            }
        }
        _ => serial.to_string(),
    }
}

/// Sector 0's user data of a Sega disc's data track: by its ISO 9660 layout, or (no file system at sector 16, as on
/// some Sega CD and Dreamcast discs) by the magic words at the start of each layout's first sector.
fn sega_header(f: &mut (impl Read + Seek), magics: &[&[u8]]) -> io::Result<Option<Vec<u8>>> {
    let layouts: Vec<Layout> = match Layout::detect(f)? {
        Some(l) => vec![l],
        None => Layout::ALL.to_vec(),
    };
    for l in layouts {
        let s0 = l.read(f, 0, SECTOR_DATA)?;
        if magics.iter().any(|m| s0.starts_with(m)) {
            return Ok(Some(s0));
        }
    }
    Ok(None)
}

/// The serial a family's disc says, from what [`crate::disc_image::open`] opened.
fn serial_in(family: Family, opened: crate::disc_image::Opened) -> io::Result<Option<String>> {
    use crate::disc_image::Opened;
    Ok(match (family, opened) {
        (Family::PlayStation, Opened::Track(mut f)) => serial_on(&mut f)?,
        (Family::PlayStation | Family::Psp, Opened::Sfo(sfo)) => crate::disc_image::sfo_value(&sfo, "DISC_ID").as_deref().and_then(normalize),
        (Family::Psp, Opened::Track(mut f)) => {
            let Some(layout) = Layout::detect(&mut f)? else { return Ok(None) };
            let umd = root_file(&mut f, layout, b"UMD_DATA.BIN", 256)?.unwrap_or_default();
            let text = String::from_utf8_lossy(&umd);
            text.split('|').next().and_then(normalize)
        }
        (Family::Saturn, Opened::Track(mut f)) => sega_header(&mut f, &[b"SEGA SEGASATURN".as_slice()])?.and_then(|h| product_code(&h[0x20..0x2A])),
        (Family::Dreamcast, Opened::Track(mut f)) => sega_header(&mut f, &[b"SEGA SEGAKATANA".as_slice()])?.and_then(|h| product_code(&h[0x40..0x4A])),
        (Family::SegaCd, Opened::Track(mut f)) => sega_header(&mut f, &[b"SEGADISCSYSTEM".as_slice(), b"SEGABOOTDISC", b"SEGADISC", b"SEGADATADISC"])?
            // "GM T-93175 -00": the code after the kind ("GM", "AI"), without its version.
            .and_then(|h| product_code(h[0x183..0x18E].split(|b| *b == b' ').next().unwrap_or_default())),
        (Family::Nintendo, Opened::Header(h)) => nintendo_id(&h),
        (Family::Nintendo, Opened::Track(mut f)) => {
            let mut h = [0u8; 0x80];
            let n = read_at(&mut f, 0, &mut h)?;
            nintendo_id(&h[..n])
        }
        (Family::Nintendo3ds, Opened::Track(mut f)) => nintendo_3ds_id(&mut f)?,
        (Family::NintendoDs, Opened::Track(mut f)) => nintendo_ds_id(&mut f)?,
        _ => None,
    })
}

/// A GameCube or Wii disc's id ("GALE01"), when the disc's magic word is where it belongs.
fn nintendo_id(h: &[u8]) -> Option<String> {
    let magic = |at: usize, word: u32| h.get(at..at + 4) == Some(word.to_be_bytes().as_slice());
    if !(magic(0x1C, 0xC233_9F3D) || magic(0x18, 0x5D1C_9EA3)) {
        return None;
    }
    let id = h.get(..6)?;
    id.iter().all(u8::is_ascii_alphanumeric).then(|| String::from_utf8_lossy(id).to_ascii_uppercase())
}

/// A 3DS card or CXI image's NCCH product code ("CTR-P-AMKP", "KTR-P-BFGE"): NCSD partition 0's NCCH header, or an
/// NCCH header directly at offset 0.
fn nintendo_3ds_id(f: &mut (impl Read + Seek)) -> io::Result<Option<String>> {
    let mut head = [0u8; 0x200];
    if read_at(f, 0, &mut head)? < 0x160 {
        return Ok(None);
    }
    let ncch = match &head[0x100..0x104] {
        b"NCCH" => head,
        b"NCSD" => {
            let part0 = u64::from(u32::from_le_bytes([head[0x120], head[0x121], head[0x122], head[0x123]])) * 0x200;
            let mut part = [0u8; 0x200];
            if read_at(f, part0, &mut part)? < 0x160 || &part[0x100..0x104] != b"NCCH" {
                return Ok(None);
            }
            part
        }
        _ => return Ok(None),
    };
    let raw = &ncch[0x150..0x160];
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    let code = String::from_utf8_lossy(&raw[..end]).trim().to_ascii_uppercase();
    let ok = (code.starts_with("CTR-") || code.starts_with("KTR-"))
        && (8..=16).contains(&code.len())
        && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && code.rsplit('-').next().is_some_and(|g| g.len() == 4 && g.bytes().all(|b| b.is_ascii_alphanumeric()));
    Ok(ok.then_some(code))
}

/// A Nintendo DS card image's serial ("NTR-AMCP", "TWL-IRBO"), verified by the retail Nintendo logo CRC (0xCF56 at
/// 0x15C).
fn nintendo_ds_id(f: &mut (impl Read + Seek)) -> io::Result<Option<String>> {
    let mut head = [0u8; 0x160];
    if read_at(f, 0, &mut head)? < 0x160 || head[0x15C..0x15E] != [0x56, 0xCF] {
        return Ok(None);
    }
    let game = &head[0x0C..0x10];
    if !game.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
        return Ok(None);
    }
    let prefix = if head[0x12] & 0x02 != 0 { "TWL" } else { "NTR" };
    Ok(Some(format!("{prefix}-{}", String::from_utf8_lossy(game))))
}

/// Resolves and opens the verified regular image handle a system's serial is read from: loose Nintendo 3DS and DS
/// ROMs always use their direct file path with matching extensions (never following disc sheets); optical disc systems
/// follow sheets strictly confined to the entry sheet's directory.
pub fn resolve_for(family: Family, rom: &Path, stop: &impl Fn() -> bool) -> io::Result<Option<crate::disc_image::ResolvedSource>> {
    match family {
        Family::Nintendo3ds => crate::disc_image::resolve_direct(rom, &["3ds", "cci", "cxi", "app"], stop),
        Family::NintendoDs => crate::disc_image::resolve_direct(rom, &["nds", "dsi"], stop),
        _ => crate::disc_image::resolve_of(rom, family == Family::Dreamcast, stop),
    }
}

/// Resolves the image file a system's serial is read from: loose Nintendo 3DS and DS ROMs always use their direct file
/// path with matching extensions (never following disc sheets); optical disc systems follow sheets strictly confined to
/// the sheet's directory.
pub fn source_for(family: Family, rom: &Path, stop: &impl Fn() -> bool) -> Option<crate::disc_image::Source> {
    resolve_for(family, rom, stop).ok().flatten().map(|r| r.source)
}

/// The serial of a game file of `system`: its sheets followed, its image opened once, its header read from the same
/// verified handle. `Ok(None)`: a system or format this reader doesn't read, or a disc without a serial; an error: a
/// file that could not be read now.
pub fn serial_for(system: &str, rom: &Path, stop: &impl Fn() -> bool) -> io::Result<Option<String>> {
    let Some(family) = family(system) else { return Ok(None) };
    let Some(resolved) = resolve_for(family, rom, stop)? else { return Ok(None) };
    serial_from_resolved(family, resolved, stop)
}

pub(crate) fn serial_from_resolved(
    family: Family,
    resolved: crate::disc_image::ResolvedSource,
    stop: &impl Fn() -> bool,
) -> io::Result<Option<String>> {
    let opened = crate::disc_image::open_resolved(resolved, family == Family::Dreamcast, stop)?;
    match opened {
        Some(o) => serial_in(family, o).or_else(|e| if e.kind() == io::ErrorKind::Unsupported { Ok(None) } else { Err(e) }),
        None => Ok(None),
    }
}

/// The 2048 bytes of a sector that hold the file system.
const SECTOR_DATA: usize = 2048;
/// The root directory is read up to here (a real one is a few sectors; a thousand games fit).
const DIR_MAX: usize = 64 << 10;
/// SYSTEM.CNF is a few hundred bytes; this is the most that is read of it.
const CNF_MAX: usize = 8 << 10;

// ---- reading the serial off a disc image -------------------------------------------------------------------------

/// How a disc image stores its sectors: the sector size and where the 2048 bytes of user data start inside one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    sector: u64,
    data: u64,
}

impl Layout {
    /// A plain ISO (2048-byte sectors), a PlayStation MODE2/2352 dump, MODE1/2352 (Sega), and MODE2/2336 (a `.cue`'s
    /// `MODE2/2336` track: the 2048 bytes after an 8-byte subheader).
    const ALL: [Layout; 4] = [Layout { sector: 2048, data: 0 }, Layout { sector: 2352, data: 24 }, Layout { sector: 2352, data: 16 }, Layout { sector: 2336, data: 8 }];

    /// The layout of the image, told by where the file system's first volume descriptor stands (`CD001` at sector
    /// 16); None for a file that is no ISO 9660 image at all.
    fn detect(f: &mut (impl Read + Seek)) -> io::Result<Option<Layout>> {
        // Only the five bytes where each layout has its "CD001", never the disc's empty start: a CHD may keep those zeros
        // in a codec this reader doesn't have (chdman packs an all-zero hunk with FLAC, chdman 0.264).
        for layout in Layout::ALL {
            let mut magic = [0u8; 5];
            match read_at(f, 16 * layout.sector + layout.data + 1, &mut magic) {
                Ok(5) if &magic == b"CD001" => return Ok(Some(layout)),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::Unsupported => {}
                Err(e) => return Err(e),
            }
        }
        Ok(None)
    }

    /// User data from sector `lba` on, `len` bytes at most ([`DIR_MAX`]), sector by sector (the headers of a raw
    /// dump are skipped, so what comes back is the file system as a plain ISO has it).
    fn read(&self, f: &mut (impl Read + Seek), lba: u64, len: usize) -> io::Result<Vec<u8>> {
        let len = len.min(DIR_MAX);
        let mut out = Vec::with_capacity(len.min(SECTOR_DATA));
        let mut raw = vec![0u8; self.sector as usize];
        let mut lba = lba;
        while out.len() < len {
            if read_at(f, lba * self.sector, &mut raw)? < raw.len() {
                break;
            }
            let take = (len - out.len()).min(SECTOR_DATA);
            out.extend_from_slice(&raw[self.data as usize..self.data as usize + take]);
            lba += 1;
        }
        Ok(out)
    }
}

/// Fills `buf` from `at` on as far as the file goes.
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

/// A little-endian 32-bit number of an ISO 9660 record (the small half of its both-endian pair).
fn le32(b: &[u8]) -> u64 {
    u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// `SYSTEM.CNF`'s text from the image, and the volume identifier of the image as a fallback for a disc whose boot
/// file is missing; either may be empty. `l` is the layout [`Layout::detect`] found.
fn boot_text(f: &mut (impl Read + Seek), l: Layout) -> io::Result<(String, String)> {
    let pvd = l.read(f, 16, SECTOR_DATA)?;
    if pvd.len() < SECTOR_DATA || pvd[0] != 1 || &pvd[1..6] != b"CD001" {
        return Ok((String::new(), String::new()));
    }
    let volume = String::from_utf8_lossy(&pvd[40..72]).trim().to_string();
    let text = root_file(f, l, b"SYSTEM.CNF", CNF_MAX)?.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    Ok((text, volume))
}

/// A file in the image's root directory, at most `max` bytes of it; None when the image has none of that name.
fn root_file(f: &mut (impl Read + Seek), l: Layout, wanted: &[u8], max: usize) -> io::Result<Option<Vec<u8>>> {
    let pvd = l.read(f, 16, SECTOR_DATA)?;
    if pvd.len() < SECTOR_DATA || pvd[0] != 1 || &pvd[1..6] != b"CD001" {
        return Ok(None);
    }
    // The root directory's record: its extent and how long it is.
    let (extent, size) = (le32(&pvd[156 + 2..]), le32(&pvd[156 + 10..]) as usize);
    let dir = l.read(f, extent, size.min(DIR_MAX))?;
    let mut found = None;
    let mut at = 0;
    while at < dir.len() {
        let len = dir[at] as usize;
        // No record here: the next sector starts the next block of records.
        if len == 0 {
            at = (at / SECTOR_DATA + 1) * SECTOR_DATA;
            continue;
        }
        if let Some(rec) = dir.get(at..at + len) {
            let name = rec.get(33..33 + rec.get(32).copied().unwrap_or(0) as usize).unwrap_or_default();
            if rec.len() > 25 && rec[25] & 0x02 == 0 && name_is(name, wanted) {
                found = Some((le32(&rec[2..]), le32(&rec[10..]) as usize));
                break;
            }
        }
        at += len;
    }
    match found {
        Some((extent, size)) => Ok(Some(l.read(f, extent, size.min(max))?)),
        None => Ok(None),
    }
}

/// Whether an ISO 9660 file identifier names `wanted` ("SYSTEM.CNF;1" is "SYSTEM.CNF", ignoring case).
fn name_is(name: &[u8], wanted: &[u8]) -> bool {
    let stem = name.split(|b| *b == b';').next().unwrap_or_default();
    stem.len() == wanted.len() && stem.iter().zip(wanted).all(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// The serial on the disc: `SYSTEM.CNF`'s `BOOT`/`BOOT2` line, else the image's volume identifier when that is a
/// serial. None for a disc without either.
fn serial_on(f: &mut (impl Read + Seek)) -> io::Result<Option<String>> {
    let Some(layout) = Layout::detect(f)? else { return Ok(None) };
    let (cnf, volume) = boot_text(f, layout)?;
    Ok(parse_cnf(&cnf).or_else(|| normalize(&volume)))
}

/// The serial of the PlayStation disc image at `rom` as the lists write it without dashes and dots ("SLES55673"),
/// read with a few sector reads ([`serial_for`] for any system). None for a disc without a serial, for a format this
/// reader does not open (a `.zso`, a CHD in zstd) and for a file that is no disc image: those keep their file name.
/// An error is a file that could not be read (tried again next time).
pub fn serial_of(rom: &Path) -> io::Result<Option<String>> {
    serial_for("psx", rom, &|| false)
}

/// The serial in a `SYSTEM.CNF`: its `BOOT` (PlayStation 1) or `BOOT2` (PlayStation 2) line,
/// `BOOT = cdrom0:\SLES_556.73;1`.
pub fn parse_cnf(text: &str) -> Option<String> {
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        let key = key.trim();
        if (key.eq_ignore_ascii_case("BOOT") || key.eq_ignore_ascii_case("BOOT2")) && normalise(value).is_some() {
            return normalise(value);
        }
    }
    None
}

/// The serial in a boot path: the file name of `cdrom0:\SLES_556.73;1`, without the `;1` version.
fn normalise(value: &str) -> Option<String> {
    let tail = value.rsplit(['\\', '/']).next().unwrap_or(value);
    let name = tail.split(';').next().unwrap_or(tail).trim();
    normalize(name)
}

/// A serial the way the lists write it without its dashes, dots and blanks — "SLES_556.73", "SLES-55673" and
/// "sles 556.73" are all "SLES55673" — or None for a string that is not serial-shaped (a volume name, "PSX.EXE",
/// "PLAYSTATION"). Two to four letters, at least three digits, six to sixteen characters.
pub fn normalize(s: &str) -> Option<String> {
    let up: String = s.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_uppercase()).collect();
    let letters = up.bytes().take_while(u8::is_ascii_alphabetic).count();
    let digits = up.bytes().filter(u8::is_ascii_digit).count();
    ((2..=4).contains(&letters) && digits >= 3 && (6..=16).contains(&up.len())).then_some(up)
}

// ---- naming: the file name, and what a list says about a serial ---------------------------------------------------

/// The serial at the start of a file name, and what follows it: "SLES_556.73.Something" is "" + "Something" when
/// [`serial_prefix_rest`] has taken "_556.73." off. None when `rest` is not the rest of a serial.
fn serial_prefix_rest(rest: &str) -> Option<&str> {
    let b = rest.as_bytes();
    let mut i = 0;
    if matches!(b.first(), Some(b'_') | Some(b'-') | Some(b' ')) {
        i += 1;
    }
    let digits = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
    if digits != 3 || !matches!(b.get(i + digits), Some(b'.') | Some(b'-') | Some(b'_') | Some(b' ')) {
        return None;
    }
    i += digits + 1;
    let last = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
    (last == 2).then(|| &rest[i + 2..])
}

/// A file name that starts with a disc's serial loses it when a title follows: "SLES_556.73.Something" is
/// "Something". Without a title after it ("SLUS_209.46") the name stays as it is — it is all there is to show.
pub fn clean_stem(stem: &str) -> String {
    let letters = stem.bytes().take_while(u8::is_ascii_alphabetic).count();
    if (2..=4).contains(&letters) {
        if let Some(rest) = serial_prefix_rest(&stem[letters..]) {
            let title = rest.trim_start_matches([' ', '.', '_', '-']);
            if title.chars().any(char::is_alphanumeric) {
                return title.to_string();
            }
        }
    }
    stem.to_string()
}

/// The name for the shelf from a list's name: the region and version tags go ("Final Fantasy VII (Europe)" is
/// "Final Fantasy VII"), a disc tag stays ("Final Fantasy VII (Disc 2)"), so the discs of one game tell apart.
pub fn shelf_name(dat_name: &str) -> String {
    let disc = sheets_tag(dat_name);
    let base = crate::library::display_name(dat_name);
    match disc {
        Some(tag) if !base.contains(&tag) => format!("{base} {tag}"),
        _ => base,
    }
}

/// The "(Disc 2)" tag of a list's name, if it has one.
fn sheets_tag(name: &str) -> Option<String> {
    let mut depth = 0;
    let mut tag = String::new();
    for ch in name.chars() {
        match ch {
            '(' | '[' => {
                depth += 1;
                tag.clear();
            }
            ')' | ']' if depth > 0 => {
                depth -= 1;
                if depth == 0 && tag.to_ascii_lowercase().starts_with("disc ") {
                    return Some(format!("({tag})"));
                }
            }
            _ if depth > 0 => tag.push(ch),
            _ => {}
        }
    }
    None
}

// ---- the lists, and the cache of what was read ---------------------------------------------------------------

/// A Redump DAT (clrmamepro format): serial → the game's name. A serial several releases share (another region, a
/// re-release) keeps the cleanest name, as the covers rank them.
pub fn parse_dat(text: &str) -> HashMap<String, String> {
    let mut out: HashMap<String, String> = HashMap::new();
    let mut game: Option<String> = None;
    for line in text.lines() {
        let line = line.trim_start();
        if line.starts_with("game (") || line.starts_with("game(") {
            game = None;
        } else if let Some(rest) = line.strip_prefix("name \"") {
            if game.is_none() {
                game = rest.split('"').next().map(str::to_string);
            }
        } else if let Some(rest) = line.strip_prefix("serial \"") {
            let (Some(name), Some(serial)) = (&game, rest.split('"').next().and_then(normalize)) else { continue };
            match out.get(&serial) {
                Some(have) if crate::covers::rank(have) <= crate::covers::rank(name) => {}
                _ => {
                    out.insert(serial, name.clone());
                }
            }
        }
    }
    out
}

/// What the cache knows of one image.
#[derive(Clone, Debug, PartialEq)]
struct Known {
    system: String,
    size: u64,
    /// Modification time in nanoseconds since 1970.
    mtime: u64,
    /// None: looked at, no serial this reader finds (a CHD, a disc without SYSTEM.CNF).
    serial: Option<String>,
}

fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("identify")
}

/// The size and modification time from an already-fetched `fstat` metadata struct.
fn stamp_meta(m: &std::fs::Metadata) -> io::Result<(u64, u64)> {
    let mtime = m.modified()?.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    Ok((m.len(), mtime))
}

/// The size and modification time a cache line is valid for.
fn stamp(rom: &Path) -> io::Result<(u64, u64)> {
    let m = crate::background_io::metadata(rom)?;
    stamp_meta(&m)
}

/// `<data>/identify/discs.tsv`: one line per game, `system  size  mtime  serial  path` (`-` for none), the size and
/// time of the image the serial came from (of the track a `.cue` or `.m3u` names, not of the sheet).
#[derive(Default)]
pub struct Cache {
    files: HashMap<PathBuf, Known>,
}

impl Cache {
    pub fn load(data_dir: &Path) -> Cache {
        let text = crate::background_io::read_to_string(dir(data_dir).join("discs.tsv")).unwrap_or_default();
        let files = text
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.splitn(5, '\t').collect();
                let [system, size, mtime, serial, path] = f[..] else { return None };
                let serial = (!serial.is_empty() && serial != "-").then(|| serial.to_string());
                Some((PathBuf::from(path), Known { system: system.into(), size: size.parse().ok()?, mtime: mtime.parse().ok()?, serial }))
            })
            .collect();
        Cache { files }
    }

    pub fn save(&self, data_dir: &Path) -> io::Result<()> {
        let mut lines: Vec<String> = self
            .files
            .iter()
            .map(|(p, k)| format!("{}\t{}\t{}\t{}\t{}\n", k.system, k.size, k.mtime, k.serial.as_deref().unwrap_or("-"), p.display()))
            .collect();
        lines.sort();
        std::fs::create_dir_all(dir(data_dir))?;
        crate::fsutil::write_atomic(&dir(data_dir).join("discs.tsv"), lines.concat().as_bytes())
    }

    /// The serial kept for `rom`, if the line is still the file's (same size and time).
    fn valid(&self, rom: &Path, at: (u64, u64)) -> Option<Option<&str>> {
        self.files.get(rom).filter(|k| (k.size, k.mtime) == at).map(|k| k.serial.as_deref())
    }

    /// The serial kept for `rom` while `image`, the data file it was read from, is as it was then: `Some(None)` for a
    /// disc read without one, None when the cache has no valid line.
    pub fn serial(&self, rom: &Path, image: &Path) -> Option<Option<String>> {
        let at = stamp(image).ok()?;
        self.valid(rom, at).map(|s| s.map(str::to_string))
    }

    /// Same as [`serial`], using `fstat` metadata captured from the already-opened verified file handle.
    pub fn serial_for_meta(&self, rom: &Path, meta: &std::fs::Metadata) -> Option<Option<String>> {
        let at = stamp_meta(meta).ok()?;
        self.valid(rom, at).map(|s| s.map(str::to_string))
    }

    /// Whether a serial was read off `rom` (the line not checked against the file: for the look-up's order only).
    pub fn has_serial(&self, rom: &Path) -> bool {
        self.files.get(rom).is_some_and(|k| k.serial.is_some())
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

/// Fast read-only lookup of a cached disc serial for `rom` in `<data_dir>/identify/discs.tsv` without opening the disc
/// image itself. Returns `None` when the cache file is absent or has no serial for `rom`.
pub fn cached_serial(data_dir: &Path, rom: &Path) -> Option<String> {
    let text = crate::background_io::read_to_string(dir(data_dir).join("discs.tsv")).ok()?;
    let target = rom.to_string_lossy();
    for line in text.lines() {
        let mut fields = line.splitn(5, '\t');
        let _sys = fields.next()?;
        let _size = fields.next()?;
        let _mtime = fields.next()?;
        let serial = fields.next()?;
        let path = fields.next()?;
        if path == target {
            return (!serial.is_empty() && serial != "-").then(|| serial.to_string());
        }
    }
    None
}

fn table_path(data_dir: &Path, dat: &str) -> PathBuf {
    dir(data_dir).join(format!("{dat}.serials.tsv"))
}

/// The serial → name table of `dat` kept on the card, if any.
pub fn load_table(data_dir: &Path, dat: &str) -> Option<HashMap<String, String>> {
    let text = crate::background_io::read_to_string(table_path(data_dir, dat)).ok()?;
    Some(text.lines().filter_map(|l| l.split_once('\t')).map(|(s, n)| (s.to_string(), n.to_string())).collect())
}

fn store_table(data_dir: &Path, dat: &str, table: &HashMap<String, String>) -> io::Result<()> {
    let mut lines: Vec<String> = table.iter().map(|(s, n)| format!("{s}\t{n}\n")).collect();
    lines.sort();
    std::fs::create_dir_all(dir(data_dir))?;
    crate::fsutil::write_atomic_bulk(&table_path(data_dir, dat), lines.concat().as_bytes())
}

/// Whether the table of `dat` should be fetched (none yet, or older than [`DAT_MAX_AGE`]).
fn table_due(data_dir: &Path, dat: &str) -> bool {
    crate::background_io::metadata(table_path(data_dir, dat))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_none_or(|age| age > DAT_MAX_AGE)
}

/// Downloads a Redump DAT from libretro-database (several MB as text). None offline.
pub fn fetch_dat(dat: &str) -> Option<String> {
    crate::covers::fetch_text(&dat_url(dat))
}

/// The names the card already has for `games` (system id, image path): the serial cached in `<data>/identify/` and
/// the list on the card. Nothing is read through or downloaded, so it is quick enough for any background thread
/// (the scan that makes the shelf, the cover download, the game card); an image changed since is caught by the next
/// [`run_until`].
/// Lazy-loaded disc serial cache and Redump tables reused across all systems of one library scan.
#[derive(Default)]
pub(crate) struct KnownCache {
    cache: Option<Cache>,
    tables: HashMap<&'static str, Option<HashMap<String, String>>>,
}

impl KnownCache {
    /// The name `system`'s list on the card gives `serial`.
    pub(crate) fn name(&mut self, data_dir: &Path, system: &str, serial: &str) -> Option<String> {
        let d = dat(system)?;
        self.tables.entry(d).or_insert_with(|| load_table(data_dir, d)).as_ref()?.get(serial).cloned()
    }

    pub(crate) fn lookup(&mut self, data_dir: &Path, games: &[(String, PathBuf)]) -> Names {
        let mut out = Names::new();
        for (sys, rom) in games {
            let Some(d) = dat(sys) else { continue };
            let Some(serial) = self.cache.get_or_insert_with(|| Cache::load(data_dir)).files.get(rom).and_then(|k| k.serial.as_deref()) else {
                continue;
            };
            let table = self.tables.entry(d).or_insert_with(|| load_table(data_dir, d));
            if let Some(name) = table.as_ref().and_then(|t| t.get(serial)) {
                out.insert(rom.clone(), name.clone());
            }
        }
        out
    }
}

pub fn known(data_dir: &Path, games: &[(String, PathBuf)]) -> Names {
    KnownCache::default().lookup(data_dir, games)
}

/// What a [`run_until`] did with the discs.
#[derive(Debug, Default)]
pub struct Named {
    /// Every disc whose serial a list knows, by path.
    pub names: Names,
    /// Images read this time.
    pub read: usize,
    /// Paths read on this pass, including games also checked by checksum.
    pub(crate) fresh: std::collections::HashSet<PathBuf>,
    /// Whether any recognized disc name changed compared to what was already cached on disk.
    pub disk_changed: bool,
    /// A system's list could not be had (offline, a failed download): its discs keep their file names until then.
    pub lists_missing: bool,
    /// A game started before the run was through; the rest waits.
    pub stopped: bool,
}

/// Reads the serial of every PlayStation image in `games` that the cache doesn't have, gets the Redump lists of
/// their systems (`fetch`: the DAT's text, None offline; called only for a list missing or old) and names every disc
/// they know. `stop` is checked inside each image as well as between images. A new name is taken off the `.missing` lists
/// so its pictures are looked up again under its proper name. `prune`: `games` is the whole library, so cache lines
/// of other files go.
pub fn run_until(
    data_dir: &Path,
    games: &[(String, PathBuf)],
    fetch: &dyn Fn(&str) -> Option<String>,
    prune: bool,
    stop: impl Fn() -> bool,
) -> Named {
    let stop = || stop() || crate::background_io::check().is_err();
    // Every disc a serial is read off: the PlayStation's named by their list here, the rest for ScreenScraper.
    let wanted: Vec<&(String, PathBuf)> = games.iter().filter(|(sys, _)| family(sys).is_some()).collect();
    let mut out = Named::default();
    if wanted.is_empty() {
        return out;
    }
    if stop() {
        return Named { stopped: true, ..out };
    }
    let mut cache = Cache::load(data_dir);
    let mut dirty = false;
    let mut old_serials: HashMap<PathBuf, Option<String>> = HashMap::new();
    for (sys, rom) in &wanted {
        if stop() {
            out.stopped = true;
            break;
        }
        // The image the serial comes from (the track a `.cue`, `.gdi` or `.m3u` names), opened once so metadata and
        // header reading use the exact same verified handle.
        let Some(fam) = family(sys) else { continue };
        let Ok(Some(resolved)) = resolve_for(fam, rom, &stop) else { continue };
        let Ok(at) = stamp_meta(resolved.metadata()) else { continue };
        if cache.valid(rom, at).is_some() {
            continue;
        }
        // An image that can't be read now (card busy, removed) is tried again next time.
        let serial = serial_from_resolved(fam, resolved, &stop);
        if stop() {
            out.stopped = true;
            break;
        }
        let Ok(serial) = serial else { continue };
        let prev = cache.files.get(rom).and_then(|k| k.serial.clone());
        if prev != serial {
            old_serials.entry(rom.clone()).or_insert(prev);
        }
        cache.files.insert(rom.clone(), Known { system: sys.clone(), size: at.0, mtime: at.1, serial });
        out.read += 1;
        dirty = true;
        out.fresh.insert(rom.clone());
    }
    out.stopped |= stop();
    if prune && !out.stopped {
        let all: std::collections::HashSet<&PathBuf> = games.iter().map(|g| &g.1).collect();
        let before = cache.files.len();
        cache.files.retain(|p, _| all.contains(p));
        dirty |= cache.files.len() != before;
    }
    if dirty {
        let _ = cache.save(data_dir);
    }
    if out.stopped {
        return out;
    }
    // The lists of the systems the discs are on, fetched when missing or old; a list fetched now names its discs for
    // the first time.
    let mut tables: HashMap<&str, HashMap<String, String>> = HashMap::new();
    let mut old_tables: HashMap<&str, Option<HashMap<String, String>>> = HashMap::new();
    let mut fetched: Vec<&str> = Vec::new();
    let mut dats: Vec<&str> = wanted.iter().filter_map(|(sys, _)| dat(sys)).collect();
    dats.sort_unstable();
    dats.dedup();
    for d in dats {
        if stop() {
            out.stopped = true;
            return out;
        }
        let mut table = load_table(data_dir, d);
        // Not while a game runs: the download waits for the next run.
        if !out.stopped && table_due(data_dir, d) && !stop() {
            if let Some(new) = fetch(d).map(|t| parse_dat(&t)).filter(|t| !t.is_empty()) {
                let _ = store_table(data_dir, d, &new);
                if table.is_none() {
                    fetched.push(d);
                }
                if table.as_ref() != Some(&new) {
                    old_tables.insert(d, table);
                }
                table = Some(new);
            }
        }
        match table {
            Some(t) => {
                tables.insert(d, t);
            }
            None => out.lists_missing = true,
        }
    }
    let check_diff = !old_serials.is_empty() || !old_tables.is_empty();
    for (sys, rom) in &wanted {
        if stop() {
            out.stopped = true;
            return out;
        }
        let Some(d) = dat(sys) else { continue };
        let new_serial = cache.files.get(rom).and_then(|k| k.serial.as_deref());
        let new_name = tables.get(d).and_then(|t| new_serial.and_then(|s| t.get(s)));
        if check_diff && !out.disk_changed {
            let prev_serial = match old_serials.get(rom) {
                Some(prev) => prev.as_deref(),
                None => new_serial,
            };
            let prev_table = match old_tables.get(d) {
                Some(prev) => prev.as_ref(),
                None => tables.get(d),
            };
            let prev_name = prev_table.and_then(|t| prev_serial.and_then(|s| t.get(s)));
            if prev_name != new_name {
                out.disk_changed = true;
            }
        }
        if let Some(name) = new_name {
            out.names.insert(rom.clone(), name.clone());
            if out.fresh.contains(rom) || fetched.contains(&d) {
                crate::rom_id::unlist_everywhere(data_dir, sys, rom);
            }
        }
    }
    out
}

/// "Refresh artwork" on the card for a disc: its serial is forgotten, so the next [`run_until`] reads the image again.
pub fn forget(data_dir: &Path, rom: &Path) {
    let mut cache = Cache::load(data_dir);
    if cache.files.remove(rom).is_some() {
        let _ = cache.save(data_dir);
    }
}

// ---- building discs: the fixtures of the tests here and in `library` ------------------------------------------

/// A directory record of an ISO 9660 image (both-endian fields as the standard has them).
#[cfg(test)]
fn record(name: &[u8], extent: u32, size: u32, dir: bool) -> Vec<u8> {
    let mut r = vec![0u8; 33 + name.len()];
    let len = r.len();
    r[0] = len as u8;
    for (at, field) in [(2, extent), (10, size)] {
        r[at..at + 4].copy_from_slice(&field.to_le_bytes());
        r[at + 4..at + 8].copy_from_slice(&field.to_be_bytes());
    }
    r[25] = if dir { 0x02 } else { 0 };
    r[32] = name.len() as u8;
    r[33..].copy_from_slice(name);
    r
}

/// The ISO 9660 image as its 2048-byte sectors: sector 16 the volume descriptor, sector 18 the root directory,
/// sector 20 SYSTEM.CNF.
#[cfg(test)]
fn iso_sectors(cnf: &str) -> Vec<Vec<u8>> {
    iso_with(&[("SYSTEM.CNF", cnf.as_bytes())])
}

/// An ISO 9660 image of these files in its root, as 2048-byte sectors: sector 16 the volume descriptor, sector 18 the
/// root directory, the files from sector 20 on.
#[cfg(test)]
pub(crate) fn iso_with(files: &[(&str, &[u8])]) -> Vec<Vec<u8>> {
    let mut sectors = vec![vec![0u8; SECTOR_DATA]; 20];
    let pvd = &mut sectors[16];
    pvd[0] = 1;
    pvd[1..6].copy_from_slice(b"CD001");
    pvd[6] = 1;
    pvd[40..40 + 11].copy_from_slice(b"PLAYSTATION");
    let root = record(&[0], 18, SECTOR_DATA as u32, true);
    pvd[156..156 + root.len()].copy_from_slice(&root);
    let mut records = vec![record(&[0], 18, SECTOR_DATA as u32, true), record(&[1], 18, SECTOR_DATA as u32, true)];
    for (name, content) in files {
        let at = sectors.len();
        records.push(record(format!("{name};1").as_bytes(), at as u32, content.len() as u32, false));
        for chunk in content.chunks(SECTOR_DATA).chain(content.is_empty().then_some(&[][..])) {
            let mut sector = vec![0u8; SECTOR_DATA];
            sector[..chunk.len()].copy_from_slice(chunk);
            sectors.push(sector);
        }
    }
    let mut at = 0;
    for r in records {
        sectors[18][at..at + r.len()].copy_from_slice(&r);
        at += r.len();
    }
    sectors
}

/// 2048-byte sectors as an image: plain, or raw (`sector_size` 2352 or 2336) with the data at `data` (24: MODE2/2352,
/// a PlayStation dump; 16: MODE1/2352; 8: MODE2/2336), each raw sector with its sync and mode.
#[cfg(test)]
pub(crate) fn raw_image(sectors: &[Vec<u8>], sector_size: usize, data: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for sector in sectors {
        if sector_size == SECTOR_DATA {
            out.extend_from_slice(sector);
            continue;
        }
        let mut raw = vec![0u8; sector_size];
        if sector_size == 2352 {
            raw[1..11].fill(0xFF);
            raw[15] = if data == 16 { 1 } else { 2 };
        }
        // A MODE2 sector's subheader (form 1, data).
        if data == 24 || data == 8 {
            raw[data - 8..data - 4].copy_from_slice(&[0, 0, 8, 0]);
        }
        raw[data..data + SECTOR_DATA].copy_from_slice(sector);
        out.extend_from_slice(&raw);
    }
    out
}

/// The sectors as a plain ISO, and as a PlayStation MODE2/2352 dump (12-byte sync, 3-byte address, 1 byte mode,
/// 8 bytes of subheader, 2048 bytes of data, 276 bytes of error correction and spare).
#[cfg(test)]
pub(crate) fn test_image(cnf: &str, sector_size: usize) -> Vec<u8> {
    raw_image(&iso_sectors(cnf), sector_size, 24)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    // One function pointer type for every constant answer: `run_until` is generic over `stop`, and each closure of its own
    // would be compiled as another copy of it.
    fn never_stop() -> bool {
        false
    }

    fn stop_now() -> bool {
        true
    }

    const NEVER_STOP: fn() -> bool = never_stop;
    const STOP_NOW: fn() -> bool = stop_now;

    // The ISO 9660 fixtures are built by `test_image` above.

    const PS1_CNF: &str = "BOOT = cdrom:\\SLES_556.73;1\r\nTCB = 4\r\nEVENT = 10\r\nSTACK = 801FFF00\r\n";
    const PS2_CNF: &str = "BOOT2 = cdrom0:\\SLUS_209.46;1\r\nVER = 1.00\r\nVMODE = NTSC\r\n";

    fn dir(name: &str) -> TestDir {
        TestDir::new(&format!("discserial-{name}"))
    }

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    // ---- reading the serial -------------------------------------------------------------------------------

    #[test]
    fn the_boot_line_of_system_cnf_is_the_serial() {
        assert_eq!(parse_cnf(PS1_CNF).as_deref(), Some("SLES55673"));
        assert_eq!(parse_cnf(PS2_CNF).as_deref(), Some("SLUS20946"));
        // Spacing, case, a missing cdrom prefix, a slash, and a boot path without a version.
        assert_eq!(parse_cnf("boot=cdrom:\\sles_556.73;1").as_deref(), Some("SLES55673"));
        assert_eq!(parse_cnf("BOOT2=cdrom0:/SLPS_01204").as_deref(), Some("SLPS01204"));
        // Nothing serial-shaped in it.
        assert_eq!(parse_cnf("TCB = 4\nEVENT = 10\n"), None);
        assert_eq!(parse_cnf("BOOT = cdrom:\\PSX.EXE;1"), None);
        assert_eq!(parse_cnf("BOOT = <<<garbage>>>"), None);
        assert_eq!(parse_cnf(""), None);
    }

    #[test]
    fn serials_are_compared_without_their_dashes_dots_and_case() {
        for s in ["SLES_556.73", "SLES-55673", "sles 556.73", "SLES55673"] {
            assert_eq!(normalize(s).as_deref(), Some("SLES55673"), "{s}");
        }
        assert_eq!(normalize("SLUS_209.46").as_deref(), Some("SLUS20946"));
        assert_eq!(normalize("SLPM-65002-0").as_deref(), Some("SLPM650020"));
        // Not a serial.
        for s in ["PLAYSTATION", "PSX.EXE", "SLES", "12345678", "Euro", ""] {
            assert_eq!(normalize(s), None, "{s}");
        }
    }

    #[test]
    fn a_plain_iso_and_a_mode2_2352_dump_give_the_same_serial() {
        let d = dir("formats");
        let iso = d.join("roms/psx/Game.iso");
        write(&iso, &test_image(PS1_CNF, 2048));
        assert_eq!(serial_of(&iso).unwrap().as_deref(), Some("SLES55673"));
        let bin = d.join("roms/psx/Game (Track 1).bin");
        write(&bin, &test_image(PS1_CNF, 2352));
        assert_eq!(serial_of(&bin).unwrap().as_deref(), Some("SLES55673"));
        // A PS2 disc: the BOOT2 line.
        let ps2 = d.join("roms/ps2/Game.iso");
        write(&ps2, &test_image(PS2_CNF, 2048));
        assert_eq!(serial_of(&ps2).unwrap().as_deref(), Some("SLUS20946"));
    }

    #[test]
    fn a_cue_and_an_m3u_are_followed_to_the_track_that_holds_the_file_system() {
        let d = dir("sheets");
        let bin = d.join("roms/psx/Some Game (Track 1).bin");
        write(&bin, &test_image(PS1_CNF, 2352));
        let cue = d.join("roms/psx/Some Game.cue");
        write(
            &cue,
            b"FILE \"Some Game (Track 1).bin\" BINARY\r\n  TRACK 01 MODE2/2352\r\n    INDEX 01 00:00:00\r\nFILE \"Some Game (Track 2).bin\" BINARY\r\n  TRACK 02 AUDIO\r\n    INDEX 00 00:00:00\r\n",
        );
        assert_eq!(serial_of(&cue).unwrap().as_deref(), Some("SLES55673"));
        let m3u = d.join("roms/psx/Some Game.m3u");
        write(&m3u, b"Some Game.cue\n");
        assert_eq!(serial_of(&m3u).unwrap().as_deref(), Some("SLES55673"));
        // A sheet whose track is not there is no serial, and no error.
        let lost = d.join("roms/psx/Lost.cue");
        write(&lost, b"FILE \"Gone.bin\" BINARY\n");
        assert_eq!(serial_of(&lost).unwrap(), None);
    }

    #[test]
    fn what_this_reader_does_not_open_has_no_serial() {
        let d = dir("unsupported");
        for (name, bytes) in [("Game.chd", b"MComprHD".as_slice()), ("Game.cso", b"CISO"), ("EBOOT.pbp", b"\0PBP")] {
            let p = d.join("roms/psx").join(name);
            write(&p, bytes);
            assert_eq!(serial_of(&p).unwrap(), None, "{name}");
        }
        // A file that is no ISO 9660 image (a text file, an empty one): no serial either.
        let junk = d.join("roms/psx/Game.iso");
        write(&junk, b"not a disc at all");
        assert_eq!(serial_of(&junk).unwrap(), None);
        assert!(serial_of(&d.join("roms/psx/gone.iso")).is_err(), "an unreadable image is tried again later");
    }

    #[test]
    fn a_disc_without_system_cnf_falls_back_to_its_volume_identifier() {
        // A PS1 image whose volume identifier is the serial (as many masters have it).
        let d = dir("volume");
        let mut sectors = iso_sectors("TCB = 4\n");
        sectors[16][40..72].fill(0);
        sectors[16][40..40 + 10].copy_from_slice(b"SLES-55673");
        let p = d.join("roms/psx/Game.iso");
        write(&p, &sectors.concat());
        assert_eq!(serial_of(&p).unwrap().as_deref(), Some("SLES55673"));
        // A volume identifier that is no serial: none.
        let mut sectors = iso_sectors("TCB = 4\n");
        sectors[16][40..72].fill(0);
        sectors[16][40..40 + 11].copy_from_slice(b"PLAYSTATION");
        let p = d.join("roms/psx/Other.iso");
        write(&p, &sectors.concat());
        assert_eq!(serial_of(&p).unwrap(), None);
    }

    // ---- the file name, and the name the shelf shows ------------------------------------------------------

    #[test]
    fn a_serial_in_front_of_a_title_is_left_out_of_the_file_name() {
        assert_eq!(clean_stem("SLES_556.73.Something"), "Something");
        assert_eq!(clean_stem("SLUS_209.46.Game (Europe)"), "Game (Europe)");
        assert_eq!(clean_stem("SLES-556.73-Crash Bandicoot"), "Crash Bandicoot");
        // Nothing behind it: the name stays as it is (it is all there is to show).
        assert_eq!(clean_stem("SLUS_209.46"), "SLUS_209.46");
        assert_eq!(clean_stem("SLUS_209.46."), "SLUS_209.46.");
        // Not a serial in front: left alone.
        assert_eq!(clean_stem("Tetris"), "Tetris");
        assert_eq!(clean_stem("Final Fantasy VII"), "Final Fantasy VII");
        assert_eq!(clean_stem("Super Mario 64"), "Super Mario 64");
        assert_eq!(clean_stem(""), "");
    }

    #[test]
    fn the_shelf_shows_the_lists_name_without_its_regions_but_with_its_disc() {
        assert_eq!(shelf_name("Final Fantasy VII (Europe)"), "Final Fantasy VII");
        assert_eq!(shelf_name("Final Fantasy VII (Europe) (Disc 2)"), "Final Fantasy VII (Disc 2)");
        assert_eq!(shelf_name("Metal Gear Solid (USA) (Rev 1)"), "Metal Gear Solid");
        assert_eq!(shelf_name("Legend of Zelda, The - A Link to the Past (USA)"), "The Legend of Zelda - A Link to the Past");
    }

    // ---- the list, and the cache -------------------------------------------------------------------------

    const PS1_DAT: &str = r#"clrmamepro (
	name "Sony - PlayStation"
)

game (
	name "Final Fantasy VII (Europe)"
	region "Europe"
	serial "SLES-55673"
	rom ( name "Final Fantasy VII (Europe) (Disc 1).bin" size 4 crc 11111111 serial "SLES-55673" )
)
game (
	name "Final Fantasy VII (Europe) (Disc 2)"
	region "Europe"
	serial "SLES-55674"
	rom ( name "Final Fantasy VII (Europe) (Disc 2).bin" size 4 crc 22222222 serial "SLES-55674" )
)
game (
	name "Crash Bandicoot (Europe)"
	region "Europe"
	serial "SCES-00344"
	rom ( name "Crash Bandicoot (Europe).bin" size 4 crc 33333333 serial "SCES-00344" )
)
game (
	name "Crash Bandicoot (USA)"
	region "USA"
	serial "SCUS-94900"
	rom ( name "Crash Bandicoot (USA).bin" size 4 crc 33333333 serial "SCUS-94900" )
)
"#;

    #[test]
    fn the_list_maps_a_serial_to_the_cleanest_release_name() {
        let t = parse_dat(PS1_DAT);
        assert_eq!(t.get("SLES55673").map(String::as_str), Some("Final Fantasy VII (Europe)"));
        assert_eq!(t.get("SCES00344").map(String::as_str), Some("Crash Bandicoot (Europe)"));
        assert!(parse_dat("<html>not a dat</html>").is_empty());
        // A serial two releases share (a re-release): the cleaner name wins.
        let shared = parse_dat("game (\n\tname \"Game (Europe) (Rev 1)\"\n\tserial \"SLES-12345\"\n)\ngame (\n\tname \"Game (Europe)\"\n\tserial \"SLES-12345\"\n)\n");
        assert_eq!(shared.get("SLES12345").map(String::as_str), Some("Game (Europe)"));
    }

    #[test]
    fn a_disc_named_by_its_serial_gets_the_name_the_list_knows() {
        let d = dir("names");
        let rom = d.join("roms/psx/SLES_556.73.Something.iso");
        write(&rom, &test_image(PS1_CNF, 2048));
        let games = vec![("psx".to_string(), rom.clone())];
        let asked = std::cell::RefCell::new(Vec::new());
        let fetch = |dat: &str| {
            asked.borrow_mut().push(dat.to_string());
            Some(PS1_DAT.to_string())
        };
        let run = run_until(&d, &games, &fetch, true, NEVER_STOP);
        assert_eq!(run.names.get(&rom).map(String::as_str), Some("Final Fantasy VII (Europe)"));
        assert_eq!((run.read, run.lists_missing, run.stopped), (1, false, false));
        assert_eq!(*asked.borrow(), vec!["Sony - PlayStation".to_string()]);
        assert_eq!(shelf_name(&run.names[&rom]), "Final Fantasy VII");
        // Later: from the card alone, no image read, nothing fetched.
        assert_eq!(known(&d, &games), run.names);
        let again = run_until(&d, &games, &|_| panic!("the list is on the SD card"), true, NEVER_STOP);
        assert_eq!((again.read, again.names), (0, run.names));
        // A changed image is read again, and one that left the library leaves the cache.
        let other = d.join("roms/psx/SCES_003.44.iso");
        write(&other, &test_image("BOOT = cdrom:\\SCES_003.44;1\n", 2048));
        let games = vec![("psx".to_string(), rom.clone()), ("psx".to_string(), other.clone())];
        let run = run_until(&d, &games, &|_| panic!("the list is on the SD card"), true, NEVER_STOP);
        assert_eq!((run.read, run.names[&other].as_str()), (1, "Crash Bandicoot (Europe)"));
        run_until(&d, &games[..1], &|_| panic!("the list is on the SD card"), true, NEVER_STOP);
        assert_eq!(Cache::load(&d).len(), 1);
    }

    #[test]
    fn without_the_list_the_disc_keeps_its_file_name() {
        let d = dir("offline");
        let rom = d.join("roms/psx/SLES_556.73.Something.iso");
        write(&rom, &test_image(PS1_CNF, 2048));
        let games = vec![("psx".to_string(), rom.clone())];
        // Offline: the serial is kept, no name, and the list is said to be missing.
        let run = run_until(&d, &games, &|_| None, true, NEVER_STOP);
        assert!(run.names.is_empty() && run.lists_missing);
        assert_eq!(run.read, 1);
        assert!(known(&d, &games).is_empty());
        // A download that is no DAT is not kept as the list.
        let run = run_until(&d, &games, &|_| Some("<html>sign in</html>".into()), true, NEVER_STOP);
        assert!(run.names.is_empty() && run.lists_missing && !table_path(&d, "Sony - PlayStation").exists());
        // Online later: named without reading the image again.
        let run = run_until(&d, &games, &|_| Some(PS1_DAT.into()), true, NEVER_STOP);
        assert_eq!((run.read, run.names.len(), run.lists_missing), (0, 1, false));
        // A serial no list knows: nothing.
        assert!(known(&d, &[("psx".to_string(), d.join("roms/psx/SCES_999.99.iso"))]).is_empty());
        // Another system is not the serial reader's.
        assert!(dat("gba").is_none() && dat("psx").is_some() && dat("ps2").is_some());
        assert!(known(&d, &[("gba".to_string(), rom.clone())]).is_empty());
    }

    #[test]
    fn r36s_readers_cancellation_during_the_only_disc_does_not_cache_a_serial() {
        let d = dir("stop-inside-disc");
        let rom = d.join("roms/psx/Game.iso");
        write(&rom, &test_image(PS1_CNF, 2048));
        let games = [("psx".to_string(), rom)];
        let checks = std::cell::Cell::new(0);
        let run = run_until(&d, &games, &|_| None, true, || {
            checks.set(checks.get() + 1);
            checks.get() >= 8
        });
        assert!(run.stopped);
        assert_eq!((run.read, Cache::load(&d).len()), (0, 0));
        assert_eq!(run_until(&d, &games, &|_| None, true, NEVER_STOP).read, 1);
    }

    #[test]
    fn a_game_starting_stops_even_when_every_file_is_already_cached() {
        let d = dir("stop-with-cache");
        let games: Vec<_> = (0..2).map(|i| {
            let rom = d.join(format!("roms/psx/{i}.iso"));
            write(&rom, &test_image(PS1_CNF, 2048));
            ("psx".to_string(), rom)
        }).collect();
        assert_eq!(run_until(&d, &games, &|_| None, true, NEVER_STOP).read, 2);
        let stopped = run_until(&d, &games[..1], &|_| None, true, STOP_NOW);
        assert!(stopped.stopped, "a cached file must still observe cancellation");
        assert_eq!(stopped.read, 0);
        assert_eq!(Cache::load(&d).len(), 2, "no pruning from a cancelled pass");
    }

    #[test]
    fn a_game_starting_stops_the_run_and_keeps_what_it_did() {
        let d = dir("stop");
        let games: Vec<(String, PathBuf)> = ["SLES_556.73", "SCES_003.44", "SLUS_209.46"]
            .iter()
            .map(|serial| {
                let p = d.join(format!("roms/psx/{serial}.iso"));
                write(&p, &test_image(&format!("BOOT = cdrom:\\{serial};1\n"), 2048));
                ("psx".to_string(), p)
            })
            .collect();
        assert_eq!(run_until(&d, &games[..2], &|_| None, true, NEVER_STOP).read, 2);
        let run = run_until(&d, &games, &|_| None, true, STOP_NOW);
        assert!(run.stopped);
        assert_eq!((run.read, Cache::load(&d).len()), (0, 2), "the two completed reads stay cached");
        assert_eq!(run_until(&d, &games, &|_| None, true, NEVER_STOP).read, 1, "the rest after the game");
    }

    #[test]
    fn look_up_again_forgets_the_serial_and_only_that_disc() {
        let d = dir("forget");
        let (one, two) = (d.join("roms/psx/One.iso"), d.join("roms/psx/Two.iso"));
        write(&one, &test_image(PS1_CNF, 2048));
        write(&two, &test_image("BOOT = cdrom:\\SCES_003.44;1\n", 2048));
        let games = vec![("psx".to_string(), one.clone()), ("psx".to_string(), two.clone())];
        run_until(&d, &games, &|_| Some(PS1_DAT.into()), true, NEVER_STOP);
        forget(&d, &one);
        assert_eq!(Cache::load(&d).len(), 1, "only that disc's serial goes");
        assert_eq!(run_until(&d, &games, &|_| panic!("the list is on the SD card"), true, NEVER_STOP).read, 1);
        forget(&d, &d.join("roms/psx/Never.iso"));
    }

    #[test]
    fn a_named_disc_comes_off_the_missing_lists_once() {
        let d = dir("unlist");
        let rom = d.join("roms/psx/SLES_556.73.Something.iso");
        write(&rom, &test_image(PS1_CNF, 2048));
        let missing = d.join("covers/psx/.missing");
        write(&missing, b"Other\nSLES_556.73.Something\n");
        run_until(&d, &[("psx".to_string(), rom.clone())], &|_| Some(PS1_DAT.into()), true, NEVER_STOP);
        assert_eq!(std::fs::read_to_string(&missing).unwrap(), "Other\n");
    }

    // ---- every disc system's serial, in every format ------------------------------------------------------------

    /// Sector 0 of a Sega disc: its magic, the serial at `at`, and an ISO 9660 file system after it or not.
    fn sega(magic: &[u8], at: usize, serial: &[u8], with_fs: bool) -> Vec<Vec<u8>> {
        let mut sectors = if with_fs { iso_with(&[]) } else { vec![vec![0u8; SECTOR_DATA]; 20] };
        sectors[0][..magic.len()].copy_from_slice(magic);
        sectors[0][at..at + serial.len()].copy_from_slice(serial);
        sectors
    }

    fn saturn() -> Vec<Vec<u8>> {
        sega(b"SEGA SEGASATURN ", 0x20, b"MK-81009  ", true)
    }

    fn dreamcast() -> Vec<Vec<u8>> {
        sega(b"SEGA SEGAKATANA ", 0x40, b"T-8101N   ", false)
    }

    fn segacd() -> Vec<Vec<u8>> {
        sega(b"SEGADISCSYSTEM  ", 0x180, b"GM T-93175 -00", true)
    }

    /// A GameCube or Wii disc's first bytes.
    fn nintendo(id: &[u8; 6], wii: bool) -> Vec<u8> {
        let mut h = vec![0u8; 0x440];
        h[..6].copy_from_slice(id);
        if wii {
            h[0x18..0x1C].copy_from_slice(&0x5D1C_9EA3u32.to_be_bytes());
        } else {
            h[0x1C..0x20].copy_from_slice(&0xC233_9F3Du32.to_be_bytes());
        }
        h[0x20..0x30].copy_from_slice(b"Some Disc Title\0");
        h
    }

    fn serial(system: &str, path: &Path) -> Option<String> {
        serial_for(system, path, &|| false).unwrap()
    }

    #[test]
    fn sega_discs_give_their_product_number_as_iso_raw_bin_cue_and_chd() {
        let d = dir("sega");
        for (system, sectors, want) in [("saturn", saturn(), "MK-81009"), ("segacd", segacd(), "T-93175"), ("dreamcast", dreamcast(), "T-8101N")] {
            let iso = d.join(format!("roms/{system}/Game.iso"));
            write(&iso, &raw_image(&sectors, 2048, 0));
            assert_eq!(serial(system, &iso).as_deref(), Some(want), "{system} iso");
            let bin = d.join(format!("roms/{system}/Game.bin"));
            write(&bin, &raw_image(&sectors, 2352, 16));
            assert_eq!(serial(system, &bin).as_deref(), Some(want), "{system} bin");
            // A cue whose first track is audio and the data comes after it in the same file.
            let mut both = vec![0x33u8; 2352 * 150];
            both.extend_from_slice(&raw_image(&sectors, 2352, 16));
            write(&d.join(format!("roms/{system}/Both.bin")), &both);
            let cue = d.join(format!("roms/{system}/Both.cue"));
            write(&cue, b"FILE \"Both.bin\" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n  TRACK 02 MODE1/2352\n    INDEX 01 00:02:00\n");
            assert_eq!(serial(system, &cue).as_deref(), Some(want), "{system} cue past an audio track");
            let raw: Vec<Vec<u8>> = raw_image(&sectors, 2352, 16).chunks(2352).map(<[u8]>::to_vec).collect();
            for packing in [crate::chd::Packing::Deflate, crate::chd::Packing::Lzma] {
                let chd = d.join(format!("roms/{system}/Game {packing:?}.chd"));
                write(&chd, &crate::chd::test_image(&[("MODE1_RAW", raw.clone())], packing, false));
                assert_eq!(serial(system, &chd).as_deref(), Some(want), "{system} chd {packing:?}");
            }
            // Another system's disc says nothing here.
            let other = if system == "saturn" { "dreamcast" } else { "saturn" };
            assert_eq!(serial(other, &iso), None, "{system} disc read as {other}");
        }
    }

    #[test]
    fn a_dreamcast_is_read_on_its_third_track_from_a_gdi_and_a_gd_rom_chd() {
        let d = dir("dreamcast");
        let ip: Vec<u8> = raw_image(&dreamcast(), 2352, 16);
        write(&d.join("roms/dreamcast/Game/track01.bin"), &raw_image(&saturn(), 2352, 16));
        write(&d.join("roms/dreamcast/Game/track02.raw"), &[0u8; 2352 * 4]);
        write(&d.join("roms/dreamcast/Game/track03.bin"), &ip);
        let gdi = d.join("roms/dreamcast/Game/Game.gdi");
        write(&gdi, b"3\n1 0 4 2352 track01.bin 0\n2 450 0 2352 track02.raw 0\n3 45000 4 2352 track03.bin 0\n");
        assert_eq!(serial("dreamcast", &gdi).as_deref(), Some("T-8101N"));
        let frames = |b: &[u8]| b.chunks(2352).map(<[u8]>::to_vec).collect::<Vec<_>>();
        let tracks = [("MODE1_RAW", frames(&raw_image(&iso_with(&[]), 2352, 16))), ("AUDIO", vec![vec![0u8; 2352]; 3]), ("MODE1_RAW", frames(&ip))];
        let chd = d.join("roms/dreamcast/Game.chd");
        write(&chd, &crate::chd::test_image(&tracks, crate::chd::Packing::Lzma, false));
        assert_eq!(serial("dreamcast", &chd).as_deref(), Some("T-8101N"));
    }

    #[test]
    fn gamecube_and_wii_discs_give_their_id_in_every_container() {
        let d = dir("nintendo");
        for (system, wii, id) in [("gamecube", false, *b"GALE01"), ("wii", true, *b"RMGE01")] {
            let header = nintendo(&id, wii);
            let want = std::str::from_utf8(&id).unwrap();
            let mut rvz = b"RVZ\x01".to_vec();
            rvz.resize(0x58, 0);
            rvz.extend_from_slice(&header[..0x80]);
            let mut wbfs = b"WBFS\0\0\0\0\x09".to_vec();
            wbfs.resize(0x200, 0);
            wbfs.extend_from_slice(&header);
            let mut ciso = b"CISO".to_vec();
            ciso.extend_from_slice(&0x20_0000u32.to_le_bytes());
            ciso.push(1);
            ciso.resize(0x8000, 0);
            ciso.extend_from_slice(&header);
            let mut block = header.clone();
            block.resize(0x4000, 0);
            let packed = miniz_oxide::deflate::compress_to_vec_zlib(&block, 6);
            let mut gcz = Vec::new();
            gcz.extend_from_slice(&0xB10B_C001u32.to_le_bytes());
            gcz.extend_from_slice(&0u32.to_le_bytes());
            gcz.extend_from_slice(&(packed.len() as u64).to_le_bytes());
            gcz.extend_from_slice(&0x4000u64.to_le_bytes());
            gcz.extend_from_slice(&0x4000u32.to_le_bytes());
            gcz.extend_from_slice(&1u32.to_le_bytes());
            gcz.extend_from_slice(&0u64.to_le_bytes());
            gcz.extend_from_slice(&0u32.to_le_bytes());
            gcz.extend_from_slice(&packed);
            for (file, bytes) in [("Game.iso", header.clone()), ("Game.rvz", rvz), ("Game.wbfs", wbfs), ("Game.ciso", ciso), ("Game.gcz", gcz)] {
                let p = d.join(format!("roms/{system}/{file}"));
                write(&p, &bytes);
                assert_eq!(serial(system, &p).as_deref(), Some(want), "{system} {file}");
            }
            // Without the disc's magic word: no id.
            let p = d.join(format!("roms/{system}/Junk.iso"));
            write(&p, &[b'A'; 0x100]);
            assert_eq!(serial(system, &p), None);
        }
    }

    #[test]
    fn a_psp_game_gives_its_umd_serial_as_iso_cso_chd_and_pbp() {
        let d = dir("psp");
        let iso = raw_image(&iso_with(&[("UMD_DATA.BIN", b"ULUS-10041|0001|G|".as_slice())]), 2048, 0);
        let plain = d.join("roms/psp/Lumines.iso");
        write(&plain, &iso);
        assert_eq!(serial("psp", &plain).as_deref(), Some("ULUS10041"));
        let cso = d.join("roms/psp/Lumines.cso");
        write(&cso, &crate::disc_image::test_cso(&iso));
        assert_eq!(serial("psp", &cso).as_deref(), Some("ULUS10041"));
        let chd = d.join("roms/psp/Lumines.chd");
        let sectors: Vec<Vec<u8>> = iso.chunks(2048).map(<[u8]>::to_vec).collect();
        write(&chd, &crate::chd::test_image(&[("DVD", sectors)], crate::chd::Packing::Deflate, true));
        assert_eq!(serial("psp", &chd).as_deref(), Some("ULUS10041"));
        let pbp = d.join("roms/psp/EBOOT.PBP");
        write(&pbp, &crate::disc_image::test_pbp(&crate::disc_image::test_sfo(&[("DISC_ID", "ULUS10041"), ("TITLE", "Lumines")])));
        assert_eq!(serial("psp", &pbp).as_deref(), Some("ULUS10041"));
        // A PlayStation classic as a PBP gives its own disc's serial.
        let ps1 = d.join("roms/psx/Game.pbp");
        write(&ps1, &crate::disc_image::test_pbp(&crate::disc_image::test_sfo(&[("DISC_ID", "SCUS94900")])));
        assert_eq!(serial_of(&ps1).unwrap().as_deref(), Some("SCUS94900"));
    }

    #[test]
    fn playstation_chds_give_their_serial_cd_and_dvd() {
        let d = dir("chd");
        let frames: Vec<Vec<u8>> = test_image(PS1_CNF, 2352).chunks(2352).map(<[u8]>::to_vec).collect();
        for packing in [crate::chd::Packing::Plain, crate::chd::Packing::Deflate, crate::chd::Packing::Lzma] {
            let p = d.join(format!("roms/psx/Game {packing:?}.chd"));
            write(&p, &crate::chd::test_image(&[("MODE2_RAW", frames.clone())], packing, false));
            assert_eq!(serial_of(&p).unwrap().as_deref(), Some("SLES55673"), "{packing:?}");
        }
        let dvd: Vec<Vec<u8>> = iso_sectors(PS2_CNF);
        let p = d.join("roms/ps2/Game.chd");
        write(&p, &crate::chd::test_image(&[("DVD", dvd)], crate::chd::Packing::Lzma, true));
        assert_eq!(serial("ps2", &p).as_deref(), Some("SLUS20946"));
        // A hunk in a codec this reader doesn't have (FLAC): no serial, cleanly; the game goes by its name.
        let p = d.join("roms/psx/Flac.chd");
        write(&p, &crate::chd::test_image(&[("MODE2_RAW", frames)], crate::chd::Packing::Flac, false));
        assert_eq!(serial_of(&p).unwrap(), None);
    }

    #[test]
    fn the_serial_goes_to_screenscraper_with_its_dash() {
        assert_eq!(api_serial("psx", "SLES55673"), "SLES-55673");
        assert_eq!(api_serial("psp", "ULUS10041"), "ULUS-10041");
        assert_eq!(api_serial("saturn", "MK-81009"), "MK-81009");
        assert_eq!(api_serial("gamecube", "GALE01"), "GALE01");
        assert_eq!(product_code(b"T-8101N   "), Some("T-8101N".into()));
        assert_eq!(product_code(b"          "), None);
        assert_eq!(product_code(b"SEGA\x01\x02"), None);
    }

    #[test]
    fn every_disc_systems_serial_is_kept_and_only_playstation_discs_get_a_name() {
        use std::io::Write;
        let d = dir("cache-all");
        let sat = d.join("roms/saturn/Nights.iso");
        write(&sat, &raw_image(&saturn(), 2048, 0));
        let ps1 = d.join("roms/psx/SLES_556.73.bin");
        write(&ps1, &test_image(PS1_CNF, 2352));
        let games = [("saturn".to_string(), sat.clone()), ("psx".to_string(), ps1.clone())];
        let named = run_until(&d, &games, &|_| Some(PS1_DAT.into()), true, NEVER_STOP);
        assert_eq!(named.read, 2);
        assert!(named.names.contains_key(&ps1) && !named.names.contains_key(&sat));
        let cache = Cache::load(&d);
        assert_eq!(cache.serial(&sat, &sat), Some(Some("MK-81009".into())));
        assert!(cache.has_serial(&sat) && cache.has_serial(&ps1));
        // A changed image is not the line's any more.
        write(&sat, &raw_image(&sega(b"SEGA SEGASATURN ", 0x20, b"GS-9099   ", true), 2048, 0));
        std::fs::OpenOptions::new().append(true).open(&sat).unwrap().write_all(b"x").unwrap();
        assert_eq!(Cache::load(&d).serial(&sat, &sat), None);
    }

    /// The reader against `chdman`'s own output (testdata/chd/README.md): CD and DVD images in its default codecs, a
    /// GD-ROM, and zstd images, which this reader leaves to the name look-up (no serial, no error).
    #[test]
    fn real_chdman_images_give_their_serial() {
        let d = dir("chdman");
        for (system, file, want) in [
            ("psx", "ps1.chd", Some("SLES55673")),
            ("saturn", "sat.chd", Some("MK-81009")),
            ("dreamcast", "dc.chd", Some("T-8101N")),
            ("ps2", "ps2.chd", Some("SLUS20946")),
            ("psp", "psp.chd", Some("ULUS10041")),
            ("psx", "ps1-zstd.chd", None),
            ("ps2", "ps2-zstd.chd", None),
        ] {
            let p = d.join(format!("roms/{system}/{file}"));
            write(&p, &std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/chd").join(file)).unwrap());
            assert_eq!(serial(system, &p).as_deref(), want, "{file}");
        }
    }
}
