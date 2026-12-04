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
//!    1).bin" for "SLES_556.73.bin"), else the file's name.
//!
//! **What counts as found** ([`judge`]): never a "not a game" entry, never one of another system; then the answer's ROM
//! has the disc's serial (an answer with another serial is never the disc, whatever its name), or it is the very file
//! (same name and size), or one of the game's names is exactly the disc's title (the list's name, else the file's,
//! cleaned; never for a demo, beta or prototype disc). Anything else is no match: noted as not known, nothing saved, the
//! shelf keeps the painted spine; "Look up again" on the game's card asks afresh.

use std::path::Path;

use serde_json::Value;

use super::{num, text, Identity};

/// Systems whose games are discs (or images too big to checksum), asked for by [`DiscAsk`]: each one ScreenScraper has
/// an id for (`system_id`).
pub fn is_disc(system: &str) -> bool {
    matches!(
        system,
        "psx" | "ps1" | "playstation" | "ps2" | "psp" | "saturn" | "segacd" | "megacd" | "megacdjp" | "dreamcast" | "gamecube" | "gc" | "wii"
            | "pcenginecd" | "tg16cd" | "turbografxcd" | "tg-cd" | "neocd" | "neogeocd" | "3do" | "amigacd32" | "cdi" | "xbox"
    )
}

/// What a disc is asked for by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscAsk {
    /// The serial off the disc as `serialnum` sends it; None: the disc says none this reader finds.
    pub serial: Option<String>,
    /// The disc's family (how its serial compares: a GameCube id also by its four-letter game code).
    pub nintendo: bool,
    /// The title an answer must have: the Redump list's name for the serial, else the file's name cleaned.
    pub title: String,
    /// The game file's name (`romnom`): "Game.chd", "Game.cue".
    pub file: String,
    /// The data file's name and size when it is a raw image (the `.bin` a `.cue` names, an `.iso`).
    pub raw: Option<(String, u64)>,
    /// The Redump list's name with the data file's extension, when the serial gave one.
    pub list_file: Option<String>,
    /// The region the serial says (`us`, `eu`, `jp`, `kr`), where it says one.
    pub region: Option<&'static str>,
}

