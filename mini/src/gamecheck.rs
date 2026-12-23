//! "Why does this game not start?" (DOWN on a game's card, "Saves & check", then Game check): the cause of the last
//! failed start of this game, and a check of the marked game on demand. It reads and never writes: the player's files
//! stay byte for byte as they were.
//!
//! What it looks at: the game file (there, not empty, a zip with a game in it), the core the start would use (the same
//! choice `core::core_for_system` makes), the system's BIOS files in `<card>/BIOS` (required or optional, their size,
//! and for well-known files a CRC-32 read in pieces; an unknown CRC is "not checked", never "wrong"), and the lists a
//! disc game is made of: a `.cue` and its tracks, a `.m3u` and its discs (each list read only up to 64 KiB and 32
//! entries, paths only inside the game's folder, a list inside a list not followed, no disc image read). A missing
//! optional PS1 BIOS is a note: the core's own one starts most games.

use std::io::Read;
use std::path::{Path, PathBuf};

/// How serious a finding is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Fine,
    Note,
    Problem,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub level: Level,
    /// English; the page translates it.
    pub text: String,
    /// A file name or path that goes with it (shown as it is, never translated).
    pub detail: Option<String>,
}

fn f(level: Level, text: &str, detail: Option<String>) -> Finding {
    Finding { level, text: text.into(), detail }
}

/// What the check found, worst first, and the last failed start of this game when there was one.
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub last_start: Option<String>,
    pub findings: Vec<Finding>,
}

impl Report {
    #[cfg(test)]
    pub fn worst(&self) -> Level {
        self.findings.iter().map(|f| f.level).max().unwrap_or(Level::Fine)
    }
}

/// Lists are read up to this many bytes.
pub const LIST_BYTES: u64 = 64 << 10;
/// And up to this many entries.
pub const LIST_ENTRIES: usize = 32;

/// A well-known BIOS file: its size and CRC-32 (lower-case name).
const KNOWN: &[(&str, u64, Option<u32>)] = &[
    ("scph5501.bin", 524_288, Some(0x8D8C_B7E4)),
    ("scph1001.bin", 524_288, Some(0x3715_7331)),
    ("scph5500.bin", 524_288, Some(0xFF3E_EB8C)),
    ("scph5502.bin", 524_288, Some(0xD786_F0B9)),
    ("scph7001.bin", 524_288, Some(0x5022_24B6)),
    ("psxonpsp660.bin", 524_288, Some(0x5660_F34F)),
    ("disksys.rom", 8_192, Some(0x5E60_7DCF)),
    ("syscard3.pce", 262_144, Some(0x6D9A_73EF)),
    ("lynxboot.img", 512, Some(0x0D97_3C9D)),
    // Sega CD: several releases per region; the size alone is checked.
    ("bios_cd_u.bin", 131_072, None),
    ("bios_cd_e.bin", 131_072, None),
    ("bios_cd_j.bin", 131_072, None),
];

