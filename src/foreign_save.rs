//! The saves of a game on the games card in the second slot that the player doesn't read: another system's in folders of
//! their own (muOS, Knulli, NextUI, MinUI), or beside the game under another name. A start that would load nothing asks
//! first (`app_games_card`); on the player's word pocket-core takes a copy of a save that is plainly the game's
//! (`take_over`). Another system's file is only ever read.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Systems whose battery save is one plain file that another system writes the same way.
const PLAIN: &[&str] = &["gb", "gbc", "gba", "nes", "snes", "megadrive", "genesis", "mastersystem", "gamegear", "psx"];

/// Whether a start of `rom` is asked about first: another save of it is there and the start would load none. `patches`
/// are the game's active ones, `game` how a start sees a game that was played here before.
pub fn unread(games: &Path, system: &str, rom: &Path, patches: &[PathBuf], game: Option<&crate::frozen::Game>) -> bool {
    !loads_battery(system, rom, patches) && !game.is_some_and(resumes) && find(games, system, rom).is_some()
}

/// Whether the player finds a battery save of its own to load: `<game>.srm`, for DS also `.sav` and DraStic's `.dsv`
/// (`libretro::use_save_extension`), beside the game or in pocket-core's saves folder where it has one. An empty file is
/// none.
fn loads_battery(system: &str, rom: &Path, patches: &[PathBuf]) -> bool {
    let core_saves = if cfg!(feature = "brick") { std::env::var_os("POCKET_CORE_SAVE_DIR") } else { None };
    let Some(dir) = core_saves.map(|d| PathBuf::from(d).join(system)).or_else(|| rom.parent().map(Path::to_path_buf)) else { return false };
    let stem = crate::softpatch::save_stem(rom, patches);
    let endings: &[&str] = if system == "nds" { &["sav", "srm", "dsv", "DSV"] } else { &["srm"] };
    endings.iter().any(|e| dir.join(format!("{stem}.{e}")).metadata().is_ok_and(|m| m.is_file() && m.len() > 0))
}

/// Whether a start goes on from the game's own Continue moment. A state in the folder alone doesn't say so: manual states
/// aren't loaded by themselves, and a game of the same name shares the folder.
pub fn resumes(game: &crate::frozen::Game) -> bool {
    game.mark.is_some() && crate::frozen::is_frozen(game, &crate::frozen::resume_files(game))
}

/// A save of `rom`, a game of `system` on the card whose games are in `games` (`library::games_card_root`), that the
/// player may not read: beside the game, or where another system keeps its saves.
pub fn find(games: &Path, system: &str, rom: &Path) -> Option<PathBuf> {
    find_all(games, system, rom).into_iter().next()
}

/// Every save `find` looks for.
fn find_all(games: &Path, system: &str, rom: &Path) -> Vec<PathBuf> {
    let (Ok(within), Some(dir)) = (rom.strip_prefix(games), rom.parent()) else { return Vec::new() };
    let (Some(file), Some(stem)) = (rom.file_name().and_then(|n| n.to_str()), rom.file_stem().and_then(|n| n.to_str())) else { return Vec::new() };
    let mut found = beside(system, dir, file, stem);
    found.extend(elsewhere(games, system, within, file, stem));
    // One file under two spellings (`saves` and `Saves` on FAT) counts once.
    let mut seen = Vec::new();
    found.retain(|p| {
        fs::metadata(p).is_ok_and(|m| {
            let new = !seen.contains(&(m.dev(), m.ino()));
            seen.push((m.dev(), m.ino()));
            new
        })
    });
    found
}

fn all_in<'a>(dir: &'a Path, names: &'a [String]) -> impl Iterator<Item = PathBuf> + 'a {
    names.iter().map(|n| dir.join(n)).filter(|p| p.is_file())
}

