//! Disc games on ScreenScraper ([docs/SCREENSCRAPER.md](../docs/SCREENSCRAPER.md) "Discs"): a disc image has no
//! checksum worth working out (gigabytes, and a CHD's or a CSO's is the packer's), so it is asked for by what it says of
//! itself and by its name, and every answer is checked before anything of it is kept.
//!
//! **What it is asked by**, one `jeuInfos` after the other, the next only when the one before brought nothing sure:
//! 1. **Its serial** (`disc_serial`, read off the disc: "SLUS-20946", "MK-81009", "GALE01"), `serialnum` with the file's
//!    name.
//! 2. **Its name and size**, for a raw image only (`.iso`, `.bin`, `.gcm`: a container's size is no disc's): the data
//!    file's name with `romtaille`.
//! 3. **Its name** alone: the Redump list's name when the disc's serial gave one ("Final Fantasy VII (Europe) (Disc
//!    1).bin" for "SLES_556.73.bin"), else the file's name. A playlist's own name is the player's ("FF7.m3u"), so the
//!    name of the first disc in it is asked first.
//!
//! **What counts as found** ([`judge`]): never a "not a game" entry, never one of another system; then the answer's ROM
//! has the disc's serial (an answer with another serial is never the disc, whatever its name), or it is the very file
//! (same name and size), or one of the game's names is exactly the disc's title (the list's name, else the file's,
//! cleaned; never for a demo, beta or prototype disc). Anything else is no match: noted as not known, nothing saved, the
//! shelf keeps the painted spine; "Refresh artwork" on the game's card asks afresh.

use std::path::Path;

use serde_json::Value;

use super::{num, text, Identity};

/// Systems whose games are discs or modern card/digital images too large to checksum, asked for by [`DiscAsk`]: each
/// one ScreenScraper has an id for (`system_id`).
pub fn is_disc(system: &str) -> bool {
    matches!(
        crate::covers::art_system(system),
        "psx" | "ps1" | "playstation" | "ps2" | "ps3" | "psp" | "psvita" | "saturn" | "segacd" | "megacd" | "megacdjp" | "dreamcast"
            | "gamecube" | "gc" | "wii" | "wiiu" | "3ds" | "n3ds"
            | "pcenginecd" | "tg16cd" | "turbografxcd" | "tg-cd" | "neocd" | "neogeocd" | "3do" | "amigacd32" | "cdi" | "xbox"
    )
}

/// ScreenScraper's `romtype` parameter for a game looked up through [`DiscAsk`]: `"iso"` for optical discs, `"rom"` for
/// game cards and cartridges (3DS, PS Vita, large DS ROMs).
pub fn rom_type(system: &str) -> &'static str {
    match crate::covers::art_system(system) {
        "psx" | "ps1" | "playstation" | "ps2" | "ps3" | "psp" | "saturn" | "segacd" | "megacd" | "megacdjp" | "dreamcast"
            | "gamecube" | "gc" | "wii" | "wiiu"
            | "pcenginecd" | "tg16cd" | "turbografxcd" | "tg-cd" | "neocd" | "neogeocd" | "3do" | "amigacd32" | "cdi" | "xbox" => "iso",
        _ => "rom",
    }
}

/// The four-character Nintendo game code inside a GameCube/Wii disc id (`"GALE01"` → `"GALE"`), a 3DS NCCH product
/// code (`"CTR-P-AMKP"` → `"AMKP"`), or a DS header code (`"NTR-IPKE"` → `"IPKE"`).
pub fn nintendo_game_code(system: &str, serial: &str) -> Option<String> {
    match crate::disc_serial::family(system)? {
        crate::disc_serial::Family::Nintendo => {
            let p = plain(serial);
            (p.len() == 6).then(|| p[..4].to_string())
        }
        crate::disc_serial::Family::Nintendo3ds | crate::disc_serial::Family::NintendoDs => {
            serial.rsplit('-').next().map(plain).filter(|c| c.len() == 4)
        }
        _ => None,
    }
}

/// What a disc or large card image is asked for by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscAsk {
    /// The serial off the disc or card as `serialnum` sends it; None: the image says none this reader finds.
    pub serial: Option<String>,
    /// The four-character Nintendo game code (`"GALE"`, `"AMKP"`, `"IPKE"`) when the serial belongs to a Nintendo
    /// family whose releases share a game code across longer serial formats.
    pub game_code: Option<String>,
    /// The title an answer must have: the Redump list's name for the serial, else the file's name cleaned.
    pub title: String,
    /// The game file's name (`romnom`): "Game.chd", "Game.cue", "Game.3ds".
    pub file: String,
    /// The file name of a playlist's first disc ("Game (USA) (Disc 1).chd"), unless it only says its place in the set.
    pub first_disc: Option<String>,
    /// The data file's name and size when it is a raw image (the `.bin` a `.cue` names, an `.iso`, a `.3ds`/`.cci`).
    pub raw: Option<(String, u64)>,
    /// The Redump list's name with the data file's extension, when the serial gave one.
    pub list_file: Option<String>,
    /// The region the serial says (`us`, `eu`, `jp`, `kr`), where it says one.
    pub region: Option<&'static str>,
}