/// The record of the last failed start, in the app's data (written by the player and the shelf, read here).
pub fn problem_file(data: &Path) -> PathBuf {
    data.join("start-problem.json")
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Problem {
    rom: PathBuf,
    cause: String,
}

/// Notes why a game did not start (one record: the latest).
pub fn note_problem(data: &Path, rom: &Path, cause: &str) {
    let p = Problem { rom: rom.to_path_buf(), cause: cause.into() };
    if let Ok(b) = serde_json::to_vec(&p) {
        let _ = std::fs::create_dir_all(data);
        let _ = crate::core::saves::write_atomic(&problem_file(data), &b);
    }
}

/// The game started: its old record goes.
pub fn clear_problem(data: &Path, rom: &Path) {
    if last_problem(data, rom).is_some() {
        let _ = std::fs::remove_file(problem_file(data));
    }
}

/// The cause of this game's last failed start, if the latest record is about it.
pub fn last_problem(data: &Path, rom: &Path) -> Option<String> {
    let b = crate::core::saves::read_bounded(&problem_file(data), 16 << 10).ok()?;
    let p: Problem = serde_json::from_slice(&b).ok()?;
    (p.rom == rom).then_some(p.cause)
}

/// The player's refusal in words a player understands (`core::host::Refusal`).
pub fn cause_of(r: &crate::core::host::Refusal) -> String {
    use crate::core::host::Refusal as R;
    match r {
        R::Missing(_) => "The core file is missing".into(),
        R::MissingBios(_) => "A required BIOS file is missing".into(),
        R::NotLoadable(_) => "The core could not be loaded".into(),
        R::HwRender => "This core needs graphics the built-in player does not have".into(),
        R::Game(_) => "The game file could not be read".into(),
        R::LoadFailed => "The core refused the game file".into(),
        R::FellOver => "The core stopped while loading".into(),
        R::Cancelled | R::SystemLauncher => r.to_string(),
        R::Busy => "Another game was still running".into(),
        R::UnsafeSave(_) => "Its save folder is unclear".into(),
    }
}

/// The check of one game on this card. `data`: the app's data (the last failed start).
pub fn check(sd: &Path, data: &Path, os: crate::os::Os, system: &str, rom: &Path) -> Report {
    let mut out = Vec::new();
    game_file(rom, &mut out);
    match crate::core::core_for_system(os, sd, system, rom, None) {
        Ok(core) if core.is_file() => out.push(f(Level::Fine, "Core found", core.file_name().map(|n| n.to_string_lossy().into_owned()))),
        Ok(core) => out.push(f(Level::Problem, "The core file is missing", Some(core.display().to_string()))),
        Err(_) => out.push(f(Level::Note, "No RetroArch core for it here: the system starts it its own way", None)),
    }
    bios(&sd.join("BIOS"), system, &mut out);
    let ext = rom.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "cue" => cue(rom, &mut out),
        "m3u" => m3u(rom, &mut out),
        _ => {}
    }
    if out.iter().all(|f| f.level == Level::Fine) {
        out.push(f(Level::Fine, "Nothing missing found", None));
    }
    out.sort_by(|a, b| b.level.cmp(&a.level));
    Report { last_start: last_problem(data, rom), findings: out }
}

fn game_file(rom: &Path, out: &mut Vec<Finding>) {
    let name = rom.file_name().map(|n| n.to_string_lossy().into_owned());
    match std::fs::metadata(rom) {
        Err(_) => out.push(f(Level::Problem, "The game file is missing", name)),
        Ok(m) if !m.is_file() => out.push(f(Level::Problem, "The game is not a file", name)),
        Ok(m) if m.len() == 0 => out.push(f(Level::Problem, "The game file is empty", name)),
        Ok(_) if rom.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) => match pocket_ui::archive::picked_entry(rom, &[]) {
            Ok(_) => out.push(f(Level::Fine, "The zip holds a game", name)),
            Err(e) => out.push(f(Level::Problem, "The zip holds no game it can start", Some(e))),
        },
        Ok(_) => out.push(f(Level::Fine, "The game file is there", name)),
    }
}

/// CRC-32 of a small file in pieces.
fn crc_of(path: &Path) -> Option<u32> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; 64 << 10];
    let mut h = crc32fast::Hasher::new();
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            return Some(h.finalize());
        }
        h.update(&buf[..n]);
    }
}

fn bios(dir: &Path, system: &str, out: &mut Vec<Finding>) {
    let Some((files, required)) = crate::core_registry::bios_files(system) else { return };
    // The card's BIOS folder by lower-case name (FAT is case-blind).
    let present: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().filter(|e| e.path().is_file()).map(|e| (e.file_name().to_string_lossy().to_ascii_lowercase(), e.path())).collect())
        .unwrap_or_default();
    let mut good = 0;
    let mut missing = Vec::new();
    for name in files {
        let lower = name.to_ascii_lowercase();
        let Some((_, path)) = present.iter().find(|(n, _)| *n == lower) else {
            missing.push(*name);
            continue;
        };
        let len = std::fs::metadata(path).map_or(0, |m| m.len());
        let known = KNOWN.iter().find(|(n, _, _)| *n == lower);
        if len == 0 {
            out.push(f(Level::Problem, "A BIOS file is empty", Some(name.to_string())));
        } else if let Some((_, size, _)) = known.filter(|(_, size, _)| *size != len) {
            out.push(f(Level::Problem, "A BIOS file has the wrong size", Some(format!("{name}: {len} bytes, {size} expected"))));
        } else if let Some((_, _, Some(want))) = known {
            if crc_of(path) == Some(*want) {
                good += 1;
                out.push(f(Level::Fine, "BIOS checked", Some(name.to_string())));
            } else {
                // Not one of the dumps this check knows: not necessarily wrong.
                good += 1;
                out.push(f(Level::Note, "BIOS of a version this check does not know (not checked)", Some(name.to_string())));
            }
        } else {
            good += 1;
            out.push(f(Level::Fine, "BIOS there", Some(name.to_string())));
        }
    }
    match required {
        crate::core_registry::BiosNeed::Optional if good == 0 => out.push(f(Level::Note, "No BIOS: the core uses its own, most games start", Some(files.join(", ")))),
        crate::core_registry::BiosNeed::Optional => {}
        crate::core_registry::BiosNeed::AnyOne if good == 0 => out.push(f(Level::Problem, "A BIOS file is missing (one of these)", Some(missing.join(", ")))),
        crate::core_registry::BiosNeed::AnyOne => {}
        crate::core_registry::BiosNeed::Each => {
            for m in missing {
                out.push(f(Level::Problem, "A BIOS file is missing", Some(m.to_string())));
            }
        }
    }
}

