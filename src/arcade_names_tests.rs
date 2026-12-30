//! Arcade sets get their pictures under their set's title (Discord, 0.8.1: "a FBNeo rompack runs perfectly but I can't
//! scrape a single cover"): the FBNeo list names the set, the collections file the pictures under that name.

use super::*;
use crate::game_pictures::{Fetched as Got, Kind, Remote};
use crate::testutil::TestDir;
use std::cell::RefCell;

// One function pointer type for every call: `rom_id::run_until` is generic over `stop`, and each closure of its own would
// be compiled as another copy of it.
fn never_stop() -> bool {
    false
}

const NEVER_STOP: fn() -> bool = never_stop;

/// A few sets as libretro-database's `metadat/fbneo-split/FBNeo - Arcade Games.dat` writes them (tabs, one rom line).
pub(crate) const FBNEO_DAT: &str = "clrmamepro (\n\tname \"FBNeo - Arcade Games\"\n\tdescription \"FBNeo v1.0.0.03 Arcade Games\"\n\tversion 1.0.0.03\n)\n\n\
game (\n\tname \"Street Fighter II': Champion Edition (World 920513)\"\n\treleaseyear \"1992\"\n\tpublisher \"Capcom\"\n\tset_fp1 AE78EF37\n\trom ( name sf2ce.zip size 3584791 crc 60FF7935 md5 aa8ff96df0efef0048162d279343f37e sha1 5cc0d010df0557bba181d74eccdbc82968b6faec )\n)\n\n\
game (\n\tname \"Metal Slug - Super Vehicle-001\"\n\treleaseyear \"1996\"\n\tpublisher \"Nazca\"\n\trom ( name mslug.zip size 7417340 crc 1A2B3C4D )\n)\n\n\
game (\n\tname \"The King of Fighters '98 - The Slugfest / King of Fighters '98 - Dream Match Never Ends (NGM-2420)\"\n\treleaseyear \"1998\"\n\tpublisher \"SNK\"\n\trom ( name kof98.zip size 1 crc 00000001 )\n)\n\n\
game (\n\tname \"Neo Geo\"\n\treleaseyear \"1990\"\n\tpublisher \"SNK\"\n\trom ( name neogeo.zip size 1950045 crc 3A1B0586 )\n)\n\n\
game (\n\tname \"PGM (Polygame Master) System BIOS\"\n\treleaseyear \"1997\"\n\tpublisher \"IGS\"\n\trom ( name pgm.zip size 2190114 crc FEFB84F1 )\n)\n\n\
game (\n\tname \"Super Kaneko Nova System BIOS\"\n\trom ( name sknsbios.zip size 1 crc 00000002 )\n)\n\n\
game (\n\tname \"Street Fighter III: New Generation (Asia 970204, NO CD, BIOS set 1)\"\n\trom ( name sfiiina.zip size 1 crc 00000003 )\n)\n\n\
game (\n\tname \"Tetris the Absolute - The Grand Master 2 Plus\"\n\trom ( name tgm2p.zip size 1 crc 00000004 )\n)\n";

#[test]
fn the_fbneo_list_names_each_set_and_leaves_the_bios_out() {
    let t = parse_dat(FBNEO_DAT);
    assert_eq!(t.get("sf2ce").map(String::as_str), Some("Street Fighter II': Champion Edition (World 920513)"));
    assert_eq!(t.get("mslug").map(String::as_str), Some("Metal Slug - Super Vehicle-001"));
    assert!(t.contains_key("kof98"));
    assert!(!t.contains_key("neogeo") && !t.contains_key("pgm") && !t.contains_key("sknsbios"), "a BIOS is no game: {t:?}");
    assert!(t.contains_key("sfiiina"), "a game whose title names its BIOS set is a game");
    assert_eq!(t.len(), 5);
}