impl DiscAsk {
    /// The regions the file itself says it is of: its name's tags, the list's name's, a playlist's first disc's, else its
    /// serial's. Empty when it says none.
    pub fn own_regions(&self, stem: &str) -> Vec<String> {
        [Some(stem), self.list_file.as_deref(), self.first_disc.as_deref()]
            .into_iter()
            .flatten()
            .map(super::rom_regions)
            .find(|r| !r.is_empty())
            .unwrap_or_else(|| self.region.into_iter().collect())
            .into_iter()
            .map(str::to_string)
            .collect()
    }
}

/// The region a serial names: a PlayStation or PSP serial's letters ("SCUS", "SLES", "SLPS", "ULJM"), a GameCube, Wii,
/// 3DS or DS game code's fourth letter ("GALE01" is American, "CTR-P-AMKP" European). None where it doesn't say.
pub fn serial_region(system: &str, serial: &str) -> Option<&'static str> {
    let plain = plain(serial);
    let nintendo_region = |code_char: u8| match code_char {
        b'E' => Some("us"),
        b'P' | b'D' | b'F' | b'S' | b'I' | b'H' | b'X' | b'Y' | b'U' | b'Z' | b'V' | b'W' => Some("eu"),
        b'J' => Some("jp"),
        b'K' => Some("kr"),
        _ => None,
    };
    match crate::disc_serial::family(system)? {
        crate::disc_serial::Family::PlayStation | crate::disc_serial::Family::Psp => match plain.get(2..4)? {
            "US" => Some("us"),
            "ES" => Some("eu"),
            "PS" | "PM" | "JS" | "JM" => Some("jp"),
            "KA" | "KS" => Some("kr"),
            _ => None,
        },
        crate::disc_serial::Family::Nintendo => nintendo_region(*plain.as_bytes().get(3)?),
        crate::disc_serial::Family::Nintendo3ds | crate::disc_serial::Family::NintendoDs => {
            let code = nintendo_game_code(system, serial)?;
            nintendo_region(*code.as_bytes().get(3)?)
        }
        _ => None,
    }
}

/// ScreenScraper's region codes as the serial's: Europe's countries and Australia are `eu`.
fn region_group(code: &str) -> Option<&'static str> {
    Some(match code.trim() {
        "us" | "ca" => "us",
        "eu" | "uk" | "fr" | "de" | "sp" | "it" | "nl" | "se" | "dk" | "fi" | "no" | "pt" | "au" | "nz" | "ru" | "pl" => "eu",
        "jp" => "jp",
        "kr" => "kr",
        _ => return None,
    })
}

/// The disc's identity for the index (`crc`: the serial's CRC, 0 for none, so a disc whose serial is read later is asked
/// again; `size`: its data file's) and what it is asked by. None when its file can't be read now.
/// `list`: the Redump list's name for a serial, asked for one `serials` doesn't have yet.
pub fn ask_for(
    system: &str,
    rom: &Path,
    serials: &crate::disc_serial::Cache,
    names: &crate::rom_id::Names,
    list: &mut dyn FnMut(&str) -> Option<String>,
    stop: &dyn Fn() -> bool,
) -> Option<(Identity, DiscAsk)> {
    let name = rom.file_name()?.to_str()?.to_string();
    let fam = crate::disc_serial::family(system);
    let is_placeholder = {
        #[cfg(any(not(target_os = "android"), feature = "handheld"))]
        {
            crate::android_handheld::picked::is_placeholder(rom)
        }
        #[cfg(all(target_os = "android", not(feature = "handheld")))]
        {
            false
        }
    };
    // Only optical disc systems follow sheets (`.m3u`/`.cue`/`.gdi`), strictly confined to the entry sheet's folder.
    // Loose Nintendo 3DS/DS ROMs and other card/cartridge systems always use their direct file path.
    // When a verified regular handle is opened here, size, cache validation, and serial reading all use that same handle.
    let resolved = if is_placeholder {
        None
    } else if rom_type(system) == "iso" {
        crate::disc_image::resolve_of(rom, fam == Some(crate::disc_serial::Family::Dreamcast), &stop).ok().flatten()
    } else {
        fam.and_then(|f| crate::disc_serial::resolve_for(f, rom, &stop).ok().flatten())
    };
    let (source, size, cached, serial) = if let Some(res) = resolved {
        let source = res.source.clone();
        let size = res.metadata().len();
        let cached = fam.and_then(|_| serials.serial_for_meta(rom, res.metadata()));
        let serial = match (fam, &cached) {
            (Some(_), Some(s)) => s.clone(),
            // A file that can't be read for a serial now (a damaged container, a card busy) is asked by its name; a
            // serial read later gives it a new identity, asked again.
            (Some(f), None) => crate::disc_serial::serial_from_resolved(f, res, &stop).unwrap_or(None),
            (None, _) => None,
        };
        (source, size, cached, serial)
    } else {
        let source = crate::disc_image::Source { path: rom.to_path_buf(), start: 0 };
        let size = if is_placeholder {
            #[cfg(any(not(target_os = "android"), feature = "handheld"))]
            {
                crate::android_handheld::picked::placeholder_size(&source.path).unwrap_or(0)
            }
            #[cfg(all(target_os = "android", not(feature = "handheld")))]
            {
                0
            }
        } else {
            // An audio-only sheet, a rejected out-of-bounds sheet, or a non-serial cartridge falls back to
            // name-only lookup without opening any sheet reference; non-regular files (FIFOs/dirs) and escaping
            // entry-sheet symlinks are rejected without reading outside metadata.
            let is_sheet = matches!(
                source.path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(),
                Some("m3u" | "cue" | "gdi")
            );
            let meta = if is_sheet {
                crate::background_io::check().ok()?;
                std::fs::symlink_metadata(&source.path).ok()?
            } else {
                crate::background_io::metadata(&source.path).ok()?
            };
            if !meta.file_type().is_file() {
                return None;
            }
            meta.len()
        };
        (source, size, None, None)
    };
    if stop() {
        return None;
    }
    let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    // `names` was made from the cached serials: only while that is still the file's. A serial read just now is looked up.
    let listed = match (&cached, &serial) {
        _ if crate::disc_serial::dat(system).is_none() => None,
        (Some(_), _) => names.get(rom).cloned(),
        (None, Some(s)) => list(s),
        (None, None) => None,
    };
    let playlist = is_marked_playlist(system, rom);
    let first_disc = if playlist { crate::disc_image::first_disc_name(rom, &stop).filter(|n| !generic(Path::new(n))) } else { None };
    let title = listed.clone().unwrap_or_else(|| crate::disc_serial::clean_stem(crate::covers::strip_release_number(stem)));
    let data_name = source.path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
    let ext = source.path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_string();
    let list_file = listed.map(|l| if ext.is_empty() { l } else { format!("{l}.{ext}") });
    // A `.gdi`'s tracks are called "track03.bin": no name to ask by, and never "the very file".
    let raw = (!is_placeholder && source.raw() && !generic(&source.path)).then(|| (data_name, size));
    let mut crc = serial.as_deref().map_or(0, |s| crc32fast::hash(s.as_bytes()));
    if playlist {
        // Playlists were once asked for by their own name only, and per-disc pictures left out of what was noted: a line
        // from then doesn't count, so each is asked for once more.
        crc ^= PLAYLIST_BY_ITS_DISC;
    }
    let region = serial.as_deref().and_then(|s| serial_region(system, s));
    let game_code = serial.as_deref().and_then(|s| nintendo_game_code(system, s));
    let ask = DiscAsk {
        region,
        serial: serial.map(|s| crate::disc_serial::api_serial(system, &s)),
        game_code,
        title,
        file: name.clone(),
        first_disc,
        raw,
        list_file,
    };
    Some((Identity { crc, size, alt: None, name }, ask))
}