/// A list's text: at most [`LIST_BYTES`] (a longer one is read that far and said so).
fn list_text(path: &Path, out: &mut Vec<Finding>) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(LIST_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > LIST_BYTES {
        bytes.truncate(LIST_BYTES as usize);
        out.push(f(Level::Note, "The list is long: only its start was checked", path.file_name().map(|n| n.to_string_lossy().into_owned())));
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// A list entry as a path in the game's folder, or None for one that leaves it (absolute, or `..`).
fn inside(folder: &Path, entry: &str) -> Option<PathBuf> {
    let rel = Path::new(entry.trim());
    if rel.is_absolute() || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir)) {
        return None;
    }
    Some(folder.join(rel))
}

/// The entry's file: there and not empty, or a finding. `disc`: the disc's number in a playlist (None: a track).
fn entry_file(path: &Path, shown: &str, disc: Option<usize>, out: &mut Vec<Finding>) -> bool {
    let (empty, missing, detail) = match disc {
        Some(n) => ("Empty disc", "Missing disc", format!("{n} · {shown}")),
        None => ("Empty track", "Missing track", shown.to_string()),
    };
    match std::fs::metadata(path) {
        Ok(m) if m.is_file() && m.len() > 0 => true,
        Ok(m) if m.is_file() => {
            out.push(f(Level::Problem, empty, Some(detail)));
            false
        }
        _ => {
            out.push(f(Level::Problem, missing, Some(detail)));
            false
        }
    }
}

/// The FILE lines of a cue sheet.
fn cue_files(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            let rest = l.strip_prefix("FILE ").or_else(|| l.strip_prefix("file "))?;
            let name = if let Some(r) = rest.strip_prefix('"') { r.split('"').next()? } else { rest.split_whitespace().next()? };
            Some(name.to_string())
        })
        .collect()
}

fn cue(path: &Path, out: &mut Vec<Finding>) {
    let Some(text) = list_text(path, out) else {
        out.push(f(Level::Problem, "The cue sheet does not read", None));
        return;
    };
    let folder = path.parent().unwrap_or(Path::new("."));
    let files = cue_files(&text);
    if files.is_empty() {
        out.push(f(Level::Problem, "The cue sheet names no track file", None));
        return;
    }
    let mut ok = 0;
    for (i, name) in files.iter().enumerate() {
        if i == LIST_ENTRIES {
            out.push(f(Level::Note, "More tracks than this check reads", None));
            break;
        }
        match inside(folder, name) {
            None => out.push(f(Level::Problem, "A track lies outside the game's folder", Some(name.clone()))),
            Some(p) => ok += usize::from(entry_file(&p, name, None, out)),
        }
    }
    if ok == files.len().min(LIST_ENTRIES) {
        out.push(f(Level::Fine, "Every track is there", Some(format!("{ok}"))));
    }
}