/// Other emulators' names beside the game, and DraStic's `backup` folder there.
fn beside(system: &str, dir: &Path, file: &str, stem: &str) -> Vec<PathBuf> {
    let mut names = vec![format!("{stem}.sav"), format!("{file}.sav"), format!("{file}.srm")];
    let more: &[&str] = match system {
        "psx" => &["mcr", "mcd"],
        "n64" => &["eep", "sra", "fla"],
        _ => &[],
    };
    names.extend(more.iter().map(|e| format!("{stem}.{e}")));
    let mut found: Vec<PathBuf> = all_in(dir, &names).collect();
    if system == "nds" {
        found.extend(all_in(&dir.join("backup"), &[format!("{stem}.dsv")]));
    }
    found
}

/// The card's top: above `Roms`, or the games folder itself on a card with the systems at its top (ArkOS, dArkOS).
fn card_top(games: &Path) -> &Path {
    match games.file_name().and_then(|n| n.to_str()) {
        Some(name) if name.eq_ignore_ascii_case("roms") => games.parent().unwrap_or(games),
        _ => games,
    }
}

/// Where muOS, Knulli, NextUI and MinUI keep saves. None on a card with the systems at its top: those keep a save beside
/// its game.
fn elsewhere(games: &Path, system: &str, within: &Path, file: &str, stem: &str) -> Vec<PathBuf> {
    let card = card_top(games);
    let Some(folder) = within.components().next().and_then(|c| c.as_os_str().to_str()).filter(|_| card != games) else { return Vec::new() };
    let mut names = vec![format!("{stem}.srm"), format!("{file}.sav"), format!("{stem}.sav"), format!("{file}.srm")];
    // DraStic and DSperate are no cores and have folders of their own.
    let ds: &[&str] = if system == "nds" { &["drastic/saves", "advanced_drastic/saves", "dsperate"] } else { &[] };
    if system == "nds" {
        names.extend([format!("{stem}.dsv"), format!("{file}.dsv")]);
    }
    let mut found = Vec::new();
    // Knulli has a folder per system, NextUI and MinUI one per tag.
    for saves in ["saves", "Saves"] {
        for sub in folders(&card.join(saves)) {
            let Some(name) = sub.file_name().and_then(|n| n.to_str()) else { continue };
            if of_this_game(name, folder, system) {
                found.extend(all_in(&sub, &names));
                for d in ds {
                    found.extend(all_in(&sub.join(d), &names));
                }
            }
        }
    }
    if system == "nds" {
        for d in ["drastic", "drastic-legacy"] {
            found.extend(all_in(&card.join("MUOS/save").join(d).join("backup"), &names));
        }
    }
    // muOS: a folder per core, its own player's also by the game's folders; a game of either system may share a core.
    for base in ["MUOS/save/file", "MUOS/pickles/sram"] {
        let base = card.join(base);
        found.extend(all_in(&base, &names));
        for core in folders(&base) {
            found.extend(all_in(&core, &names));
            if let Some(by_folder) = within.parent().map(|p| core.join(p)) {
                found.extend(all_in(&by_folder, &names));
            }
        }
    }
    found
}

/// Copies the save another system left for `rom` to `own`, the game's battery save, when it is plainly this game's: the
/// only one there, uncompressed and of a size `whole` accepts for `core` (`core_options::core_id`), which asks for `size`
/// bytes. Never onto a file that is there. The folder it came from and the bytes.
pub fn take_over(games: &Path, system: &str, rom: &Path, core: &str, size: usize, own: &Path) -> io::Result<Option<(String, Vec<u8>)>> {
    // Only a name that is certainly free: a look that fails says nothing about that.
    if !PLAIN.contains(&system) || !matches!(fs::symlink_metadata(own), Err(e) if e.kind() == io::ErrorKind::NotFound) {
        return Ok(None);
    }
    let [save] = &find_all(games, system, rom)[..] else { return Ok(None) };
    if !whole(system, core, fs::metadata(save)?.len(), size as u64) {
        return Ok(None);
    }
    let bytes = fs::read(save)?;
    // RetroArch's compressed save, which can be as long as the core's by chance.
    if bytes.starts_with(b"#RZIPv") {
        return Ok(None);
    }
    crate::fsutil::create_whole(own, &bytes)?;
    Ok(Some((save.parent().and_then(|d| d.strip_prefix(card_top(games)).ok()).map_or_else(String::new, |d| d.display().to_string()), bytes)))
}