#[test]
fn only_a_zip_named_like_a_set_is_a_set() {
    assert_eq!(set_of(Path::new("/r/fbneo/sf2ce.zip")).as_deref(), Some("sf2ce"));
    assert_eq!(set_of(Path::new("/r/fbneo/88games.7z")).as_deref(), Some("88games"));
    for not in ["Street Fighter II (World).zip", "SF2CE.zip", "sf2ce.chd", "sf2ce", "a_very_long_name_that_no_set_has.zip"] {
        assert_eq!(set_of(&Path::new("/r/fbneo").join(not)), None, "{not}");
    }
    let t = parse_dat(FBNEO_DAT);
    assert!(worth_asking("fbneo", Path::new("/r/fbneo/sf2ce.zip"), Some(&t)));
    assert!(worth_asking("fbneo", Path::new("/r/fbneo/sf2ce.zip"), None), "before the list's first download a set's name is asked");
    assert!(!worth_asking("fbneo", Path::new("/r/fbneo/notaset.zip"), Some(&t)), "FBNeo's own list doesn't have it");
    assert!(worth_asking("mame", Path::new("/r/mame/blitz.zip"), Some(&t)), "a MAME set the FBNeo list lacks is still a set");
    assert!(!worth_asking("mame", Path::new("/r/mame/neogeo.zip"), None), "a BIOS");
    assert!(!worth_asking("arcade", Path::new("/r/arcade/Street Fighter II (World).zip"), None));
}

/// The libretro collections, as their listings are on GitHub (`:` and `/` are `_` in a file name).
struct Collections {
    asked: RefCell<Vec<(String, String)>>,
}

fn listing(playlist: &str) -> Vec<String> {
    let names: &[&str] = match playlist {
        "FBNeo - Arcade Games" => &[
            "Tetris the Absolute - The Grand Master 2",
            "Street Fighter II'_ Champion Edition (World 920513)",
            "Street Fighter II - The World Warrior (910522 World)",
            "Metal Slug - Super Vehicle-001",
            "The King of Fighters '98 - The Slugfest _ King of Fighters '98 - Dream Match Never Ends (NGM-2420)",
        ],
        "MAME" => &["Street Fighter II' - Champion Edition (street fighter 2' 920513 World)", "Street Fighter II'_ Champion Edition (World 920513)"],
        "SNK - Neo Geo" => &["Metal Slug - Super Vehicle-001", "Metal Slug 2 - Super Vehicle-001_II (NGM-2410) (NGH-2410)"],
        // As libretro-thumbnails/Atomiswave and Sega_-_Naomi name their boxes.
        "Atomiswave" => &["Dolphin Blue", "The King of Fighters Neowave", "Metal Slug 6"],
        "Sega - Naomi" => &["Marvel Vs. Capcom 2 New Age of Heroes (Export, Korea, Rev A)"],
        _ => &[],
    };
    names.iter().map(|s| s.to_string()).collect()
}

impl Remote for Collections {
    fn index(&self, playlist: &str, _: Kind) -> Vec<String> {
        listing(playlist)
    }
    fn available(&self, _: &str, _: Kind, _: &str, _: &Path) -> bool {
        true
    }
    fn download(&self, playlist: &str, kind: Kind, name: &str, dest: &Path) -> Got {
        if kind == Kind::Box {
            self.asked.borrow_mut().push((playlist.to_string(), name.to_string()));
        }
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(dest, b"png").unwrap();
        Got::Got
    }
}