/// Told apart from the index lines of before `DiscAsk::first_disc` (`ask_for`).
const PLAYLIST_BY_ITS_DISC: u32 = 0x4D33_5531;

/// Whether the file's identity carries [`PLAYLIST_BY_ITS_DISC`]: a disc system's playlist whose text is on the card.
fn is_marked_playlist(system: &str, rom: &Path) -> bool {
    !super::is_placeholder(rom) && rom_type(system) == "iso" && super::is_playlist(rom)
}

/// The identity 1.0.0 noted the same playlist under: its disc's serial and size without the mark. A game found then is
/// still known. None for any other file.
pub fn former_identity(system: &str, rom: &Path, id: &Identity) -> Option<Identity> {
    is_marked_playlist(system, rom).then(|| Identity { crc: id.crc ^ PLAYLIST_BY_ITS_DISC, ..id.clone() })
}

/// The identities the same disc has while no serial can be read off it, 1.0.0's playlists' among them; none for a file
/// that isn't a disc.
pub fn identities_without_serial(system: &str, rom: &Path, id: &Identity) -> Vec<Identity> {
    if !is_disc(system) {
        return Vec::new();
    }
    let marks: &[u32] = if is_marked_playlist(system, rom) { &[PLAYLIST_BY_ITS_DISC, 0] } else { &[0] };
    marks.iter().map(|&crc| Identity { crc, ..id.clone() }).collect()
}

/// A data file named only by its place on the disc or in the set ("track03.bin", "Track 1.bin", "Disc 1.cue", "cd2.iso").
fn generic(path: &Path) -> bool {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
    ["track", "disc", "disk", "cd"]
        .iter()
        .any(|place| stem.strip_prefix(place).is_some_and(|rest| rest.trim_start_matches([' ', '_', '-']).bytes().all(|b| b.is_ascii_digit())))
}

/// One question of the chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub by: By,
    /// `serialnum`, `romnom`, `romtaille` as sent.
    pub params: Vec<(&'static str, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Serial,
    NameAndSize,
    Name,
}

/// The questions for a disc, in order (see the module's text).
pub fn steps(ask: &DiscAsk) -> Vec<Step> {
    let mut out = Vec::new();
    if let Some(serial) = &ask.serial {
        // No `romnom` with it: an answer to the serial alone can't be a guess by a name (live 03.12.2026).
        out.push(Step { by: By::Serial, params: vec![("serialnum", serial.clone())] });
    }
    if let Some((name, size)) = &ask.raw {
        out.push(Step { by: By::NameAndSize, params: vec![("romnom", name.clone()), ("romtaille", size.to_string())] });
    }
    // Some sets are known by a playlist's name too ("Final Fantasy VII (USA).m3u"): it stays the last question.
    let names = match &ask.list_file {
        Some(listed) => vec![listed],
        None => ask.first_disc.iter().chain([&ask.file]).collect(),
    };
    out.extend(names.into_iter().map(|name| Step { by: By::Name, params: vec![("romnom", name.clone())] }));
    out
}

/// Why an answer counts as the disc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sure {
    /// Its ROM has the disc's serial.
    Serial,
    /// Its ROM is the very file: the same name and size.
    SameFile,
    /// One of its names is the disc's title.
    Title,
}