/// Whether a file of `len` bytes is a whole save for a core that asks for `size` before the first frame. Some ask for the
/// largest there is, while another system wrote the cartridge's own size.
fn whole(system: &str, core: &str, len: u64, size: u64) -> bool {
    let shorter = match core {
        // Written without its unused end.
        "genesis_plus_gx" => true,
        // The sizes a Game Boy Advance cartridge keeps, in the same byte order in all of them, EEPROM included.
        "gpsp" | "mgba" | "armgba" => system == "gba" && [512, 0x2000, 0x8000, 0x10000].contains(&len),
        _ => false,
    };
    len > 0 && (len == size || (len < size && shorter))
}

/// Whether the save folder `name` is for the games of `folder` (a system's folder in `roms`).
fn of_this_game(name: &str, folder: &str, system: &str) -> bool {
    name.eq_ignore_ascii_case(folder)
        || name.eq_ignore_ascii_case(system)
        || crate::layouts::split_tag(folder).1.is_some_and(|tag| name.eq_ignore_ascii_case(tag))
        || crate::layouts::system_ids(name).contains(&system)
}

fn folders(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn put(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"save").unwrap();
    }

    #[test]
    fn a_save_of_another_system_is_found_where_that_system_keeps_it() {
        let cases = [
            ("muOS", "ROMS", "Nintendo Game Boy Advance", "MUOS/save/file/mGBA/Metroid.srm"),
            ("muOS pickles", "ROMS", "gba", "MUOS/pickles/sram/gpsp/gba/Metroid.srm"),
            ("Knulli", "roms", "gba", "saves/gba/Metroid.srm"),
            ("NextUI", "Roms", "Game Boy Advance (GBA)", "Saves/GBA/Metroid.gba.sav"),
            ("MinUI's other core", "Roms", "Game Boy Advance (GBA)", "Saves/MGBA/Metroid.gba.sav"),
        ];
        for (card, games, folder, save) in cases {
            let dir = TestDir::new("foreign-save");
            let games = dir.join(games);
            let rom = games.join(folder).join("Metroid.gba");
            put(&rom);
            assert_eq!(find(&games, "gba", &rom), None, "{card}: no save, nothing to ask");
            put(&dir.join(save));
            assert_eq!(find(&games, "gba", &rom), Some(dir.join(save)), "{card}");
        }
    }

    #[test]
    fn another_games_and_other_systems_saves_are_not_this_ones() {
        let dir = TestDir::new("foreign-save-not");
        let games = dir.join("roms");
        let rom = games.join("gba/Metroid.gba");
        put(&rom);
        for other in ["saves/snes/Metroid.srm", "saves/gba/Metroid Fusion.srm", "Saves/savestates/gba/Metroid.state"] {
            put(&dir.join(other));
        }
        assert_eq!(find(&games, "gba", &rom), None);
        // A game that isn't on the card, and a card with the systems at its top.
        put(&dir.join("saves/gba/Metroid.srm"));
        assert_eq!(find(&games, "gba", &dir.join("elsewhere/gba/Metroid.gba")), None);
        put(&dir.join("gba/Metroid.gba"));
        assert_eq!(find(&dir, "gba", &dir.join("gba/Metroid.gba")), None);
    }

    /// Takes over for `roms/<system>/Game.<system>` with `saves` (from the card's top) there, on a core that keeps 4 bytes:
    /// what `take_over` says and what the game's own save then holds. The other system's files stay byte for byte.
    fn take(system: &str, saves: &[(&str, &[u8])]) -> (Option<String>, Option<Vec<u8>>) {
        let core = if system == "megadrive" { "genesis_plus_gx" } else { "gambatte" };
        let dir = TestDir::new("take-over");
        let games = dir.join("roms");
        let rom = games.join(system).join(format!("Game.{system}"));
        put(&rom);
        for (path, bytes) in saves {
            put(&dir.join(path));
            std::fs::write(dir.join(path), bytes).unwrap();
        }
        let own = rom.with_extension("srm");
        let taken = take_over(&games, system, &rom, core, 4, &own).unwrap().map(|(from, _)| from);
        for (path, bytes) in saves {
            assert_eq!(std::fs::read(dir.join(path)).unwrap(), *bytes, "{path} stays as it was");
        }
        (taken, std::fs::read(own).ok())
    }

    #[test]
    fn only_the_one_save_that_fits_exactly_is_copied() {
        let one = [("saves/gba/Game.srm", &b"save"[..])];
        assert_eq!(take("gba", &one), (Some("saves/gba".into()), Some(b"save".to_vec())));
        let two = [("saves/gba/Game.srm", &b"save"[..]), ("Saves/GBA/Game.gba.sav", &b"more"[..])];
        assert_eq!(take("gba", &two), (None, None), "which of two is not for pocket-ui to say");
        for other_size in [&b"sav"[..], b"saved"] {
            assert_eq!(take("gba", &[("saves/gba/Game.srm", other_size)]), (None, None));
        }
        assert_eq!(take("nds", &[("saves/nds/Game.sav", &b"save"[..])]), (None, None), "a DS save is left");
        assert_eq!(take("n64", &[("saves/n64/Game.srm", &b"save"[..])]), (None, None), "an N64 save is left");
        let md = |bytes: &[u8]| take("megadrive", &[("saves/megadrive/Game.srm", bytes)]);
        assert_eq!(md(b"sav"), (Some("saves/megadrive".into()), Some(b"sav".to_vec())), "shorter is whole there");
        assert_eq!(md(b""), (None, None));
        assert_eq!(md(b"saved"), (None, None));
    }

    #[test]
    fn a_game_boy_advance_core_takes_the_shorter_cartridge_sizes_only() {
        for core in ["gpsp", "mgba", "armgba"] {
            for len in [512, 0x2000, 0x8000, 0x10000, 0x20000] {
                assert!(whole("gba", core, len, 0x20000), "{core}: {len}");
            }
            // With a clock's bytes behind it, cut off, and larger than the core's.
            for len in [0, 513, 0x8010, 0x20010, 0x40000] {
                assert!(!whole("gba", core, len, 0x20000), "{core}: {len}");
            }
            assert!(!whole("gb", core, 0x2000, 0x8000), "{core}: a Game Boy game keeps exactly its own size");
        }
        assert!(!whole("gba", "gba_ds", 0x8000, 0x20000), "no other core");
    }

    #[test]
    fn a_save_that_is_there_is_never_replaced() {
        let dir = TestDir::new("take-over-there");
        let games = dir.join("roms");
        let rom = games.join("gb/Game.gb");
        let own = games.join("gb/Game.srm");
        put(&rom);
        put(&dir.join("saves/gb/Game.srm"));
        std::fs::write(dir.join("saves/gb/Game.srm"), b"save").unwrap();
        std::fs::write(&own, b"").unwrap();
        assert_eq!(take_over(&games, "gb", &rom, "gambatte", 4, &own).unwrap(), None);
        assert_eq!(std::fs::read(&own).unwrap(), b"", "an empty one stays too");
        std::fs::remove_file(&own).unwrap();
        std::os::unix::fs::symlink(dir.join("nowhere"), &own).unwrap();
        assert_eq!(take_over(&games, "gb", &rom, "gambatte", 4, &own).unwrap(), None);
        assert!(std::fs::symlink_metadata(&own).unwrap().is_symlink());
        // One that arrives between the look and the write, also on a card without a rename that can't replace.
        std::fs::remove_file(&own).unwrap();
        for old_card in [false, true] {
            let _card = old_card.then(crate::fsutil::no_way::old_exfat);
            std::fs::write(&own, b"theirs").unwrap();
            assert_eq!(crate::fsutil::create_whole(&own, b"mine").unwrap_err().kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(std::fs::read(&own).unwrap(), b"theirs");
            std::fs::remove_file(&own).unwrap();
            crate::fsutil::create_whole(&own, b"mine").unwrap();
            assert_eq!(std::fs::read(&own).unwrap(), b"mine");
        }
        assert_eq!(std::fs::read_dir(games.join("gb")).unwrap().count(), 2, "no temporary file stays");
    }
}