#[test]
fn an_fbneo_rompack_gets_its_covers_under_the_sets_titles() {
    let d = TestDir::new("arcade-covers");
    let data = d.join("data");
    let mut games = Vec::new();
    for (sys, file) in [("fbneo", "sf2ce.zip"), ("fbneo", "mslug.zip"), ("arcade", "kof98.zip"), ("fbneo", "neogeo.zip"), ("mame", "sf2ce.zip"), ("neogeo", "mslug.zip"), ("cps1", "sf2ce.zip"), ("fbneo", "tgm2p.zip")] {
        let p = d.join("roms").join(sys).join(file);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"PK\x03\x04 a romset").unwrap();
        games.push((sys.to_string(), p));
    }
    // Before the list is on the card: nothing matches a set's name, and nothing wrong is taken.
    let server = Collections { asked: RefCell::new(Vec::new()) };
    let first = crate::covers::scrape_from(&server, &data, &games, false, |_, _, _| {}, || false);
    assert_eq!(first.found, 0);
    assert!(server.asked.borrow().is_empty(), "no picture for a set's short name alone: {:?}", server.asked.borrow());

    // The identify thread fetches the list (once): the games it names come off the `.missing` lists.
    let fetched = std::cell::Cell::new(0);
    let fetch = |dat: &str| {
        assert_eq!(dat, DAT);
        fetched.set(fetched.get() + 1);
        Some(FBNEO_DAT.to_string())
    };
    let run = crate::rom_id::run_until(&data, &games, &fetch, true, NEVER_STOP);
    assert!(!run.lists_missing);
    assert_eq!(fetched.get(), 1);
    crate::rom_id::run_until(&data, &games, &fetch, true, NEVER_STOP);
    assert_eq!(fetched.get(), 1, "fetched again only when old");
    assert!(run.names.is_empty(), "the checksum names are cartridges' only (the shelf reads the arcade list itself, `library::load_with`): {:?}", run.names);

    let second = crate::covers::scrape_from(&server, &data, &games, false, |_, _, _| {}, || false);
    let asked = server.asked.borrow().clone();
    assert_eq!(
        asked,
        [
            ("FBNeo - Arcade Games".to_string(), "Street Fighter II'_ Champion Edition (World 920513)".to_string()),
            ("FBNeo - Arcade Games".to_string(), "Metal Slug - Super Vehicle-001".to_string()),
            ("FBNeo - Arcade Games".to_string(), "The King of Fighters '98 - The Slugfest _ King of Fighters '98 - Dream Match Never Ends (NGM-2420)".to_string()),
            ("MAME".to_string(), "Street Fighter II'_ Champion Edition (World 920513)".to_string()),
            ("SNK - Neo Geo".to_string(), "Metal Slug - Super Vehicle-001".to_string()),
            ("FBNeo - Arcade Games".to_string(), "Street Fighter II'_ Champion Edition (World 920513)".to_string()),
        ]
    );
    assert_eq!(second.found, 6);
    // No cover for the BIOS, and none for "Grand Master 2 Plus" from the game without "Plus": a wrong box is worse than none.
    for (sys, rom) in &games {
        let has = crate::covers::cover_path(&data, sys, rom).exists();
        assert_eq!(has, !rom.ends_with("neogeo.zip") && !rom.ends_with("tgm2p.zip"), "{sys}/{}", rom.display());
    }
}

#[test]
fn offline_the_list_is_missing_and_asked_for_again_next_time() {
    let d = TestDir::new("arcade-offline");
    let data = d.join("data");
    let p = d.join("roms/fbneo/sf2ce.zip");
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, b"PK").unwrap();
    let games = [("fbneo".to_string(), p)];
    assert!(crate::rom_id::run_until(&data, &games, &|_| None, true, NEVER_STOP).lists_missing);
    assert!(!crate::rom_id::run_until(&data, &games, &|_| Some(FBNEO_DAT.into()), true, NEVER_STOP).lists_missing);
    // A library without arcade games never asks for it.
    let gba = [("gba".to_string(), d.join("roms/gba/x.gba"))];
    let d2 = TestDir::new("arcade-none");
    run_until(&d2, &gba, &|_| panic!("no arcade games, no list"), || false);
}

/// A game starting while the list comes in: it is not kept, so the next run fetches it again and takes the games off the
/// `.missing` lists then (a cancelled `.missing` read left covers marked missing for good).
#[test]
fn a_stop_while_the_list_comes_in_keeps_nothing_and_the_next_run_does_it_all() {
    let d = TestDir::new("arcade-stop");
    let data = d.join("data");
    let p = d.join("roms/fbneo/sf2ce.zip");
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, b"PK").unwrap();
    std::fs::create_dir_all(data.join("covers/fbneo")).unwrap();
    std::fs::write(data.join("covers/fbneo/.missing"), "sf2ce\n").unwrap();
    let games = [("fbneo".to_string(), p)];
    let stopping = std::cell::Cell::new(false);
    let fetch = |_: &str| {
        stopping.set(true);
        Some(FBNEO_DAT.to_string())
    };
    let r = run_until(&data, &games, &fetch, || stopping.get());
    assert!(r.stopped);
    assert!(load_table(&data).is_none(), "not kept");
    let r = crate::rom_id::run_until(&data, &games, &|_| Some(FBNEO_DAT.to_string()), true, NEVER_STOP);
    assert!(!r.stopped && !r.lists_missing);
    assert!(load_table(&data).is_some());
    assert_eq!(std::fs::read_to_string(data.join("covers/fbneo/.missing")).unwrap(), "", "off the list");
}