/// Letters and digits, uppercase: "SLUS-20946" and "slus_209.46" are "SLUS20946".
fn plain(s: &str) -> String {
    s.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_uppercase()).collect()
}

/// Whether a `jeuInfos` answer is the disc asked for by `step` under `system_id` ([`Sure`]), or None: not sure, kept as
/// not known.
pub fn judge(body: &[u8], ask: &DiscAsk, step: &Step, system_id: u32) -> Option<Sure> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let jeu = v.get("response")?.get("jeu")?;
    let names: Vec<String> = jeu.get("noms").and_then(Value::as_array).map(|l| l.iter().map(|n| text(n, "text")).collect()).unwrap_or_default();
    // Not a game (a demo disc's or a BIOS's entry, "ZZZ(notgame):…"), as a string or a JSON boolean.
    let notgame = match jeu.get("notgame") {
        Some(Value::Bool(b)) => *b,
        _ => matches!(text(jeu, "notgame").as_str(), "true" | "1"),
    };
    if notgame || names.iter().any(|n| n.trim_start().to_ascii_uppercase().starts_with("ZZZ")) {
        return None;
    }
    // The system asked by, said by the answer (Game Boy Color titles under a Game Boy folder are returned as system 10).
    let answer_system = jeu.get("systeme").map_or(0, |s| num(s, "id"));
    if answer_system != system_id && !(system_id == 9 && answer_system == 10) {
        return None;
    }
    let rom = jeu.get("rom");
    let rom_text = |key: &str| rom.map(|r| text(r, key)).unwrap_or_default();
    if let Some(serial) = &ask.serial {
        let ours = plain(serial);
        let romserial = rom_text("romserial");
        let theirs: Vec<&str> = romserial.split([',', ';', '/', ' ']).map(str::trim).filter(|t| !t.is_empty()).collect();
        let same = theirs.iter().any(|t| {
            // A GameCube, Wii, 3DS or DS serial also by its four-letter game code ("DL-DOL-GALE-USA", "LNA-CTR-AMKP-EUR").
            plain(t) == ours || ask.game_code.as_deref().is_some_and(|code| t.split('-').any(|part| plain(part) == code))
        });
        if same {
            return Some(Sure::Serial);
        }
        // Another serial: another release or another game, whatever its name says.
        if !theirs.is_empty() {
            return None;
        }
        // Asked by the serial alone (no name sent): ScreenScraper keeps no `romserial` (live 03.12.2026: none of 154
        // ROMs of Final Fantasy VII has one) but finds the game by it, its ROM of the serial's region. Sure unless that
        // region is another, or the list's name for the serial is none of the game's names.
        if step.by == By::Serial {
            let regions = rom_text("romregions");
            let rom_regions: Vec<&str> = regions.split(',').filter_map(region_group).collect();
            let other_region = matches!(ask.region, Some(r) if !rom_regions.is_empty() && !rom_regions.contains(&r));
            let other_name = ask.list_file.is_some() && !names.iter().any(|n| title_matches(&ask.title, n));
            return (!other_region && !other_name).then_some(Sure::Serial);
        }
    }
    if step.by == By::NameAndSize {
        let sent = |key: &str| step.params.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_str()).unwrap_or_default();
        if !sent("romtaille").is_empty() && rom_text("romsize") == sent("romtaille") && rom_text("romfilename").eq_ignore_ascii_case(sent("romnom")) {
            return Some(Sure::SameFile);
        }
    }
    // A demo, beta or prototype disc is never taken for the game by its name alone.
    // A playlist not named by the list goes by its own name or its first disc's.
    let disc_title = ask.first_disc.as_deref().filter(|_| ask.list_file.is_none()).and_then(|f| Path::new(f).file_stem()?.to_str()).map(crate::disc_serial::clean_stem);
    let titles: Vec<&str> = std::iter::once(ask.title.as_str()).chain(disc_title.as_deref()).collect();
    let unfinished = |title: &str| {
        let lower = title.to_ascii_lowercase();
        ["demo", "beta", "proto", "sample", "kiosk", "preview", "trial"].iter().any(|t| lower.contains(&format!("({t}")) || lower.contains(&format!("[{t}")))
    };
    if titles.iter().any(|t| unfinished(t)) {
        return None;
    }
    let is_title = |theirs: &str| titles.iter().any(|t| title_matches(t, theirs));
    if names.iter().any(|n| is_title(n)) {
        return Some(Sure::Title);
    }
    let rom_file = rom_text("romfilename");
    let rom_stem = Path::new(&rom_file).file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    (!rom_stem.is_empty() && is_title(rom_stem)).then_some(Sure::Title)
}

/// Folds common Latin diacritics and ligatures to plain ASCII letters so No-Intro ASCII filenames match ScreenScraper
/// titles such as "Pokémon" or "Ōkami" without loosening exact-title comparison.
fn fold_latin(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ā' | 'Á' | 'À' | 'Â' | 'Ä' | 'Ã' | 'Å' | 'Ā' => out.push('a'),
            'é' | 'è' | 'ê' | 'ë' | 'ē' | 'É' | 'È' | 'Ê' | 'Ë' | 'Ē' => out.push('e'),
            'í' | 'ì' | 'î' | 'ï' | 'ī' | 'Í' | 'Ì' | 'Î' | 'Ï' | 'Ī' => out.push('i'),
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'ō' | 'Ó' | 'Ò' | 'Ô' | 'Ö' | 'Õ' | 'Ø' | 'Ō' => out.push('o'),
            'ú' | 'ù' | 'û' | 'ü' | 'ū' | 'Ú' | 'Ù' | 'Û' | 'Ü' | 'Ū' => out.push('u'),
            'ñ' | 'Ñ' => out.push('n'),
            'ç' | 'Ç' => out.push('c'),
            'ý' | 'ÿ' | 'Ý' | 'Ÿ' => out.push('y'),
            'æ' | 'Æ' => out.push_str("ae"),
            'œ' | 'Œ' => out.push_str("oe"),
            'ß' => out.push_str("ss"),
            '&' => out.push_str("and"),
            other => out.push(other),
        }
    }
    out
}