fn m3u(path: &Path, out: &mut Vec<Finding>) {
    let Some(text) = list_text(path, out) else {
        out.push(f(Level::Problem, "The playlist does not read", None));
        return;
    };
    let folder = path.parent().unwrap_or(Path::new("."));
    let entries: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
    if entries.is_empty() {
        out.push(f(Level::Problem, "The playlist names no disc", None));
        return;
    }
    let mut ok = 0;
    for (i, e) in entries.iter().enumerate() {
        if i == LIST_ENTRIES {
            out.push(f(Level::Note, "More discs than this check reads", None));
            break;
        }
        let Some(p) = inside(folder, e) else {
            out.push(f(Level::Problem, "A disc lies outside the game's folder", Some((*e).to_string())));
            continue;
        };
        if !entry_file(&p, e, Some(i + 1), out) {
            continue;
        }
        let ext = p.extension().map(|x| x.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        if ext == "m3u" {
            // A list inside a list: not followed.
            out.push(f(Level::Note, "A playlist inside the playlist (not checked)", Some((*e).to_string())));
            continue;
        }
        if ext == "cue" {
            // One level down: the disc's tracks (a cue never leads further).
            let mut inner = Vec::new();
            cue(&p, &mut inner);
            let bad: Vec<Finding> = inner.into_iter().filter(|x| x.level == Level::Problem).collect();
            if !bad.is_empty() {
                out.extend(bad);
                continue;
            }
        }
        ok += 1;
    }
    if ok == entries.len().min(LIST_ENTRIES) {
        out.push(f(Level::Fine, "Every disc is there", Some(format!("{ok}"))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Card(PathBuf);

    impl Card {
        fn new(name: &str) -> Card {
            let d = std::env::temp_dir().join(format!("mini-gamecheck-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(d.join("BIOS")).unwrap();
            std::fs::create_dir_all(d.join("RetroArch/.retroarch/cores")).unwrap();
            std::fs::write(d.join("RetroArch/.retroarch/cores/pcsx_rearmed_libretro.so"), b"core").unwrap();
            Card(d)
        }

        fn put(&self, rel: &str, bytes: &[u8]) -> PathBuf {
            let p = self.0.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, bytes).unwrap();
            p
        }

        fn check(&self, system: &str, rom: &Path) -> Report {
            check(&self.0, &self.0.join("data"), crate::os::Os::Unknown, system, rom)
        }

        /// Every file on the card with its bytes and time: a check must leave them exactly so.
        fn snapshot(&self) -> Vec<(PathBuf, Vec<u8>, std::time::SystemTime)> {
            fn walk(d: &Path, out: &mut Vec<(PathBuf, Vec<u8>, std::time::SystemTime)>) {
                for e in std::fs::read_dir(d).unwrap().flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        walk(&p, out);
                    } else {
                        let m = std::fs::metadata(&p).unwrap();
                        out.push((p.clone(), std::fs::read(&p).unwrap(), m.modified().unwrap()));
                    }
                }
            }
            let mut v = Vec::new();
            walk(&self.0, &mut v);
            v.sort_by(|a, b| a.0.cmp(&b.0));
            v
        }
    }

    impl Drop for Card {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn has(r: &Report, level: Level, text: &str) -> bool {
        r.findings.iter().any(|f| f.level == level && f.text.contains(text))
    }

    #[test]
    fn a_good_cue_game_with_no_bios_is_fine_with_a_note_and_nothing_changes() {
        let c = Card::new("goodcue");
        let rom = c.put("Roms/PS/Game/Game.cue", b"FILE \"Game (Track 1).bin\" BINARY\n  TRACK 01 MODE2/2352\nFILE \"Game (Track 2).bin\" BINARY\n");
        c.put("Roms/PS/Game/Game (Track 1).bin", b"data");
        c.put("Roms/PS/Game/Game (Track 2).bin", b"audio");
        let before = c.snapshot();
        let r = c.check("psx", &rom);
        assert!(has(&r, Level::Fine, "Every track is there"), "{:?}", r.findings);
        assert!(has(&r, Level::Note, "No BIOS"), "optional PS1 BIOS is a note: {:?}", r.findings);
        assert!(r.worst() < Level::Problem, "{:?}", r.findings);
        assert_eq!(c.snapshot(), before, "the check writes nothing");
    }

    #[test]
    fn missing_and_empty_tracks_and_discs_are_named_and_lists_stay_inside_the_folder() {
        let c = Card::new("broken");
        let rom = c.put("Roms/PS/Game/Game.cue", b"FILE \"Game (Track 1).bin\" BINARY\nFILE \"../../escape.bin\" BINARY\nFILE \"Game (Track 3).bin\" BINARY\n");
        c.put("Roms/PS/Game/Game (Track 1).bin", b"");
        let r = c.check("psx", &rom);
        assert!(has(&r, Level::Problem, "Empty track"));
        assert!(has(&r, Level::Problem, "outside the game's folder"));
        assert!(r.findings.iter().any(|f| f.text == "Missing track" && f.detail.as_deref() == Some("Game (Track 3).bin")));
        // A playlist: disc 2 missing, by its path; a list inside a list is not followed.
        let m3u = c.put("Roms/PS/FF/FF.m3u", b"#EXTM3U\nFF (Disc 1).cue\nFF (Disc 2).cue\nmore.m3u\n");
        c.put("Roms/PS/FF/FF (Disc 1).cue", b"FILE \"FF (Disc 1).bin\" BINARY\n");
        c.put("Roms/PS/FF/FF (Disc 1).bin", b"d1");
        c.put("Roms/PS/FF/more.m3u", b"FF.m3u\n");
        let r = c.check("psx", &m3u);
        assert!(r.findings.iter().any(|f| f.text == "Missing disc" && f.detail.as_deref() == Some("2 · FF (Disc 2).cue")), "{:?}", r.findings);
        assert!(has(&r, Level::Note, "playlist inside"));
        // An empty list, and a long one read only so far (64 KiB, 32 entries).
        let empty = c.put("Roms/PS/E/E.m3u", b"# nothing\n");
        assert!(has(&c.check("psx", &empty), Level::Problem, "names no disc"));
        let mut long = String::new();
        for i in 0..40 {
            long.push_str(&format!("d{i}.chd\n"));
            c.put(&format!("Roms/PS/L/d{i}.chd"), b"x");
        }
        let long = c.put("Roms/PS/L/L.m3u", long.as_bytes());
        let r = c.check("psx", &long);
        assert!(has(&r, Level::Note, "More discs"));
        assert!(has(&r, Level::Fine, "Every disc is there"));
    }

    #[test]
    fn bios_files_by_size_and_crc_required_ones_block_optional_ones_never() {
        let c = Card::new("bios");
        let rom = c.put("Roms/PS/Game.chd", b"x");
        // A placeholder BIOS (empty) and one of the wrong size.
        c.put("BIOS/scph5501.bin", b"");
        let r = c.check("psx", &rom);
        assert!(has(&r, Level::Problem, "BIOS file is empty"), "{:?}", r.findings);
        c.put("BIOS/scph5501.bin", &[0u8; 1000]);
        assert!(has(&c.check("psx", &rom), Level::Problem, "wrong size"));
        // The right size, a dump it does not know: a note, not a problem.
        c.put("BIOS/scph5501.bin", &vec![0u8; 524_288]);
        let r = c.check("psx", &rom);
        assert!(has(&r, Level::Note, "does not know"), "{:?}", r.findings);
        assert!(r.worst() < Level::Problem);
        // A required BIOS (Famicom Disk System) missing blocks; present with its size it is fine.
        let fds = c.put("Roms/FDS/Zelda.fds", b"x");
        assert!(has(&c.check("fds", &fds), Level::Problem, "A BIOS file is missing"));
        c.put("BIOS/DISKSYS.ROM", &vec![1u8; 8192]);
        let r = c.check("fds", &fds);
        assert!(!has(&r, Level::Problem, "BIOS"), "{:?}", r.findings);
    }

    #[test]
    fn an_empty_game_file_and_the_last_failed_start_are_shown() {
        let c = Card::new("last");
        let rom = c.put("Roms/GBA/Empty.gba", b"");
        assert!(has(&c.check("gba", &rom), Level::Problem, "empty"));
        let data = c.0.join("data");
        note_problem(&data, &rom, &cause_of(&crate::core::host::Refusal::LoadFailed));
        assert_eq!(c.check("gba", &rom).last_start.as_deref(), Some("The core refused the game file"));
        let other = c.put("Roms/GBA/Other.gba", b"x");
        assert_eq!(c.check("gba", &other).last_start, None, "only the game it is about");
        clear_problem(&data, &other);
        assert!(last_problem(&data, &rom).is_some(), "another game's start leaves it");
        clear_problem(&data, &rom);
        assert!(last_problem(&data, &rom).is_none());
    }
}