/// RG35XX Plus check 02.12.2026: the covers came, but the shelf, the spines and the card still said "sf2ce", "kof98" and
/// "Mslug". The shelf shows the list's title as people say it: without the region and date, the first of two names.
#[test]
fn an_arcade_set_shows_its_title_as_people_say_it() {
    let t = parse_dat(FBNEO_DAT);
    let shown = |set: &str| shelf_title(&t[set]);
    assert_eq!(shown("sf2ce").as_deref(), Some("Street Fighter II': Champion Edition"));
    assert_eq!(shown("mslug").as_deref(), Some("Metal Slug - Super Vehicle-001"));
    assert_eq!(shown("kof98").as_deref(), Some("The King of Fighters '98 - The Slugfest"), "the first of the two names");
    assert_eq!(shown("sfiiina").as_deref(), Some("Street Fighter III: New Generation"));
    assert_eq!(shelf_title("1942 (Revision B)").as_deref(), Some("1942"), "a year-like title stays");
    assert_eq!(shelf_title("Legend of Kage, The (World)").as_deref(), Some("The Legend of Kage"));
}

/// Two sets of one folder that would show the same title (a game and its regional clone) keep the list's whole title,
/// which tells them apart; the same title in two folders is no twin.
#[test]
fn sets_that_would_show_the_same_title_keep_their_region() {
    let known: Names = [
        ("/r/fbneo/sf2ce.zip", "Street Fighter II': Champion Edition (World 920513)"),
        ("/r/fbneo/sf2ceua.zip", "Street Fighter II': Champion Edition (USA 920313)"),
        ("/r/fbneo/mslug.zip", "Metal Slug - Super Vehicle-001"),
        ("/r/mame/sf2ce.zip", "Street Fighter II': Champion Edition (World 920513)"),
    ]
    .into_iter()
    .map(|(p, n)| (PathBuf::from(p), n.to_string()))
    .collect();
    let shown = shelf_titles(&known);
    let at = |p: &str| shown[Path::new(p)].as_str();
    assert_eq!(at("/r/fbneo/sf2ce.zip"), "Street Fighter II': Champion Edition (World 920513)");
    assert_eq!(at("/r/fbneo/sf2ceua.zip"), "Street Fighter II': Champion Edition (USA 920313)");
    assert_eq!(at("/r/fbneo/mslug.zip"), "Metal Slug - Super Vehicle-001");
    assert_eq!(at("/r/mame/sf2ce.zip"), "Street Fighter II': Champion Edition", "alone in its folder");
}

/// The list's first download names the arcade shelves anew (`App::identify_event` rescans); the same list again, or a
/// run that didn't fetch it, doesn't.
#[test]
fn a_new_list_renames_the_shelf_once() {
    let d = TestDir::new("arcade-new-titles");
    let data = d.join("data");
    let p = d.join("roms/fbneo/sf2ce.zip");
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, b"PK").unwrap();
    let games = [("fbneo".to_string(), p)];
    assert!(!crate::rom_id::run_until(&data, &games, &|_| None, true, NEVER_STOP).arcade_titles_new, "offline: nothing new");
    assert!(crate::rom_id::run_until(&data, &games, &|_| Some(FBNEO_DAT.into()), true, NEVER_STOP).arcade_titles_new);
    assert!(!crate::rom_id::run_until(&data, &games, &|_| panic!("not due again"), true, NEVER_STOP).arcade_titles_new);
}

/// libretro-database's `dat/Atomiswave.dat` as it writes its games: the set in an `id` line, the chips in `rom` lines.
pub(crate) const ATOMISWAVE_DAT: &str = "clrmamepro (\n\tname \"Atomiswave\"\n\tdescription \"Atomiswave\"\n\tversion \"2023.4.3\"\n\tauthor \"libretro\"\n)\n\n\
game (\n\tid \"dolphin\"\n\tname \"Dolphin Blue\"\n\tdescription \"Dolphin Blue\"\n\tyear \"2003\"\n\tmanufacturer \"Sammy\"\n\trom ( name ax0401p01.ic18 size 8388608 crc 195D6328 )\n)\n\n\
game (\n\tid \"kofnw\"\n\tname \"The King of Fighters Neowave\"\n\tdescription \"The King of Fighters Neowave\"\n\trom ( name ax2201en_p01.ic18 size 8388608 crc 1 )\n)\n\n\
game (\n\tid \"mslug6\"\n\tname \"Metal Slug 6\"\n\trom ( name ax3001p01.fmem1 size 8388608 crc 2 )\n)\n\n\
game (\n\tid \"awbios\"\n\tname \"Atomiswave BIOS\"\n\trom ( name bios0.ic23 size 131072 crc 3 )\n)\n";

