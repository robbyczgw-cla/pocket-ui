//! A card of another system in the second slot with its games in a `Roms` folder, as PaperPlaneOS's start script names it
//! in the marker (here `POCKETUI_GAMES_CARD_ROOT`): the games are on the shelf under the names muOS, NextUI and Knulli
//! give their folders, a save beside a game is the game's, and a start that would load none although a save is there is
//! asked about (`foreign_save::unread`). A test binary of its own, one test: it sets variables for the whole process.

use pocket_ui::foreign_save::{self, unread};
use pocket_ui::frozen::{Game, Mark};
use pocket_ui::library;
use std::path::{Path, PathBuf};

fn put(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"bytes").unwrap();
}

/// A game of its own on a card of its own: (the games folder, the game).
fn card(tmp: &Path, name: &str, system: &str, file: &str) -> (PathBuf, PathBuf) {
    let games = tmp.join(name).join("roms");
    let rom = games.join(system).join(file);
    put(&rom);
    (games, rom)
}

#[test]
fn a_second_card_is_on_the_shelf_and_no_game_of_it_starts_as_new_unasked() {
    let states = tempfile::tempdir().unwrap();
    std::env::set_var("POCKETUI_STATES", states.path());
    the_games_are_on_the_shelf();
    a_start_that_would_load_nothing_is_asked_about(states.path());
}

fn the_games_are_on_the_shelf() {
    let tmp = tempfile::tempdir().unwrap();
    let roms = tmp.path().join("storage/roms");
    let card = tmp.path().join("run/paperplane-gamescard/Roms");
    let mut xml = String::from("<systemList>");
    for (id, exts) in [("gba", ".gba .zip"), ("snes", ".sfc .zip"), ("psx", ".chd .cue")] {
        std::fs::create_dir_all(roms.join(id)).unwrap();
        xml += &format!("<system><name>{id}</name><fullname>{id}</fullname><path>{}</path><extension>{exts}</extension><command>true</command></system>", roms.join(id).display());
    }
    xml += "</systemList>";
    let cfg = tmp.path().join("es_systems.cfg");
    std::fs::write(&cfg, xml).unwrap();
    put(&roms.join("gba/Own Game.gba"));
    let games: [(&str, PathBuf); 3] = [
        ("gba", card.join("Nintendo Game Boy Advance/Golden Sun.gba")),
        ("snes", card.join("Super Nintendo Entertainment System (SFC)/Super Metroid.sfc")),
        ("psx", card.join("psx/Vagrant Story.chd")),
    ];
    for (_, game) in &games {
        put(game);
    }
    put(&card.join("psx/Vagrant Story.srm"));
    let nextui = card.parent().unwrap().join("Saves/SFC/Super Metroid.sfc.sav");
    put(&nextui);

    std::env::set_var("POCKETUI_GAMES_CARD_ROOT", &card);
    let systems = library::load(&cfg).unwrap();
    for (id, game) in &games {
        let system = systems.iter().find(|s| s.name == *id).unwrap_or_else(|| panic!("no {id} on the shelf"));
        assert!(system.games.iter().any(|g| &g.path == game), "{id}: {:?}", system.games);
    }
    let gba = systems.iter().find(|s| s.name == "gba").unwrap();
    assert!(gba.games.iter().any(|g| g.path == roms.join("gba/Own Game.gba")), "beside the first card's own: {:?}", gba.games);

    let (save, _) = pocket_ui::case_knows_read::save_of("psx", &games[2].1).expect("the save beside the game");
    assert_eq!(save, card.join("psx/Vagrant Story.srm"));
    assert_eq!(foreign_save::find(&card, "snes", &games[1].1), Some(nextui));
    assert_eq!(foreign_save::find(&card, "gba", &games[0].1), None);
}

fn a_start_that_would_load_nothing_is_asked_about(states: &Path) {
    let tmp = tempfile::tempdir().unwrap();

    // A save beside the game under a name the player doesn't read.
    for (n, beside) in ["Pokemon.sav", "Pokemon.gba.sav", "Pokemon.gba.srm"].into_iter().enumerate() {
        let (games, rom) = card(tmp.path(), &format!("beside{n}"), "gba", "Pokemon.gba");
        assert!(!unread(&games, "gba", &rom, &[], None), "no save anywhere, nothing to ask");
        put(&rom.with_file_name(beside));
        assert!(unread(&games, "gba", &rom, &[], None), "{beside}: the player reads Pokemon.srm only");
        std::fs::write(rom.with_file_name("Pokemon.srm"), b"").unwrap();
        assert!(unread(&games, "gba", &rom, &[], None), "{beside}: an empty Pokemon.srm holds no save");
        put(&rom.with_file_name("Pokemon.srm"));
        assert!(!unread(&games, "gba", &rom, &[], None), "{beside}: its own save is loaded");
    }

    // DS: DraStic's folders, and what the DS player does read.
    for (n, theirs) in ["roms/nds/backup/Zelda.dsv", "MUOS/save/drastic/backup/Zelda.dsv", "saves/nds/drastic/saves/Zelda.dsv"].into_iter().enumerate() {
        let (games, rom) = card(tmp.path(), &format!("ds{n}"), "nds", "Zelda.nds");
        put(&games.parent().unwrap().join(theirs));
        assert!(unread(&games, "nds", &rom, &[], None), "{theirs}");
        for own in ["Zelda.sav", "Zelda.dsv", "Zelda.srm"] {
            put(&rom.with_file_name(own));
            assert!(!unread(&games, "nds", &rom, &[], None), "{theirs}: {own} is loaded");
            std::fs::remove_file(rom.with_file_name(own)).unwrap();
        }
    }

    // Manual states and their pictures on the first card are not what a start loads.
    let (games, rom) = card(tmp.path(), "states", "gba", "Metroid.gba");
    put(&games.parent().unwrap().join("saves/gba/Metroid.srm"));
    for file in ["Metroid.state1", "Metroid.state1.png", "Metroid.pstate2", "Metroid.pstate2.png", "Metroid.pstate.auto.z.png"] {
        put(&states.join("gba").join(file));
    }
    assert!(unread(&games, "gba", &rom, &[], None), "a manual state is not loaded at the start");
    // A moment of a game of the same name, this one never played: not its own.
    put(&states.join("gba/Metroid.pstate.auto.z"));
    assert!(unread(&games, "gba", &rom, &[], None), "another game's moment");
    // Its own Continue moment is what the start loads.
    let mark = Mark::new_for_patches("pocket-core", "mgba", &rom, &[], None);
    let played = Game { system: "gba".into(), path: rom.clone(), emulator: "pocket-core".into(), core: "mgba".into(), mark, patches: Vec::new() };
    assert!(!unread(&games, "gba", &rom, &[], Some(&played)), "Continue goes on from its moment");
}