/// The region a serial names: a PlayStation or PSP serial's letters ("SCUS", "SLES", "SLPS", "ULJM"), a GameCube or
/// Wii id's fourth letter ("GALE01" is American, "GALP01" European). None where it doesn't say (Sega's numbers).
pub fn serial_region(system: &str, serial: &str) -> Option<&'static str> {
    let plain = plain(serial);
    match crate::disc_serial::family(system)? {
        crate::disc_serial::Family::PlayStation | crate::disc_serial::Family::Psp => match plain.get(2..4)? {
            "US" => Some("us"),
            "ES" => Some("eu"),
            "PS" | "PM" | "JS" | "JM" => Some("jp"),
            "KA" | "KS" => Some("kr"),
            _ => None,
        },
        crate::disc_serial::Family::Nintendo => match plain.as_bytes().get(3)? {
            b'E' => Some("us"),
            b'P' | b'D' | b'F' | b'S' | b'I' | b'H' | b'X' | b'Y' | b'U' => Some("eu"),
            b'J' => Some("jp"),
            b'K' => Some("kr"),
            _ => None,
        },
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
pub fn ask_for(system: &str, rom: &Path, serials: &crate::disc_serial::Cache, names: &crate::rom_id::Names, stop: &dyn Fn() -> bool) -> Option<(Identity, DiscAsk)> {
    let name = rom.file_name()?.to_str()?.to_string();
    let fam = crate::disc_serial::family(system);
    // The data file a sheet names; a sheet this reader doesn't follow (a `.cue` of audio tracks only) is asked by itself.
    let source = crate::disc_image::source_of(rom, fam == Some(crate::disc_serial::Family::Dreamcast), &stop)
        .unwrap_or_else(|| crate::disc_image::Source { path: rom.to_path_buf(), start: 0 });
    let size = crate::background_io::metadata(&source.path).ok()?.len();
    // The serial the identify thread read (still the file's), else read now; a stop leaves the game for the next run.
    let cached = fam.and_then(|_| serials.serial(rom, &source.path));
    let serial = match (fam, &cached) {
        (Some(_), Some(s)) => s.clone(),
        // A file that can't be read for a serial now (a damaged container, a card busy) is asked by its name; a
        // serial read later gives it a new identity, asked again.
        (Some(_), None) => crate::disc_serial::serial_for(system, rom, &stop).unwrap_or(None),
        (None, _) => None,
    };
    if stop() {
        return None;
    }
    let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    // The list's name was given for the cached serial: only while that is still the file's.
    let listed = names.get(rom).filter(|_| crate::disc_serial::dat(system).is_some() && cached.is_some()).cloned();
    let title = listed.clone().unwrap_or_else(|| crate::disc_serial::clean_stem(crate::covers::strip_release_number(stem)));
    let data_name = source.path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
    let ext = source.path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_string();
    let list_file = listed.map(|l| if ext.is_empty() { l } else { format!("{l}.{ext}") });
    // A `.gdi`'s tracks are called "track03.bin": no name to ask by, and never "the very file".
    let raw = (source.raw() && !generic(&source.path)).then(|| (data_name, size));
    let crc = serial.as_deref().map_or(0, |s| crc32fast::hash(s.as_bytes()));
    let region = serial.as_deref().and_then(|s| serial_region(system, s));
    let ask = DiscAsk {
        region,
        serial: serial.map(|s| crate::disc_serial::api_serial(system, &s)),
        nintendo: fam == Some(crate::disc_serial::Family::Nintendo),
        title,
        file: name.clone(),
        raw,
        list_file,
    };
    Some((Identity { crc, size, alt: None, name }, ask))
}

/// A data file named only by its place on the disc ("track03.bin", "Track 1.bin").
fn generic(path: &Path) -> bool {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
    stem.strip_prefix("track").is_some_and(|rest| rest.trim_start_matches([' ', '_', '-']).bytes().all(|b| b.is_ascii_digit()))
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
    let name = ask.list_file.as_deref().unwrap_or(&ask.file);
    out.push(Step { by: By::Name, params: vec![("romnom", name.to_string())] });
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
    // The system asked by, said by the answer.
    if jeu.get("systeme").map_or(0, |s| num(s, "id")) != system_id {
        return None;
    }
    let rom = jeu.get("rom");
    let rom_text = |key: &str| rom.map(|r| text(r, key)).unwrap_or_default();
    if let Some(serial) = &ask.serial {
        let ours = plain(serial);
        let romserial = rom_text("romserial");
        let theirs: Vec<&str> = romserial.split([',', ';', '/', ' ']).map(str::trim).filter(|t| !t.is_empty()).collect();
        let same = theirs.iter().any(|t| {
            // A GameCube or Wii id also by its game code, a part of Redump's "DL-DOL-GALE-USA".
            plain(t) == ours || (ask.nintendo && ours.len() == 6 && t.split('-').any(|part| plain(part) == ours[..4]))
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
    let lower = ask.title.to_ascii_lowercase();
    if ["demo", "beta", "proto", "sample", "kiosk", "preview", "trial"].iter().any(|t| lower.contains(&format!("({t}")) || lower.contains(&format!("[{t}"))) {
        return None;
    }
    names.iter().any(|n| title_matches(&ask.title, n)).then_some(Sure::Title)
}

/// A name compared: as people say it (`display_name`: tags gone, a trailing article to the front), letters and digits
/// only, without a leading "the".
fn key(name: &str) -> String {
    let k = crate::covers::normalize(&crate::library::display_name(name));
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
        DiscAsk { serial: serial.map(str::to_string), nintendo: false, title: title.into(), file: "Game.chd".into(), raw: None, list_file: None, region: None }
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
            nintendo: false,
            title: "Some Game (Europe)".into(),
            file: "SLES_556.73.cue".into(),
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
        let gc = DiscAsk { nintendo: true, ..ask(Some("GALE01"), "x") };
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
        let melee = DiscAsk { serial: Some("GALE01".into()), nintendo: true, region: serial_region("gamecube", "GALE01"), ..ask(None, "GALE01") };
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
        assert!(title_matches("Final Fantasy VII (Europe) (Disc 2)", "Final Fantasy VII"));
        assert!(!title_matches("Final Fantasy X", "Final Fantasy X: International"));
        assert!(!title_matches("Final Fantasy", "Final Fantasy X"));
        assert!(!title_matches("Final Fantasy X", "Final Fantasy X-2"));
        assert!(!title_matches("Ridge Racer", "Ridge Racer Type 4"));
        assert!(!title_matches("", "Anything"));
        assert!(!title_matches("Metal Gear Solid - Special Missions", "Metal Gear Solid"));
    }
    #[test]
    fn every_disc_system_has_an_id() {
        for s in ["psx", "ps1", "playstation", "ps2", "psp", "saturn", "segacd", "megacd", "megacdjp", "dreamcast", "gamecube", "gc", "wii", "pcenginecd", "tg16cd", "turbografxcd", "tg-cd", "neocd", "neogeocd", "3do", "amigacd32", "cdi", "xbox"] {
            assert!(is_disc(s), "{s}");
            assert!(super::super::system_id(s).is_some(), "{s} has no ScreenScraper id");
            assert!(crate::rom_id::dat_name(s).is_none() && !crate::arcade_names::is_arcade(s), "{s} is no cartridge or arcade system");
        }
        assert!(!is_disc("gba") && !is_disc("arcade"));
    }
}