#[test]
fn the_atomiswave_list_names_each_set_by_its_id_and_leaves_the_bios_out() {
    let t = parse_dat(ATOMISWAVE_DAT);
    assert_eq!(t.get("dolphin").map(String::as_str), Some("Dolphin Blue"));
    assert_eq!(t.get("kofnw").map(String::as_str), Some("The King of Fighters Neowave"));
    assert!(!t.contains_key("awbios"), "the board's BIOS is no game: {t:?}");
    assert_eq!(t.len(), 3, "the chips' names are no sets: {t:?}");
}

#[test]
fn every_flycast_and_supermodel_board_is_asked_by_set_and_its_bios_never() {
    for sys in ["atomiswave", "naomi", "naomi2", "model3"] {
        assert!(is_arcade(sys), "{sys}");
        assert!(crate::screenscraper::system_id(sys).is_some() || sys == "naomi2", "{sys}");
    }
    for (sys, bios) in [("atomiswave", "awbios.zip"), ("naomi", "naomi.zip"), ("naomi", "naomi2.zip"), ("naomi2", "naomi2.zip"), ("naomi", "hod2bios.zip"), ("naomi", "f355bios.zip"), ("naomi", "airlbios.zip")] {
        assert!(!worth_asking(sys, &Path::new("/r").join(sys).join(bios), None), "{sys}/{bios} is a BIOS");
    }
    assert!(worth_asking("naomi", Path::new("/r/naomi/mvsc2.zip"), None));
    assert!(worth_asking("model3", Path::new("/r/model3/scud.zip"), None));
    // NAOMI's GD-ROM games (a .dat/.lst with a CHD) have no set's zip: nothing is guessed for them.
    assert!(!worth_asking("naomi", Path::new("/r/naomi/ikaruga.lst"), None));
}

/// A player's Atomiswave folder got no cover at all. The folder had no playlist, the board no list of
/// its sets, and the set's short name ("dolphin") matches no box. Removing the board from `covers::playlist` or from
/// `BOARDS` makes this fail.
#[test]
fn an_atomiswave_set_gets_its_box_under_its_title_and_keeps_its_folder() {
    let d = TestDir::new("atomiswave-covers");
    let data = d.join("data");
    let mut games = Vec::new();
    for (sys, file) in [("atomiswave", "dolphin.zip"), ("atomiswave", "kofnw.zip"), ("atomiswave", "awbios.zip"), ("naomi", "naomi.zip")] {
        let p = d.join("roms").join(sys).join(file);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"PK\x03\x04 a romset").unwrap();
        games.push((sys.to_string(), p));
    }
    let server = Collections { asked: RefCell::new(Vec::new()) };
    let first = crate::covers::scrape_from(&server, &data, &games, false, |_, _, _| {}, || false);
    assert_eq!(first.found, 0, "a set's short name alone finds nothing");
    assert!(server.asked.borrow().is_empty(), "{:?}", server.asked.borrow());

    let fetched = RefCell::new(Vec::new());
    let fetch = |dat: &str| {
        fetched.borrow_mut().push(dat.to_string());
        (dat == "Atomiswave").then(|| ATOMISWAVE_DAT.to_string())
    };
    let run = crate::rom_id::run_until(&data, &games, &fetch, true, NEVER_STOP);
    assert!(!run.lists_missing);
    assert_eq!(*fetched.borrow(), ["Atomiswave"], "only the board on the card, NAOMI has no list");
    assert_eq!(list_url("Atomiswave").as_deref(), Some("https://raw.githubusercontent.com/libretro/libretro-database/master/dat/Atomiswave.dat"));
    assert_eq!(dat_url(), "https://raw.githubusercontent.com/libretro/libretro-database/master/metadat/fbneo-split/FBNeo%20-%20Arcade%20Games.dat");

    let second = crate::covers::scrape_from(&server, &data, &games, false, |_, _, _| {}, || false);
    assert_eq!(
        *server.asked.borrow(),
        [("Atomiswave".to_string(), "Dolphin Blue".to_string()), ("Atomiswave".to_string(), "The King of Fighters Neowave".to_string())]
    );
    assert_eq!(second.found, 2);
    // Cached under the card's own folder id, as the saves are.
    assert!(data.join("covers/atomiswave/dolphin.png").exists() && data.join("covers/atomiswave/kofnw.png").exists());
    assert!(!data.join("covers/atomiswave/awbios.png").exists() && !data.join("covers/naomi/naomi.png").exists(), "no box for a BIOS");
    // The shelf shows the title too.
    let names = shelf_titles(&known(&data, &games));
    assert_eq!(names.get(&games[0].1).map(String::as_str), Some("Dolphin Blue"));
}