/// A name compared: as people say it (`display_name`: tags gone, a trailing article to the front), letters and digits
/// only, Latin diacritics folded, without a leading "the".
fn key(name: &str) -> String {
    let k = crate::covers::normalize(&fold_latin(&crate::library::display_name(name)));
    k.strip_prefix("the").filter(|rest| !rest.is_empty()).map(str::to_string).unwrap_or(k)
}

/// Whether ScreenScraper's name `theirs` is the game called `ours`: the same name, letters and digits compared, tags and
/// a leading article aside. Nothing looser: "Final Fantasy X" is not "Final Fantasy X: International".
pub fn title_matches(ours: &str, theirs: &str) -> bool {
    let (a, b) = (key(ours), key(theirs));
    a.len() >= 2 && a == b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(serial: Option<&str>, title: &str) -> DiscAsk {
        DiscAsk { serial: serial.map(str::to_string), game_code: None, title: title.into(), file: "Game.chd".into(), first_disc: None, raw: None, list_file: None, region: None }
    }

    fn answer(system: u32, romserial: &str, names: &[&str], extra: &str) -> Vec<u8> {
        let noms: Vec<String> = names.iter().map(|n| format!("{{\"region\":\"us\",\"text\":\"{n}\"}}")).collect();
        format!(
            "{{\"response\":{{\"jeu\":{{\"id\":\"1\",\"notgame\":\"false\",\"systeme\":{{\"id\":\"{system}\"}},\"noms\":[{}],\"rom\":{{\"romserial\":\"{romserial}\",\"romfilename\":\"Game (USA).iso\",\"romsize\":\"1000\"}}{extra}}}}}}}",
            noms.join(",")
        )
        .into_bytes()
    }

    #[test]
    fn the_chain_asks_by_serial_then_name_and_size_then_the_lists_name() {
        let a = DiscAsk {
            serial: Some("SLES-55673".into()),
            game_code: None,
            title: "Some Game (Europe)".into(),
            file: "SLES_556.73.cue".into(),
            first_disc: None,
            raw: Some(("SLES_556.73.bin".into(), 1000)),
            list_file: Some("Some Game (Europe).bin".into()),
            region: Some("eu"),
        };
        let s = steps(&a);
        assert_eq!(s.iter().map(|s| s.by).collect::<Vec<_>>(), vec![By::Serial, By::NameAndSize, By::Name]);
        assert_eq!(s[0].params, vec![("serialnum", "SLES-55673".to_string())], "the serial alone");
        assert_eq!(s[1].params, vec![("romnom", "SLES_556.73.bin".to_string()), ("romtaille", "1000".to_string())]);
        assert_eq!(s[2].params, vec![("romnom", "Some Game (Europe).bin".to_string())]);
        // A container: no size is sent (a CHD's is the packer's).
        let chd = DiscAsk { raw: None, list_file: None, serial: None, ..a.clone() };
        assert_eq!(steps(&chd), vec![Step { by: By::Name, params: vec![("romnom", "SLES_556.73.cue".to_string())] }]);
        // A raw image: its name with its size, then alone (a size ScreenScraper doesn't have must not hide the name).
        let iso = DiscAsk { serial: None, file: "Game (USA).iso".into(), raw: Some(("Game (USA).iso".into(), 7)), list_file: None, ..a };
        assert_eq!(steps(&iso).iter().map(|s| s.by).collect::<Vec<_>>(), vec![By::NameAndSize, By::Name]);
        assert!(generic(Path::new("x/track03.bin")) && generic(Path::new("Track 1.bin")) && !generic(Path::new("Tracker (USA).bin")));
    }

    #[test]
    fn an_answer_with_the_discs_serial_is_sure_whatever_its_name() {
        let step = Step { by: By::Serial, params: vec![] };
        let a = ask(Some("SLUS-20946"), "SLUS_209.46");
        assert_eq!(judge(&answer(58, "SLUS-20946", &["Burnout 3"], ""), &a, &step, 58), Some(Sure::Serial));
        assert_eq!(judge(&answer(58, "SLUS20946, SLUS-20947", &["Burnout 3"], ""), &a, &step, 58), Some(Sure::Serial));
        // Another serial: never this disc, not even by its name.
        assert_eq!(judge(&answer(58, "SLUS-20000", &["Burnout 3"], ""), &a, &step, 58), None);
        let named = ask(Some("MK-81009"), "Sega Rally Championship");
        assert_eq!(judge(&answer(22, "MK-81088", &["Sega Rally Championship"], ""), &named, &step, 22), None);
        // No serial in the answer to the serial alone: ScreenScraper's usual answer, sure (no region to contradict).
        assert_eq!(judge(&answer(22, "", &["Sega Rally Championship"], ""), &named, &step, 22), Some(Sure::Serial));
        // To a name question, its name may still say it.
        let by_name = Step { by: By::Name, params: vec![] };
        assert_eq!(judge(&answer(22, "", &["Sega Rally Championship"], ""), &named, &by_name, 22), Some(Sure::Title));
        // A GameCube id against Redump's longer form, by its whole game code only.
        let gc = DiscAsk { game_code: nintendo_game_code("gamecube", "GALE01"), ..ask(Some("GALE01"), "x") };
        assert_eq!(judge(&answer(13, "DL-DOL-GALE-USA", &["Melee"], ""), &gc, &step, 13), Some(Sure::Serial));
        assert_eq!(judge(&answer(13, "DL-DOL-GALP-EUR", &["Melee"], ""), &gc, &step, 13), None);
        assert_eq!(judge(&answer(13, "XGALE9", &["Melee"], ""), &gc, &step, 13), None);
    }

    #[test]
    fn a_wrong_game_is_never_taken_for_the_disc() {
        let step = Step { by: By::Name, params: vec![("romnom", "Crash Bandicoot 2 - Cortex Strikes Back (USA).cue".into())] };
        let a = ask(None, "Crash Bandicoot 2 - Cortex Strikes Back (USA)");
        assert_eq!(judge(&answer(57, "", &["Crash Bandicoot 2: Cortex Strikes Back"], ""), &a, &step, 57), Some(Sure::Title));
        assert_eq!(judge(&answer(57, "", &["Crash Bandicoot 3: Warped"], ""), &a, &step, 57), None, "another game of the series");
        assert_eq!(judge(&answer(57, "", &["Crash Bandicoot"], ""), &a, &step, 57), None);
        let short = ask(None, "Crash Bandicoot 2 (USA)");
        assert_eq!(judge(&answer(57, "", &["Crash Bandicoot 2: Cortex Strikes Back"], ""), &short, &step, 57), None, "only the same name");
        // A demo disc is never the game by its name.
        for title in ["Crash Bandicoot 2 - Cortex Strikes Back (USA) (Demo)", "Crash Bandicoot 2 - Cortex Strikes Back [Beta]"] {
            assert_eq!(judge(&answer(57, "", &["Crash Bandicoot 2: Cortex Strikes Back"], ""), &ask(None, title), &step, 57), None, "{title}");
        }
        // Another system's game, one without a system, a "not a game" entry (as text or as a boolean), a broken answer.
        assert_eq!(judge(&answer(58, "", &["Crash Bandicoot 2: Cortex Strikes Back"], ""), &a, &step, 57), None);
        let no_system = String::from_utf8(answer(57, "", &["Crash Bandicoot 2: Cortex Strikes Back"], "")).unwrap().replace("\"systeme\":{\"id\":\"57\"},", "");
        assert_eq!(judge(no_system.as_bytes(), &a, &step, 57), None);
        let notgame = String::from_utf8(answer(57, "", &["Crash Bandicoot 2: Cortex Strikes Back"], "")).unwrap();
        assert_eq!(judge(notgame.replace("\"notgame\":\"false\"", "\"notgame\":\"true\"").as_bytes(), &a, &step, 57), None);
        assert_eq!(judge(notgame.replace("\"notgame\":\"false\"", "\"notgame\":true").as_bytes(), &a, &step, 57), None);
        assert_eq!(judge(&answer(57, "", &["ZZZ(notgame): Crash Bandicoot 2: Cortex Strikes Back"], ""), &a, &step, 57), None);
        assert_eq!(judge(b"Erreur", &a, &step, 57), None);
    }

    /// Live answers (03.12.2026, testdata/screenscraper/jeuInfos-disc-*.json): asked by the serial alone, ScreenScraper
    /// finds the game with no `romserial` in its answer; the serial's region and the list's name decide.
    #[test]
    fn a_live_answer_to_a_serial_is_sure_when_region_and_name_agree() {
        let psx = include_bytes!("../testdata/screenscraper/jeuInfos-disc-psx.json");
        let gc = include_bytes!("../testdata/screenscraper/jeuInfos-disc-gamecube.json");
        let step = Step { by: By::Serial, params: vec![("serialnum", "x".into())] };
        let ff7 = |serial: &str, list: Option<&str>| DiscAsk {
            serial: Some(serial.into()),
            region: serial_region("psx", serial),
            title: list.unwrap_or("SCUS_941.63").into(),
            list_file: list.map(|l| format!("{l}.bin")),
            ..ask(None, "")
        };
        assert_eq!(judge(psx, &ff7("SCUS-94163", None), &step, 57), Some(Sure::Serial));
        assert_eq!(judge(psx, &ff7("SCUS-94163", Some("Final Fantasy VII (USA) (Disc 1)")), &step, 57), Some(Sure::Serial));
        assert_eq!(judge(psx, &ff7("SCUS-94163", Some("Crash Bandicoot (USA)")), &step, 57), None, "the list names another game");
        assert_eq!(judge(psx, &ff7("SLES-55673", None), &step, 57), None, "a European serial, an American ROM");
        assert_eq!(judge(psx, &ff7("SCUS-94163", None), &step, 58), None, "another system");
        let melee = DiscAsk { serial: Some("GALE01".into()), game_code: nintendo_game_code("gamecube", "GALE01"), region: serial_region("gamecube", "GALE01"), ..ask(None, "GALE01") };
        assert_eq!(judge(gc, &melee, &step, 13), Some(Sure::Serial));
        // Not asked by the serial: a name question's answer needs its title.
        let by_name = Step { by: By::Name, params: vec![("romnom", "GALE01.iso".into())] };
        assert_eq!(judge(gc, &melee, &by_name, 13), None);
        assert_eq!((serial_region("ps2", "SLPM65002"), serial_region("psp", "ULES00151"), serial_region("wii", "RMGP01"), serial_region("saturn", "MK-81009")), (Some("jp"), Some("eu"), Some("eu"), None));
    }

    #[test]
    fn the_very_file_by_name_and_size_is_sure() {
        let a = ask(None, "Junk Name");
        let step = Step { by: By::NameAndSize, params: vec![("romnom", "game (usa).iso".into()), ("romtaille", "1000".into())] };
        assert_eq!(judge(&answer(23, "", &["Something Else"], ""), &a, &step, 23), Some(Sure::SameFile));
        let other = Step { params: vec![("romnom", "game (usa).iso".into()), ("romtaille", "999".into())], ..step };
        assert_eq!(judge(&answer(23, "", &["Something Else"], ""), &a, &other, 23), None);
    }

    #[test]
    fn titles_compare_as_people_say_them() {
        assert!(title_matches("Legend of Dragoon, The (USA) (Disc 1)", "The Legend of Dragoon"));
        assert!(title_matches("Legend of Zelda, The - The Minish Cap (USA)", "The Legend of Zelda: The Minish Cap"));
        assert!(title_matches("Final Fantasy VII (Europe) (Disc 2)", "Final Fantasy VII"));
        assert!(title_matches("Pokemon - Emerald Version (USA, Europe)", "Pokémon Emerald Version"));
        assert!(title_matches("Okami (USA)", "Ōkami"));
        assert!(title_matches("Yoshi's Cookie (USA)", "Yoshi's Cookie"));
        assert!(title_matches("Ys III - Wanderers from Ys (USA)", "Ys III: Wanderers from Ys"));
        assert!(title_matches("X-Men - Mutant Apocalypse (USA)", "X-Men: Mutant Apocalypse"));
        assert!(title_matches("Rune Factory - A Fantasy Harvest Moon (USA)", "Rune Factory: A Fantasy Harvest Moon"));
        assert!(title_matches("Sonic & Knuckles (World)", "Sonic and Knuckles"));
        assert!(!title_matches("Pokemon - FireRed Version (USA)", "Pokémon LeafGreen Version"));
        assert!(!title_matches("Final Fantasy X", "Final Fantasy X: International"));
        assert!(!title_matches("Final Fantasy", "Final Fantasy X"));
        assert!(!title_matches("Final Fantasy X", "Final Fantasy X-2"));
        assert!(!title_matches("Ridge Racer", "Ridge Racer Type 4"));
        assert!(!title_matches("", "Anything"));
        assert!(!title_matches("Metal Gear Solid - Special Missions", "Metal Gear Solid"));
    }

    #[test]
    fn judge_handles_gbc_in_gb_folder_diacritics_and_romfilename_stem() {
        let step = Step { by: By::Name, params: vec![("romnom", "Pokemon - Red Version (USA, Europe).zip".into())] };
        let a = ask(None, "Pokemon - Red Version (USA, Europe)");
        // Shortened display title ("Pokémon Red") still matches when ScreenScraper's matched romfilename has the exact title.
        let body = r#"{"response":{"jeu":{"id":"10","notgame":"false","systeme":{"id":"9"},"noms":[{"region":"us","text":"Pokémon Red"}],"rom":{"romserial":"","romfilename":"Pokemon - Red Version (USA, Europe).gb","romsize":"1048576"}}}}"#;
        assert_eq!(judge(body.as_bytes(), &a, &step, 9), Some(Sure::Title));
        // Game Boy Color entry (system 10) inside a Game Boy folder (system 9) is accepted, while unrelated systems are rejected.
        let gbc_body = r#"{"response":{"jeu":{"id":"11","notgame":"false","systeme":{"id":"10","parentid":"9"},"noms":[{"region":"us","text":"The Legend of Zelda: Link's Awakening DX"}],"rom":{"romserial":"","romfilename":"Legend of Zelda, The - Link's Awakening DX (USA, Europe).gbc","romsize":"1048576"}}}}"#;
        let zelda = ask(None, "Legend of Zelda, The - Link's Awakening DX (USA, Europe)");
        assert_eq!(judge(gbc_body.as_bytes(), &zelda, &step, 9), Some(Sure::Title));
        assert_eq!(judge(gbc_body.as_bytes(), &zelda, &step, 12), None, "GBA must not accept a GBC answer");
        // Aliases normalize cleanly in is_disc and rom_type.
        assert!(is_disc("vita") && is_disc("saturnjp") && is_disc("gc") && is_disc("ps1"));
        assert_eq!(rom_type("vita"), "rom");
        assert_eq!(rom_type("saturnjp"), "iso");
    }
    #[test]
    fn every_disc_system_has_an_id() {
        for s in ["psx", "ps1", "playstation", "ps2", "ps3", "psp", "psvita", "saturn", "segacd", "megacd", "megacdjp", "dreamcast", "gamecube", "gc", "wii", "wiiu", "3ds", "n3ds", "pcenginecd", "tg16cd", "turbografxcd", "tg-cd", "neocd", "neogeocd", "3do", "amigacd32", "cdi", "xbox"] {
            assert!(is_disc(s), "{s}");
            assert!(super::super::system_id(s).is_some(), "{s} has no ScreenScraper id");
            assert!(crate::rom_id::dat_name(s).is_none() && !crate::arcade_names::is_arcade(s), "{s} is no cartridge or arcade system");
        }
        assert_eq!(rom_type("3ds"), "rom");
        assert_eq!(rom_type("n3ds"), "rom");
        assert_eq!(rom_type("psvita"), "rom");
        assert_eq!(rom_type("psx"), "iso");
        assert_eq!(rom_type("wiiu"), "iso");
        assert!(!is_disc("gba") && !is_disc("arcade"));
    }

    #[test]
    fn ask_for_blocks_sheet_escape_and_keeps_loose_nintendo_roms_direct() {
        let dir = crate::testutil::TestDir::new("disc-ask-bounds");
        let outside = dir.join("outside/secret.bin");
        std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
        let psx_bytes = crate::disc_serial::test_image("BOOT = cdrom:\\SLES_556.73;1\r\n", 2352);
        std::fs::write(&outside, &psx_bytes).unwrap();

        let psx_dir = dir.join("roms/psx");
        std::fs::create_dir_all(&psx_dir).unwrap();
        let evil_cue = psx_dir.join("Evil.cue");
        let cue_text = "FILE \"../../outside/secret.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n";
        std::fs::write(&evil_cue, cue_text).unwrap();

        let cache = crate::disc_serial::Cache::default();
        let names = crate::rom_id::Names::default();
        let (id, ask) = ask_for("psx", &evil_cue, &cache, &names, &mut |_| None, &|| false).expect("falls back to sheet itself");
        assert_eq!(ask.serial, None, "must not read serial from escaped target");
        assert_eq!(id.size, cue_text.len() as u64, "metadata must not read escaped target size");
        assert_eq!(ask.raw, None, "must not expose escaped target as raw file");

        #[cfg(unix)]
        {
            let link = psx_dir.join("link.bin");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            let sym_cue = psx_dir.join("Sym.cue");
            let sym_text = "FILE \"link.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n";
            std::fs::write(&sym_cue, sym_text).unwrap();
            let (id, ask) = ask_for("psx", &sym_cue, &cache, &names, &mut |_| None, &|| false).expect("falls back to sheet itself");
            assert_eq!(ask.serial, None, "must not read serial through escaping symlink");
            assert_eq!(id.size, sym_text.len() as u64, "metadata must not follow escaping symlink");

            // Entry-sheet symlink pointing outside the ROM folder is blocked at the entry sheet itself.
            let outside_cue = dir.join("outside/secret.cue");
            std::fs::write(&outside_cue, "FILE \"secret.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n").unwrap();
            let entry_link = psx_dir.join("EntryEscape.cue");
            std::os::unix::fs::symlink(&outside_cue, &entry_link).unwrap();
            assert_eq!(crate::disc_serial::serial_for("psx", &entry_link, &|| false).unwrap(), None);
            assert!(ask_for("psx", &entry_link, &cache, &names, &mut |_| None, &|| false).is_none(), "entry-sheet symlink escape must not read external sheet or metadata");
        }

        // A playlist's first disc is a name to ask by only inside the playlist's own folder.
        for (line, name) in [("../../outside/secret.bin", None), ("/etc/passwd", None), ("a/b/Game (USA) (Disc 1).chd", Some("Game (USA) (Disc 1).chd")), ("Disc 1/Disc 1.cue", None)] {
            let list = psx_dir.join("List.m3u");
            std::fs::write(&list, line).unwrap();
            assert_eq!(ask_for("psx", &list, &cache, &names, &mut |_| None, &|| false).unwrap().1.first_disc.as_deref(), name, "{line}");
        }

        // Loose Nintendo 3DS / DS ROMs never follow disc sheets even within the same folder.
        let n3ds_dir = dir.join("roms/3ds");
        std::fs::create_dir_all(&n3ds_dir).unwrap();
        let mut ncsd = vec![0u8; 0x600];
        ncsd[0x100..0x104].copy_from_slice(b"NCSD");
        ncsd[0x120..0x124].copy_from_slice(&1u32.to_le_bytes());
        ncsd[0x300..0x304].copy_from_slice(b"NCCH");
        ncsd[0x350..0x35A].copy_from_slice(b"CTR-P-AMKP");
        let real_3ds = n3ds_dir.join("Mario Kart 7 (Europe).3ds");
        std::fs::write(&real_3ds, &ncsd).unwrap();
        let fake_cue = n3ds_dir.join("Fake.cue");
        let fake_text = "FILE \"Mario Kart 7 (Europe).3ds\" BINARY\n  TRACK 01 MODE1/2048\n    INDEX 01 00:00:00\n";
        std::fs::write(&fake_cue, fake_text).unwrap();
        assert_eq!(crate::disc_serial::serial_for("3ds", &real_3ds, &|| false).unwrap().as_deref(), Some("CTR-P-AMKP"));
        assert_eq!(crate::disc_serial::serial_for("3ds", &fake_cue, &|| false).unwrap(), None);
        let (fake_id, fake_ask) = ask_for("3ds", &fake_cue, &cache, &names, &mut |_| None, &|| false).unwrap();
        assert_eq!(fake_ask.serial, None);
        assert_eq!(fake_id.size, fake_text.len() as u64);
    }
}
