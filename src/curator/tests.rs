//! Echoes quality on a realistic library (the real gamedb and curatordb, file names as No-Intro and Redump write
//! them), Lens and smart shelves, Versions and remakes, and the speed targets of docs/CURATOR.md.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::*;
use crate::gamedb::GameDb;
use crate::library_meta::{GameMeta, Status, Sticker};

/// (system, file names): a library like a player's, with games owned on several systems (Chrono Trigger on SNES,
/// PS1 and DS; Final Fantasy VI on SNES as a fan translation and on GBA; Burnout Dominator on PS2 and PSP; Link's
/// Awakening on GB and GBC), a remake (Ocarina of Time and its 3DS remake) and a PortMaster port without data.
pub(crate) const LIBRARY: &[(&str, &[&str])] = &[
    ("3ds", &["Legend of Zelda, The - Ocarina of Time 3D (USA) (En,Fr,Es).3ds"]),
    ("gamecube", &["Animal Crossing (USA).rvz", "Mario Kart - Double Dash!! (USA).rvz", "F-Zero GX (USA).rvz", "Super Smash Bros. Melee (USA) (En,Ja) (Rev 2).rvz", "Burnout 2 - Point of Impact (USA).rvz"]),
    ("gb", &["Tetris (World) (Rev 1).gb", "Legend of Zelda, The - Link's Awakening (USA, Europe) (Rev 2).gb", "Kirby's Dream Land (USA, Europe).gb"]),
    ("gbc", &["Legend of Zelda, The - Link's Awakening DX (USA, Europe) (Rev 2) (SGB Enhanced) (GB Compatible).gbc", "Pokemon - Crystal Version (USA, Europe) (Rev 1).gbc"]),
    (
        "gba",
        &[
            "Advance Wars (USA) (Rev 1).gba",
            "Astro Boy - Omega Factor (USA).gba",
            "Castlevania - Aria of Sorrow (USA).gba",
            "F-Zero - Maximum Velocity (USA, Europe).gba",
            "Final Fantasy VI Advance (USA).gba",
            "Golden Sun (USA, Europe).gba",
            "Gunstar Super Heroes (USA).gba",
            "Kirby - Nightmare in Dream Land (USA).gba",
            "Legend of Zelda, The - The Minish Cap (USA).gba",
            "Mario & Luigi - Superstar Saga (USA).gba",
            "Mario Kart - Super Circuit (USA).gba",
            "Mega Man Zero (USA).gba",
            "Metroid - Zero Mission (USA).gba",
            "Metroid Fusion (USA).gba",
            "Mother 3 (Japan) [T-En by Chewy v1.3].gba",
            "Pokemon - Emerald Version (USA, Europe).gba",
            "WarioWare, Inc. - Mega Microgame$! (USA).gba",
        ],
    ),
    ("megadrive", &["Sonic The Hedgehog 2 (World) (Rev A).md", "Streets of Rage 2 (USA).md", "Phantasy Star IV (USA).md", "Gunstar Heroes (USA).md"]),
    ("n64", &["Legend of Zelda, The - Ocarina of Time (USA) (Rev 2).z64", "Mario Kart 64 (USA).z64", "F-Zero X (USA).z64", "Super Mario 64 (USA).z64", "GoldenEye 007 (USA).z64"]),
    ("nds", &["Chrono Trigger (USA) (En,Fr).nds", "Mario Kart DS (USA, Australia) (En,Fr,De,Es,It).nds", "New Super Mario Bros. (USA, Australia).nds", "Advance Wars - Dual Strike (USA, Australia).nds"]),
    ("ports", &["Celeste Classic.sh"]),
    (
        "ps2",
        &[
            "Burnout (USA).iso",
            "Burnout 2 - Point of Impact (USA).iso",
            "Burnout 3 - Takedown (USA).iso",
            "Burnout Dominator (USA).iso",
            "Burnout Revenge (USA).iso",
            "Gran Turismo 4 (USA).iso",
            "Katamari Damacy (USA).iso",
            "Need for Speed - Hot Pursuit 2 (USA).iso",
            "OutRun 2006 - Coast 2 Coast (USA).iso",
            "Shadow of the Colossus (USA).iso",
        ],
    ),
    ("psp", &["Burnout Legends (USA).iso", "Burnout Dominator (USA).iso", "Ridge Racer (USA).iso", "Lumines (USA).iso"]),
    ("psx", &["Castlevania - Symphony of the Night (USA).chd", "Chrono Cross (USA).m3u", "Chrono Trigger (Japan).chd", "Crash Team Racing (USA).chd", "R4 - Ridge Racer Type 4 (USA).chd", "Wipeout 2097 (Europe).chd"]),
    (
        "snes",
        &[
            "Chrono Trigger (USA).sfc",
            "Donkey Kong Country (USA) (Rev 2).sfc",
            "EarthBound (USA).sfc",
            "F-Zero (USA).sfc",
            "Final Fantasy VI (Japan) [T-En by RPGe v1.1].sfc",
            "Legend of Zelda, The - A Link to the Past (USA).sfc",
            "Secret of Mana (USA).sfc",
            "Street Fighter II - The World Warrior (USA).sfc",
            "Super Bomberman (USA).sfc",
            "Super Mario All-Stars (USA).sfc",
            "Super Mario Kart (USA).sfc",
            "Super Mario World (USA).sfc",
            "Super Metroid (Japan, USA) (En,Ja).sfc",
        ],
    ),
];

pub(crate) fn systems() -> Vec<SystemName> {
    [
        ("3ds", "Nintendo 3DS", "3DS"),
        ("gamecube", "GameCube", "GameCube"),
        ("gb", "Game Boy", "Game Boy"),
        ("gbc", "Game Boy Color", "Game Boy Color"),
        ("gba", "Game Boy Advance", "GBA"),
        ("megadrive", "Mega Drive", "Mega Drive"),
        ("n64", "Nintendo 64", "N64"),
        ("nds", "Nintendo DS", "DS"),
        ("ports", "Ports", "Ports"),
        ("ps2", "PlayStation 2", "PS2"),
        ("psp", "PlayStation Portable", "PSP"),
        ("psx", "PlayStation", "PS1"),
        ("snes", "Super Nintendo", "SNES"),
    ]
        .iter()
        .map(|(id, name, short)| SystemName { id: id.to_string(), name: name.to_string(), short: short.to_string() })
        .collect()
}

pub(crate) fn library() -> Vec<LibraryGame> {
    let mut out = Vec::new();
    for (s, (system, files)) in LIBRARY.iter().enumerate() {
        for (g, file) in files.iter().enumerate() {
            let stem = Path::new(file).file_stem().unwrap().to_str().unwrap();
            out.push(LibraryGame {
                at: (s, g),
                system: system.to_string(),
                path: PathBuf::from(format!("/storage/roms/{system}/{file}")),
                name: crate::library::display_name(stem),
                choice: None,
                identified: None,
            });
        }
    }
    out
}

fn catalog(feel: &dyn FeelSource) -> Arc<Catalog> {
    let mut db = GameDb::embedded();
    Arc::new(build_catalog(&library(), systems(), &mut db, feel))
}

fn path(system: &str, file: &str) -> PathBuf {
    PathBuf::from(format!("/storage/roms/{system}/{file}"))
}

/// The player: finished Burnout 3, played Gran Turismo 4 a lot, dropped Pokémon, starred Chrono Trigger (SNES).
fn player() -> Player {
    let mut meta = std::collections::BTreeMap::new();
    let mut set = |p: PathBuf, status: Status, secs: u64, stickers: Vec<u32>| {
        meta.insert(p.to_string_lossy().into_owned(), GameMeta { status, status_set: true, secs, sessions: 3, stickers, ..Default::default() });
    };
    set(path("ps2", "Burnout 3 - Takedown (USA).iso"), Status::Completed, 14 * 3600, vec![1]);
    set(path("ps2", "Gran Turismo 4 (USA).iso"), Status::Playing, 30 * 3600, vec![]);
    set(path("gba", "Pokemon - Emerald Version (USA, Europe).gba"), Status::Dropped, 2 * 3600, vec![]);
    // A sticker alone is no session: this game is the fixture's untouched game.
    meta.insert(path("snes", "Super Mario Kart (USA).sfc").to_string_lossy().into_owned(),
        GameMeta { stickers: vec![1], ..Default::default() });
    let mut recents = HashMap::new();
    recents.insert(path("ps2", "Gran Turismo 4 (USA).iso"), (1_700_000_000, 30 * 3600));
    recents.insert(path("nds", "Chrono Trigger (USA) (En,Fr).nds"), (1_000_000_000, 3 * 3600));
    Player {
        meta,
        stickers: vec![Sticker { id: 1, name: "Couch co-op".into(), pinned: true }],
        preferred: Default::default(),
        favorites: HashSet::from([path("snes", "Chrono Trigger (USA).sfc")]),
        recents,
        played: Default::default(),
        now: 1_700_100_000,
    }
}

fn index(feel: &dyn FeelSource) -> Index {
    let cat = catalog(feel);
    let user = user_state(&cat, &player());
    Index::build(cat, user)
}

fn find(ix: &Index, name: &str, system: &str) -> usize {
    ix.catalog.games.iter().position(|g| g.name == name && g.system == system).unwrap_or_else(|| panic!("{name} ({system}) not in the library"))
}

fn names(ix: &Index, echoes: &[echoes::Echo]) -> Vec<String> {
    echoes.iter().map(|e| ix.game(e.game).name.clone()).collect()
}

/// Prints a seed's Echoes with their reasons and the time they took (`cargo test --release -- --nocapture`).
fn show(ix: &Index, seed: usize) -> Vec<echoes::Echo> {
    let t = Instant::now();
    let e = ix.echoes(seed, echoes::FULL_LIST);
    let took = t.elapsed();
    println!("Echoes of {} ({}), {:?}:", ix.game(seed).name, ix.game(seed).system, took);
    for x in &e {
        println!("  {:5.2}  {:<34} {:<5} {}", x.score, ix.game(x.game).name, ix.catalog.system_short(&ix.game(x.game).system), x.reason);
    }
    e
}

#[test]
fn every_test_game_is_found_in_gamedb_but_the_port() {
    let cat = catalog(&NoFeel);
    let missing: Vec<&str> = cat.games.iter().filter(|g| g.qid.is_none()).map(|g| g.name.as_str()).collect();
    assert_eq!(missing, ["Celeste Classic"], "no gamedb entry");
}

/// The seeds of the report, with the shipped tags.
#[test]
fn echoes_with_the_shipped_tags() {
    let ix = index(&CuratorDbFeel);
    for (name, system) in [
        ("Burnout Revenge", "ps2"),
        ("Chrono Trigger", "snes"),
        ("F-Zero - Maximum Velocity", "gba"),
        ("Super Mario All-Stars", "snes"),
        ("Mario Kart - Double Dash!!", "gamecube"),
        ("Celeste Classic", "ports"),
    ] {
        show(&ix, find(&ix, name, system));
    }
}

#[test]
fn echoes_of_burnout_revenge_are_its_series_then_arcade_racers_before_a_sim() {
    let ix = index(&CuratorDbFeel);
    let e = ix.echoes(find(&ix, "Burnout Revenge", "ps2"), echoes::FULL_LIST);
    let n = names(&ix, &e);
    assert!(n[0].starts_with("Burnout"), "a game of the series first: {n:?}");
    assert_eq!(n.iter().filter(|x| x.starts_with("Burnout")).count(), 3, "at most three of one series: {n:?}");
    let pos = |x: &str| n.iter().position(|y| y == x).unwrap_or(99);
    assert!(pos("Need for Speed - Hot Pursuit 2") < pos("Gran Turismo 4"), "an arcade racer before a simulation: {n:?}");
    assert!(!n.iter().any(|x| x.starts_with("Pokemon")), "a dropped game is never an Echo");
    assert!(!n.contains(&"Burnout Revenge".to_string()), "not the seed itself");
    assert!(e.iter().all(|x| !x.reason.is_empty() && x.reason.chars().count() < 70), "short reasons: {e:?}");
}

#[test]
fn echoes_of_chrono_trigger_are_story_rpgs_and_never_its_own_versions() {
    let ix = index(&CuratorDbFeel);
    let e = ix.echoes(find(&ix, "Chrono Trigger", "snes"), echoes::FULL_LIST);
    let n = names(&ix, &e);
    assert!(!n.iter().any(|x| x == "Chrono Trigger"), "the DS and PS1 versions are Versions, not Echoes: {n:?}");
    assert!(n[..3].contains(&"Chrono Cross".to_string()), "{n:?}");
    assert!(n[..5].iter().any(|x| x.starts_with("Final Fantasy VI")), "{n:?}");
    let racers = ["Burnout", "Gran Turismo", "Need for Speed", "Mario Kart", "F-Zero", "R4"];
    let first_racer = n.iter().position(|x| racers.iter().any(|r| x.contains(r))).unwrap_or(99);
    assert!(first_racer >= 8, "role-playing games before racers: {n:?}");
    assert_eq!(n.iter().filter(|x| x.starts_with("Final Fantasy VI")).count(), 1, "owned twice, listed once: {n:?}");
}

#[test]
fn a_game_without_data_has_no_echoes_and_no_trouble() {
    let ix = index(&CuratorDbFeel);
    let celeste = find(&ix, "Celeste Classic", "ports");
    assert!(ix.echoes(celeste, echoes::FULL_LIST).is_empty());
    assert!(!ix.has_versions(celeste) && ix.remakes(celeste).is_empty());
}

#[test]
fn reasons_use_the_vocabulary_s_words() {
    // The fixture keeps this one still when curatordb is rebuilt.
    let ix = index(&fixture::Fixture);
    let e = show(&ix, find(&ix, "Burnout Revenge", "ps2"));
    let b3 = e.iter().find(|x| ix.game(x.game).name == "Burnout 3 - Takedown").expect("Burnout 3 is an Echo");
    assert_eq!(b3.reason, "Same series · crash takedowns", "{b3:?}");
    let nfs = e.iter().find(|x| ix.game(x.game).name == "Need for Speed - Hot Pursuit 2").expect("NFS is an Echo");
    assert!(nfs.reason.contains("arcade racing") || nfs.reason.contains("Arcade racing"), "{nfs:?}");
}

#[test]
fn without_feel_tags_echoes_still_work_from_wikidata_and_the_genre_map() {
    let ix = index(&NoFeel);
    let e = show(&ix, find(&ix, "Burnout Revenge", "ps2"));
    let n = names(&ix, &e);
    assert!(n[..3].iter().all(|x| x.starts_with("Burnout")), "series and developer carry it: {n:?}");
    assert!(e.iter().take(3).all(|x| x.reason.starts_with("Same series")), "{e:?}");
    let e = show(&ix, find(&ix, "Chrono Trigger", "snes"));
    assert!(names(&ix, &e)[..2].contains(&"Chrono Cross".to_string()));
}

#[test]
fn taste_shows_up_as_like_a_game_you_finished() {
    let ix = index(&NoFeel);
    let e = show(&ix, find(&ix, "Burnout Revenge", "ps2"));
    assert!(e.iter().any(|x| x.reason.contains("ike Burnout 3 - Takedown, which you finished")), "{e:?}");
    let racer = find(&ix, "F-Zero", "snes");
    let rpg = find(&ix, "Golden Sun", "gba");
    assert!(ix.affinity(racer) > ix.affinity(rpg), "{} vs {}", ix.affinity(racer), ix.affinity(rpg));
}

#[test]
fn versions_group_by_work_and_the_preferred_one_is_shown_once() {
    let ix = index(&NoFeel);
    let snes = find(&ix, "Chrono Trigger", "snes");
    let ds = find(&ix, "Chrono Trigger", "nds");
    let ps1 = find(&ix, "Chrono Trigger", "psx");
    let mut v: Vec<usize> = ix.versions(snes).iter().map(|&x| x as usize).collect();
    v.sort();
    let mut want = vec![snes, ds, ps1];
    want.sort();
    assert_eq!(v, want, "one work on three systems");
    assert!(ix.has_versions(ds));
    assert!(!ix.has_versions(find(&ix, "Golden Sun", "gba")));
    assert_eq!(ix.preferred(snes), ds, "played longest: the DS version");
    let mut p = player();
    p.preferred.insert(ix.game(snes).work.clone().unwrap(), ix.game(snes).path.to_string_lossy().into_owned());
    let cat = ix.catalog.clone();
    let ix = Index::build(cat.clone(), user_state(&cat, &p));
    assert_eq!(ix.preferred(ps1), snes);
    assert!(ix.preferred_is_chosen(ds));
    assert_eq!(ix.merge_versions(&[ps1, ds, snes]), vec![snes]);
    assert_eq!(ix.merge_versions(&[ds, ps1]), vec![ds], "a list without the preferred version keeps its first");
    let ff_snes = find(&ix, "Final Fantasy VI", "snes");
    let ff_gba = find(&ix, "Final Fantasy VI Advance", "gba");
    assert_eq!(ix.catalog.work_of[ff_snes], ix.catalog.work_of[ff_gba], "the Advance port is the same work");
    let la = find(&ix, "The Legend of Zelda - Link's Awakening", "gb");
    assert!(ix.has_versions(la), "Link's Awakening and its DX edition");
    assert_eq!(ix.game(ff_snes).rom.translation.as_ref().map(|t| t.language.as_str()), Some("en"));
    assert_eq!(ix.game(ds).rom.describe(), "USA · English, French");
}

#[test]
fn an_edition_filed_as_its_own_item_is_a_version_of_its_work() {
    // "Wrong game? Choose another" picked the DS edition item (Q507828): still Chrono Trigger's work.
    let mut games = library();
    let ds = games.iter_mut().find(|g| g.system == "nds" && g.name == "Chrono Trigger").unwrap();
    ds.choice = Some(crate::gamedb::Choice::Entry("Q507828".into()));
    let mut db = GameDb::embedded();
    let cat = Arc::new(build_catalog(&games, systems(), &mut db, &CuratorDbFeel));
    let ix = Index::build(cat.clone(), user_state(&cat, &player()));
    let ds = find(&ix, "Chrono Trigger", "nds");
    assert_eq!(ix.game(ds).qid.as_deref(), Some("Q507828"));
    assert_eq!(ix.game(ds).work.as_deref(), Some("Q761815"));
    assert!(ix.versions(find(&ix, "Chrono Trigger", "snes")).contains(&(ds as u32)));
    let vocab = crate::curatordb::vocabulary();
    let time_travel = &vocab.tag(vocab.id("time-travel").unwrap()).label;
    assert!(ix.catalog.vectors[ds].iter().any(|(id, _)| ix.catalog.term_labels[*id as usize] == time_travel.as_str()), "with the work's tags");
}

#[test]
fn a_remake_is_related_not_a_version() {
    let ix = index(&CuratorDbFeel);
    let n64 = find(&ix, "The Legend of Zelda - Ocarina of Time", "n64");
    let threeds = find(&ix, "The Legend of Zelda - Ocarina of Time 3D", "3ds");
    assert!(!ix.has_versions(n64), "a remake is its own work");
    assert_eq!(ix.remakes(n64), vec![threeds]);
    assert_eq!(ix.remakes(threeds), vec![n64], "found from the other side too");
    assert!(ix.remakes(find(&ix, "Golden Sun", "gba")).is_empty());
    assert!(!ix.echoes(n64, echoes::FULL_LIST).iter().any(|e| e.game == threeds), "nor an Echo: it is on the Versions page");
}

#[test]
fn lens_and_with_or_and_live_counts() {
    let ix = index(&CuratorDbFeel);
    let mut lens = Lens::default();
    assert_eq!(ix.matches(&lens).count() as usize, ix.len(), "nothing picked: everything");
    lens.toggle(Facet::Family, "racing");
    let racing = ix.matches(&lens).count();
    assert!(racing >= 20, "the racers of the library: {racing}");
    lens.toggle(Facet::System, "ps2");
    let ps2 = ix.matches(&lens).count();
    assert_eq!(ps2, 8, "Burnout ×5, Gran Turismo 4, Need for Speed, OutRun");
    lens.toggle(Facet::System, "snes");
    assert_eq!(ix.matches(&lens).count(), ps2 + 2, "PS2 or SNES racers (F-Zero, Super Mario Kart)");
    let counts = ix.counts(&lens, Facet::System, false);
    let fv = ix.facet(Facet::System);
    let count = |key: &str| counts[fv.position(key).unwrap()];
    assert_eq!((count("ps2"), count("snes"), count("gb")), (ps2, 2, 0));
    lens.toggle(Facet::Status, "completed");
    assert_eq!(ix.matches(&lens).count(), 1, "Burnout 3");
    lens.clear(Facet::Status);
    lens.toggle(Facet::Stickers, "1");
    let list = ix.list(&ix.matches(&lens), true);
    assert_eq!(list.iter().map(|&g| ix.game(g).name.as_str()).collect::<Vec<_>>(), ["Burnout 3 - Takedown", "Super Mario Kart"]);
    assert_eq!(ix.suggest_name(&lens), "PS2 or SNES · Racing · Couch co-op");
    lens.toggle(Facet::Stickers, "99");
    lens.forget(Facet::Stickers, "1");
    assert_eq!(ix.matches(&lens).count(), 0, "a sticker the index doesn't know matches nothing");
    let mut lang = Lens::default();
    lang.toggle(Facet::Language, "translation");
    assert_eq!(ix.matches(&lang).count(), 2, "Mother 3 and Final Fantasy VI");
    // The vocabulary's words on the facets.
    let shown = ix.shown_facets();
    for f in [Facet::Mechanics, Facet::Pace, Facet::Length, Facet::Session, Facet::Difficulty, Facet::Setting, Facet::Mood, Facet::Controls] {
        assert!(shown.contains(&f), "{f:?} has values");
    }
    assert_eq!(ix.facet(Facet::Players).find("couch-coop").map(|v| v.label.as_str()), Some("Co-op on one screen"));
    assert_eq!(ix.facet(Facet::Length).values[0].key, "length-short", "lengths in their order");
    assert!(!index(&NoFeel).shown_facets().contains(&Facet::Mood), "a facet without values takes no room");
    assert!(index(&NoFeel).shown_facets().contains(&Facet::Family), "the genre map gives families without tags");
}

/// The Lens examples of the report.
#[test]
fn lens_examples() {
    let ix = index(&CuratorDbFeel);
    let show = |picks: &[(Facet, &str)]| {
        let mut lens = Lens::default();
        for (f, k) in picks {
            lens.toggle(*f, k);
        }
        let list = ix.list(&ix.matches(&lens), true);
        let names: Vec<String> = list.iter().map(|&g| format!("{} ({})", ix.game(g).name, ix.catalog.system_short(&ix.game(g).system))).collect();
        println!("Lens \"{}\": {} games: {}", ix.suggest_name(&lens), ix.count(&ix.matches(&lens), true), names.join(", "));
        list.len()
    };
    // "GBA · action · short": short as in short sessions (no GBA game of the library is under 5 hours).
    assert_eq!(show(&[(Facet::System, "gba"), (Facet::Family, "action"), (Facet::Session, "session-pickup")]), 2, "Astro Boy, Mega Man Zero");
    assert_eq!(show(&[(Facet::System, "gba"), (Facet::Family, "action"), (Facet::Length, "length-short")]), 0);
    assert!(show(&[(Facet::Players, "couch-coop")]) >= 3, "co-op on one screen");
    assert!(show(&[(Facet::Players, "couch-versus"), (Facet::Family, "racing")]) >= 5);
    assert!(show(&[(Facet::Mood, "cosy")]) >= 1, "Animal Crossing");
}

/// The games of a small library that stay after `picks`, as "Name (system)", with a game's versions merged as the Lens shows them.
fn lens_over(files: &[(&str, &[&str])], picks: &[(Facet, &str)]) -> Vec<String> {
    let games: Vec<LibraryGame> = files.iter().enumerate().flat_map(|(s, (system, files))| files.iter().enumerate().map(move |(g, file)| LibraryGame {
        at: (s, g),
        system: system.to_string(),
        path: path(system, file),
        name: crate::library::display_name(Path::new(file).file_stem().unwrap().to_str().unwrap()),
        choice: None,
        identified: None,
    })).collect();
    let cat = Arc::new(build_catalog(&games, systems(), &mut GameDb::embedded(), &CuratorDbFeel));
    assert!(cat.games.iter().all(|g| g.qid.is_some()), "every file is known: {:?}", cat.games.iter().map(|g| (&g.name, &g.qid)).collect::<Vec<_>>());
    let user = user_state(&cat, &Player::default());
    let ix = Index::build(cat, user);
    let mut lens = Lens::default();
    for (facet, key) in picks {
        lens.toggle(*facet, key);
    }
    let mut names: Vec<String> = ix.list(&ix.matches(&lens), true).iter().map(|&g| format!("{} ({})", ix.game(g).name, ix.game(g).system)).collect();
    names.sort();
    names
}

/// Final Fight on the Super Nintendo is for one player, on the Mega-CD for two; both sequels are for two on the Super Nintendo.
#[test]
fn a_port_for_one_player_is_no_answer_to_who_is_playing() {
    let fights: &[(&str, &[&str])] = &[
        ("snes", &["Final Fight (USA).sfc", "Final Fight 2 (USA).sfc", "Final Fight 3 (USA).sfc"]),
        ("segacd", &["Final Fight CD (USA).chd"]),
    ];
    for two in ["couch-coop", "multi"] {
        let all = lens_over(fights, &[(Facet::Players, two)]);
        assert_eq!(all, ["Final Fight 2 (snes)", "Final Fight 3 (snes)", "Final Fight CD (segacd)"], "{two}: the version that has it");
        let snes = lens_over(fights, &[(Facet::Players, two), (Facet::System, "snes")]);
        assert_eq!(snes, ["Final Fight 2 (snes)", "Final Fight 3 (snes)"], "{two}: not the port, although its other version has it");
    }
    assert_eq!(lens_over(&fights[..1], &[(Facet::Players, "solo")]).len(), 3);
}

/// Two PlayStations and a cable are two or more, but not two on one screen.
#[test]
fn a_link_cable_is_not_one_screen() {
    let psx: &[(&str, &[&str])] = &[("psx", &["Final Doom (USA).chd", "Ridge Racer Revolution (USA).chd", "R4 - Ridge Racer Type 4 (USA).chd"])];
    assert_eq!(lens_over(psx, &[(Facet::Players, "multi")]), ["Final Doom (psx)", "R4 - Ridge Racer Type 4 (psx)", "Ridge Racer Revolution (psx)"]);
    assert_eq!(lens_over(psx, &[(Facet::Players, "link-play")]), ["Final Doom (psx)", "Ridge Racer Revolution (psx)"]);
    assert_eq!(lens_over(psx, &[(Facet::Players, "couch-versus")]), ["R4 - Ridge Racer Type 4 (psx)"]);
    assert!(lens_over(psx, &[(Facet::Players, "couch-coop")]).is_empty());
}

/// The Xbox: games for one screen have their tags, those for one player or for one console each don't.
#[test]
fn the_xbox_knows_who_plays_on_one_screen() {
    let xbox: &[(&str, &[&str])] = &[("xbox", &["Halo - Combat Evolved (USA).iso", "Counter-Strike (USA).iso", "Metal Wolf Chaos (Japan).iso", "ToeJam & Earl III - Mission to Earth (USA).iso"])];
    let (halo, toejam) = ("Halo - Combat Evolved (xbox)", "ToeJam & Earl III - Mission to Earth (xbox)");
    assert_eq!(lens_over(xbox, &[(Facet::Players, "couch-coop")]), [halo, toejam]);
    assert_eq!(lens_over(xbox, &[(Facet::Players, "couch-versus")]), [halo]);
    assert_eq!(lens_over(xbox, &[(Facet::Players, "party-4p")]), [halo]);
    assert_eq!(lens_over(xbox, &[(Facet::Players, "multi")]), ["Counter-Strike (xbox)", halo, toejam]);
}

/// Wikidata has one list of genres for all versions. The handheld's version of these is another game than the console's.
#[test]
fn a_version_s_correction_beats_the_genre_of_all_versions() {
    let files: &[(&str, &[&str])] = &[
        ("gba", &["SpongeBob SquarePants - Battle for Bikini Bottom (USA).gba", "Winx Club - Quest for the Codex (USA).gba", "Winx Club (USA).gba"]),
        ("gbc", &["Gex - Enter the Gecko (USA).gbc"]),
        ("nds", &["Winx Club - Quest for the Codex (USA).nds"]),
        ("ps2", &["SpongeBob SquarePants - Battle for Bikini Bottom (USA).iso"]),
        ("psx", &["Gex - Enter the Gecko (USA).chd"]),
    ];
    let (bob, gex) = ("SpongeBob SquarePants - Battle for Bikini Bottom", "Gex - Enter the Gecko");
    let on = |system: &str, facet: Facet, key: &str| lens_over(files, &[(facet, key), (Facet::System, system)]);
    for (handheld, console, name) in [("gba", "ps2", bob), ("gbc", "psx", gex)] {
        assert!(on(handheld, Facet::SubGenre, "3d-platformer").is_empty(), "{name} on the {handheld} is 2D");
        assert!(on(handheld, Facet::SubGenre, "2d-platformer").contains(&format!("{name} ({handheld})")));
        assert_eq!(on(console, Facet::SubGenre, "3d-platformer"), [format!("{name} ({console})")], "the same game, not corrected here");
    }
    assert_eq!(on("gba", Facet::Family, "platformer"), [format!("{bob} (gba)"), "Winx Club (gba)".into()], "Quest for the Codex is a shooter");
    assert!(on("nds", Facet::Family, "platformer").is_empty());
    assert_eq!(on("nds", Facet::Family, "shmup"), ["Winx Club - Quest for the Codex (nds)"]);
}

/// The three ways through the Lens the homepage shows, over real file names.
#[test]
fn the_ways_through_the_lens_the_homepage_shows() {
    let psx: &[(&str, &[&str])] = &[("psx", &[
        "Metal Gear Solid (USA) (Disc 1).chd", "Syphon Filter (USA).chd", "In Cold Blood (Europe).chd", "Hydro Thunder (USA).chd", "R4 - Ridge Racer Type 4 (USA).chd",
        "Ridge Racer Revolution (USA).chd", "San Francisco Rush - Extreme Racing (USA).chd", "V-Rally 2 (USA).chd", "Final Fantasy VII (USA).chd",
    ])];
    let sneaking = [(Facet::Story, "story-driven"), (Facet::Length, "length-medium"), (Facet::SubGenre, "stealth")];
    assert_eq!(lens_over(psx, &sneaking), ["In Cold Blood (psx)", "Metal Gear Solid (psx)", "Syphon Filter (psx)"]);
    let drifting = [(Facet::SubGenre, "arcade-racing"), (Facet::Mechanics, "drifting"), (Facet::Players, "couch-versus")];
    let racers = lens_over(psx, &drifting);
    assert_eq!(racers, ["Hydro Thunder (psx)", "R4 - Ridge Racer Type 4 (psx)", "San Francisco Rush - Extreme Racing (psx)", "V-Rally 2 (psx)"],
        "Ridge Racer Revolution needs two consoles and a cable");
    let gba: &[(&str, &[&str])] = &[("gba", &[
        "Kirby - Nightmare in Dream Land (USA).gba", "Popeye - Rush for Spinach (USA).gba", "Winx Club (USA).gba", "Winx Club - Quest for the Codex (USA).gba",
        "Metroid Fusion (USA).gba",
    ])];
    let cute = [(Facet::Session, "session-pickup"), (Facet::Difficulty, "difficulty-easy"), (Facet::Mood, "cute"), (Facet::SubGenre, "2d-platformer")];
    assert_eq!(lens_over(gba, &cute), ["Kirby - Nightmare in Dream Land (gba)", "Popeye - Rush for Spinach (gba)", "Winx Club (gba)"],
        "Quest for the Codex is a shooter");
}

#[test]
fn played_and_merged_lists() {
    let ix = index(&NoFeel);
    let fv = ix.facet(Facet::Played);
    let count = |k: &str| fv.find(k).map_or(0, |v| v.bits.count());
    assert_eq!(count("month"), 1, "Gran Turismo 4, a day ago");
    assert_eq!(count("long_ago"), 3, "Chrono Trigger DS (years ago), Burnout 3 and Pokémon (time, no date)");
    let mut lens = Lens::default();
    lens.toggle(Facet::Family, "rpg");
    lens.toggle(Facet::SubGenre, "jrpg");
    let bits = ix.matches(&lens);
    let (merged, files) = (ix.list(&bits, true).len(), ix.list(&bits, false).len());
    assert!(files >= merged + 3, "Chrono Trigger three times, Final Fantasy VI twice: {files} files, {merged} games");
    assert_eq!(ix.count(&bits, true) as usize, merged, "counted as listed");
}

/// A made-up library of `n` games over 20 systems, 40 genres, 300 series, with feel tags, for the speed tests.
fn big_catalog(n: usize) -> Arc<Catalog> {
    let genres = ["racing video game", "role-playing video game", "platform game", "puzzle video game", "fighting game", "shoot 'em up", "action game", "sports video game", "kart racing game", "Metroidvania"];
    let systems: Vec<SystemName> = (0..20).map(|s| SystemName { id: format!("sys{s}"), name: format!("System {s}"), short: format!("S{s}") }).collect();
    let features = (0..n)
        .map(|i| {
            let info = crate::gamedb::GameInfo {
                qid: format!("Q{}", i / 2 * 7 + i % 2 * (i % 5 == 0) as usize),
                label: format!("Game {i}"),
                year: Some(1985 + (i % 30) as u16),
                developers: vec![format!("Dev {}", i % 150)],
                genres: vec![genres[i % genres.len()].to_string(), genres[(i / 7) % genres.len()].to_string(), "science fiction video game".into()],
                series: if i % 3 == 0 { vec![format!("Series {}", i % 300)] } else { vec![] },
                modes: vec!["single-player video game".into()],
                ..Default::default()
            };
            let tags: Vec<features::FeelTag> = (0..8)
                .map(|k| {
                    let axis = [features::Axis::Mechanic, features::Axis::Pace, features::Axis::Length, features::Axis::Mood][k % 4];
                    features::FeelTag { axis, key: format!("tag{}", (i * 31 + k * 17) % 150), label: format!("tag {k}"), weight: (k % 3 + 1) as f32 }
                })
                .collect();
            let path = PathBuf::from(format!("/storage/roms/sys{}/Game {i} (USA).bin", i % 20));
            features_for(GameRef { at: (i % 20, i), system: &format!("sys{}", i % 20), path: &path, name: &format!("Game {i}") }, Some(&info), &tags)
        })
        .collect();
    Arc::new(Catalog::build(features, systems))
}

fn big_user(cat: &Catalog) -> UserState {
    UserState {
        games: (0..cat.len())
            .map(|i| UserGame {
                evidence: false,
                status: [Status::NotStarted, Status::Playing, Status::Completed, Status::Dropped, Status::NotStarted][i % 5],
                secs: (i % 13) as u64 * 1800,
                last_played: (i % 4 == 0).then_some(1_700_000_000 - i as u64 * 1000),
                starred: i % 17 == 0,
                stickers: if i % 11 == 0 { vec![1] } else { vec![] },
                rating: (i % 6) as u8,
            })
            .collect(),
        stickers: vec![index::StickerName { id: 1, name: "Before bed".into() }],
        now: 1_700_000_000,
        ..Default::default()
    }
}

/// CPU time the calling thread has used.
fn thread_cpu() -> Duration {
    Duration::from_secs_f64(crate::run_ahead::thread_cpu_ms() / 1000.0)
}

/// Release builds must meet the budgets of docs/CURATOR.md; debug builds only run the code.
fn budget(what: &str, took: Duration, max: Duration) {
    println!("{what}: {took:?} (budget {max:?})");
    if !cfg!(debug_assertions) {
        assert!(took <= max, "{what} took {took:?}, more than {max:?}");
    }
}

#[test]
fn speed_index_build_lens_keypress_and_echoes_for_5000_games() {
    // Everything below runs on this one thread: the budgets count its CPU time, which another test or a build on the
    // same machine can't stretch (catalog and index print the wall clock as well).
    // The best of three: CPU time still grows when another core shares the cache or the clock drops (one run in a
    // loaded gate took 221 ms for 200), which says nothing about the code; a slow build is slow in all three.
    let (mut built, mut indexed) = (Duration::MAX, Duration::MAX);
    let mut ix = None;
    for _ in 0..3 {
        let (t, c) = (Instant::now(), thread_cpu());
        let made = big_catalog(5000);
        built = built.min(thread_cpu() - c);
        println!("catalog, wall clock: {:?}", t.elapsed());
        let (t, c) = (Instant::now(), thread_cpu());
        let index = Index::build(made.clone(), big_user(&made));
        indexed = indexed.min(thread_cpu() - c);
        println!("index, wall clock: {:?}", t.elapsed());
        ix = Some(index);
    }
    let ix = ix.unwrap();
    // The catalog is built on a background thread (docs/CURATOR.md gives it no number): this bound only catches a
    // catalog that got several times slower, such as a pass that grew quadratic. It takes about 100 ms on the gate
    // machine, but with every hardware thread of its laptop CPU busy (a full `cargo test --release`, the clock down) all
    // three samples are slow together: 204 and 229 ms in gate runs; the 0.6.0 export failed this test once (alone: green).
    budget("catalog for 5,000 games (features already made)", built, Duration::from_millis(400));
    budget("index for 5,000 games", indexed, Duration::from_millis(50));
    assert_eq!(ix.len(), 5000);

    // A keypress in the Lens: toggle a value, then the result count, the counts of the facet on screen, and the
    // picks line of every facet on the left.
    let mut lens = Lens::default();
    lens.toggle(Facet::Family, "racing");
    lens.toggle(Facet::Status, "not_started");
    // The 90th percentile, not the single worst: with the whole suite running in parallel one sample in fifty can
    // lose its time slice to another test, which says nothing about the code (the worst stays printed).
    let mut took = Vec::new();
    for k in 0..50 {
        let t = thread_cpu();
        let facet = [Facet::System, Facet::Era, Facet::SubGenre, Facet::Mood][k % 4];
        let key = ix.facet(facet).values[k % ix.facet(facet).values.len()].key.clone();
        lens.toggle(facet, &key);
        let n = ix.matches(&lens).count();
        let counts = ix.counts(&lens, facet, true);
        let lines: Vec<String> = ix.shown_facets().into_iter().map(|f| ix.picks_line(&lens, f)).collect();
        // The order of both columns, as the press and the frame after it each ask for it.
        let rows: Vec<_> = (0..4)
            .map(|_| {
                let games = ix.matches(&lens);
                let others = ix.matches_without(&lens, facet, &games);
                (ix.lens_facets(&lens, &games), ix.lens_values(facet, &Marks::of(&lens, &ix), &others))
            })
            .collect();
        std::hint::black_box((n, counts, lines, rows));
        took.push(thread_cpu() - t);
    }
    budget("Lens keypress (90th percentile of 50)", percentile(&mut took, 90), Duration::from_millis(1));
    println!("Lens keypress, worst of 50: {:?}", took.last().copied().unwrap_or_default());
    // Best of three, for the same reason.
    let mut shown = Vec::new();
    let mut best = Duration::MAX;
    for _ in 0..3 {
        let t = thread_cpu();
        shown = ix.list(&ix.matches(&Lens::default()), true);
        best = best.min(thread_cpu() - t);
    }
    budget("START: the merged list of all 5,000 (best of 3)", best, Duration::from_millis(16));
    assert!(shown.len() < 5000, "versions merged");
    // The same in another order (only the list is sorted; the keypresses above don't change), worst of the orders.
    let mut worst = Duration::ZERO;
    for order in sort::Order::ALL {
        let mut best = Duration::MAX;
        for _ in 0..3 {
            let t = thread_cpu();
            std::hint::black_box(ix.sorted(&ix.matches(&Lens::default()), true, order));
            best = best.min(thread_cpu() - t);
        }
        worst = worst.max(best);
    }
    budget("START: the merged list of all 5,000 in the slowest order (best of 3)", worst, Duration::from_millis(16));
    // "Surprise me": one pick among 5,000 (on the UI thread, when its entry or Right is pressed).
    let mut rng = surprise::Rng::new(7);
    let mut took = Vec::new();
    let mut seen = Vec::new();
    for _ in 0..8 {
        let t = thread_cpu();
        let pick = ix.surprise(&mut rng, &seen).expect("a pick");
        took.push(thread_cpu() - t);
        seen.push(pick.game);
    }
    budget("Surprise me, one pick (median of 8)", percentile(&mut took, 50), Duration::from_millis(5));

    let mut took = Vec::new();
    for seed in [0, 1234, 2500, 4999, 100, 3000, 4000, 777] {
        let t = thread_cpu();
        let e = ix.echoes(seed, echoes::FULL_LIST);
        took.push(thread_cpu() - t);
        assert_eq!(e.len(), echoes::FULL_LIST);
    }
    budget("Echoes for one seed (median of 8)", percentile(&mut took, 50), Duration::from_millis(5));
    println!("Echoes, worst of 8: {:?}", took.last().copied().unwrap_or_default());

    // "Why these?" when the Echoes page opens (on the UI thread), and the next Echo (on the index thread).
    let mut why = Vec::new();
    let mut next = Vec::new();
    for seed in [0, 1234, 2500, 4999, 100, 3000, 4000, 777] {
        let e = ix.echoes(seed, echoes::FULL_LIST);
        let t = thread_cpu();
        std::hint::black_box(ix.why(seed, &e));
        why.push(thread_cpu() - t);
        let t = thread_cpu();
        std::hint::black_box(ix.next_echo(seed));
        next.push(thread_cpu() - t);
    }
    budget("Why these? (median of 8)", percentile(&mut why, 50), Duration::from_millis(1));
    budget("Next Echo (median of 8, on the index thread)", percentile(&mut next, 50), Duration::from_millis(5));

    // Home's Curator row: the day's pick and the games waiting, with every new index (on the index thread).
    let mut took = Vec::new();
    for _ in 0..8 {
        let t = thread_cpu();
        std::hint::black_box(ix.today());
        took.push(thread_cpu() - t);
    }
    budget("Today on Home (median of 8, on the index thread)", percentile(&mut took, 50), Duration::from_millis(5));
}

/// The `p`th percentile of `took` (sorted in place, so `last` is the worst afterwards).
fn percentile(took: &mut [Duration], p: usize) -> Duration {
    took.sort();
    took.get((took.len() * p / 100).min(took.len().saturating_sub(1))).copied().unwrap_or_default()
}

#[test]
fn speed_catalog_from_gamedb_for_a_real_library() {
    // The thread's real work: gamedb matching for every file. The test library has 28 games over 7 systems.
    let t = Instant::now();
    let cat = catalog(&NoFeel);
    println!("catalog of {} games with gamedb: {:?}", cat.len(), t.elapsed());
    assert_eq!(cat.len(), library().len());
}


#[test]
fn story_grinding_and_reading_are_facets_only_where_the_data_knows() {
    let ix = index(&CuratorDbFeel);
    let has = |facet: Facet, key: &str, name: &str, system: &str| ix.facet(facet).find(key).is_some_and(|v| v.bits.get(find(&ix, name, system)));
    assert!(has(Facet::Story, "story-driven", "Chrono Trigger", "snes"));
    assert!(has(Facet::Story, "story-some", "Castlevania - Symphony of the Night", "psx"), "a weight-1 story tag is some story");
    assert!(!has(Facet::Story, "story-driven", "Castlevania - Symphony of the Night", "psx"));
    assert!(has(Facet::Story, "cinematic", "Final Fantasy VI", "snes") && has(Facet::Story, "lore", "Chrono Cross", "psx"));
    assert!(has(Facet::Story, "story-little", "Super Mario Kart", "snes"), "a tagged game without a story tag");
    assert!(has(Facet::Grinding, "grinding", "Pokemon - Crystal Version", "gbc"));
    assert!(has(Facet::Grinding, "grinding-not-noted", "Burnout 3 - Takedown", "ps2"));
    assert!(has(Facet::Reading, "text-heavy", "EarthBound", "snes") && has(Facet::Reading, "text-light", "Burnout 3 - Takedown", "ps2"));
    // A game without data is in none of them, so "little" never means "unknown".
    let celeste = find(&ix, "Celeste Classic", "ports");
    for f in [Facet::Story, Facet::Grinding, Facet::Reading] {
        assert!(ix.facet(f).values.iter().all(|v| !v.bits.get(celeste)), "{f:?}");
        assert_eq!(ix.facet(f).values.iter().map(|v| v.label.clone()).collect::<Vec<_>>().len(), ix.facet(f).values.len());
    }
    // "Little" values are Lens values only, never Echoes terms.
    assert!(ix.catalog.term_labels.iter().all(|label| !["little story", "not known for grinding", "little reading", "some story"].contains(&label.as_str())));
    // Values in their order, labelled as the user guide names them (`Facet::fixed_labels`).
    let labels = |f: Facet| ix.facet(f).values.iter().map(|v| v.label.clone()).collect::<Vec<_>>();
    assert_eq!(labels(Facet::Story), ["Story-driven", "Some story", "Cinematic", "Rich world and lore", "Little story"]);
    assert_eq!(labels(Facet::Grinding), ["Grinding", "Not known for grinding"]);
    assert_eq!(labels(Facet::Reading), ["Little reading", "Lots of reading"]);
    for f in [Facet::Story, Facet::Grinding, Facet::Reading, Facet::Length] {
        assert!(labels(f).iter().all(|l| f.fixed_labels().contains(l)), "{f:?}: {:?} in {:?}", labels(f), f.fixed_labels());
    }
}

#[test]
fn story_little_grinding_and_a_language_narrow_down_like_any_lens() {
    // "PS1 · story · little grinding · English" as a player would ask it.
    let ix = index(&CuratorDbFeel);
    let mut lens = Lens::default();
    lens.toggle(Facet::System, "psx");
    lens.toggle(Facet::Story, "story-driven");
    lens.toggle(Facet::Story, "story-some");
    lens.toggle(Facet::Grinding, "grinding-not-noted");
    lens.toggle(Facet::Language, "en");
    let games: Vec<&str> = ix.list(&ix.matches(&lens), true).into_iter().map(|g| ix.game(g).name.as_str()).collect();
    assert_eq!(games, ["Castlevania - Symphony of the Night", "Chrono Cross"], "the Japanese Chrono Trigger is not in English");
    assert_eq!(ix.suggest_name(&lens), "PS1 · story-driven or some story · not known for grinding …");
    lens.toggle(Facet::Reading, "text-light");
    assert_eq!(ix.list(&ix.matches(&lens), true).len(), 1, "Symphony of the Night: little reading");
}

#[test]
fn length_reads_neighbouring_steps_as_a_range() {
    use super::lens::length_range;
    assert_eq!(length_range(&["length-short", "length-medium"]).as_deref(), Some("under 15 hours"));
    assert_eq!(length_range(&["length-medium", "length-long"]).as_deref(), Some("5-40 hours"));
    assert_eq!(length_range(&["length-long", "length-epic", "length-medium"]).as_deref(), Some("5+ hours"));
    assert_eq!(length_range(&["length-short", "length-medium", "length-long", "length-epic"]).as_deref(), Some("any length"));
    assert_eq!(length_range(&["length-short"]), None, "one step is its own label");
    assert_eq!(length_range(&["length-short", "length-long"]), None, "a gap is two values");
    let ix = index(&CuratorDbFeel);
    let mut lens = Lens::default();
    lens.toggle(Facet::Length, "length-medium");
    lens.toggle(Facet::Length, "length-short");
    assert_eq!(ix.suggest_name(&lens), "Under 15 hours", "\"under ~8 h\" as the data can answer it");
    assert_eq!(ix.picks_line(&lens, Facet::Length), "under 15 hours");
    lens.toggle(Facet::Length, "length-endless");
    assert_eq!(ix.suggest_name(&lens), "Under 15 hours or endless");
    assert_eq!(ix.matches(&lens).count(), 2 + 30 + 15, "OR within the facet");
    lens.toggle(Facet::Length, "length-medium");
    assert_eq!(ix.suggest_name(&lens), "Under 5 hours or endless");
}

/// The player of [`player`], with Burnout Legends played an hour ago.
fn index_with(edit: impl FnOnce(&mut Player)) -> Index {
    let cat = catalog(&CuratorDbFeel);
    let mut p = player();
    edit(&mut p);
    let user = user_state(&cat, &p);
    Index::build(cat, user)
}

#[test]
fn next_echo_is_the_first_echo_you_might_play_next() {
    let ix = index(&CuratorDbFeel);
    let revenge = find(&ix, "Burnout Revenge", "ps2");
    let e = ix.next_echo(revenge).expect("an Echo to suggest");
    assert_eq!(ix.game(e.game).name, "Burnout Legends");
    assert!(e.reason.starts_with("Same series"), "{e:?}");
    // Never a game you completed (Burnout 3 is an Echo of it, and high), dropped, or the same work.
    for seed in 0..ix.len() {
        let Some(e) = ix.next_echo(seed) else { continue };
        let u = &ix.user.games[e.game];
        assert!(!matches!(u.status, Status::Completed | Status::Dropped), "{}: {}", ix.game(seed).name, ix.game(e.game).name);
        assert_ne!(ix.catalog.work_of[e.game], ix.catalog.work_of[seed], "{}", ix.game(seed).name);
        assert!(e.score >= echoes::NEXT_ECHO_MIN);
        assert!(ix.echoes(seed, echoes::FULL_LIST).iter().any(|x| x.game == e.game), "an Echo of it");
    }
    assert!(ix.next_echo(find(&ix, "Celeste Classic", "ports")).is_none(), "nothing alike, nothing suggested");
    // Played an hour ago: not suggested again (no back and forth between two games).
    let ix = index_with(|p| {
        p.recents.insert(path("psp", "Burnout Legends (USA).iso"), (p.now - 3600, 1800));
    });
    let e = ix.next_echo(find(&ix, "Burnout Revenge", "ps2")).unwrap();
    assert_ne!(ix.game(e.game).name, "Burnout Legends");
    assert_ne!(ix.game(e.game).name, "Burnout 3 - Takedown", "completed");
}

#[test]
fn why_these_names_the_games_of_your_taste_only_when_they_changed_the_order() {
    let ix = index(&CuratorDbFeel);
    let seed = find(&ix, "Ridge Racer", "psp");
    let e = ix.echoes(seed, echoes::FULL_LIST);
    assert_eq!(ix.why(seed, &e).as_deref(), Some("You finished Burnout 3 - Takedown"));
    assert!(e.iter().any(|x| x.lift > 0.0));
    // Taste is only claimed where it put a game above one that would be above it without taste.
    for seed in 0..ix.len() {
        let e = ix.echoes(seed, echoes::FULL_LIST);
        let swapped = e.iter().enumerate().any(|(i, a)| a.lift > 0.0 && e[i + 1..].iter().any(|b| a.score >= b.score && a.score - a.lift < b.score - b.lift));
        assert!(ix.why(seed, &e).is_none() || swapped, "{}", ix.game(seed).name);
    }
    // No player, no taste, no line.
    let cat = catalog(&CuratorDbFeel);
    let blank = Index::build(cat.clone(), user_state(&cat, &Player::default()));
    for seed in 0..blank.len() {
        let e = blank.echoes(seed, echoes::FULL_LIST);
        assert!(e.iter().all(|x| x.lift == 0.0));
        assert_eq!(blank.why(seed, &e), None);
    }
}

#[test]
fn the_lens_row_says_what_it_looks_through_before_anything_is_picked() {
    assert_eq!(lens::overview(332, 9), "332 games · 9 filters");
    assert_eq!(lens::overview(1, 1), "1 game · 1 filter");
    assert_eq!(lens::overview(0, 0), "0 games", "an empty library: still a figure, not a blank");
}

#[test]
fn my_rating_is_a_lens_facet_with_not_rated_before_the_first_rating() {
    // No ratings yet: the facet is there with "Not rated" for every game, and its note says how to give one.
    let ix = index(&CuratorDbFeel);
    let fv = ix.facet(Facet::Rating);
    assert_eq!(fv.values.iter().map(|v| v.label.as_str()).collect::<Vec<_>>(), ["Not rated"]);
    assert_eq!(fv.values[0].bits.count() as usize, ix.len());
    assert!(ix.shown_facets().contains(&Facet::Rating));
    assert!(Facet::Rating.note().unwrap().contains("on its card"));
    // Two games rated 5, one 4, one 1: values high to low, then Not rated; "5 or 4" reads as one.
    let ix = index_with(|p| {
        for (sys, file, r) in [("snes", "Super Metroid (Japan, USA) (En,Ja).sfc", 5), ("gba", "Metroid Fusion (USA).gba", 5), ("ps2", "Burnout 3 - Takedown (USA).iso", 4), ("gb", "Tetris (World) (Rev 1).gb", 1)] {
            p.meta.entry(path(sys, file).to_string_lossy().into_owned()).or_default().rating = r;
        }
    });
    let fv = ix.facet(Facet::Rating);
    assert_eq!(fv.values.iter().map(|v| v.label.as_str()).collect::<Vec<_>>(), ["5 stars", "4 stars", "1 star", "Not rated"]);
    let mut lens = Lens::default();
    lens.toggle(Facet::Rating, "5");
    assert_eq!(ix.matches(&lens).count(), 2);
    lens.toggle(Facet::Rating, "4");
    assert_eq!(ix.matches(&lens).count(), 3);
    assert_eq!(ix.suggest_name(&lens), "Rated 4 and up");
    lens.toggle(Facet::Family, "platformer");
    lens.toggle(Facet::Family, "action-adventure");
    let n = ix.matches(&lens).count();
    assert!((1..=3).contains(&n), "intersects like any facet: {n}");
    assert_eq!(lens::rating_range(&["5", "3"]), None, "a gap: said one by one");
    assert_eq!(lens::rating_range(&["4"]), None);
    assert_eq!(lens::rating_range(&["3", "4", "5", "unrated"]).as_deref(), Some("rated 3 and up"));
    // The rating counts in the taste profile: 5 stars as much as a star, 1 star against.
    let u = |rating| UserGame { rating, ..Default::default() };
    assert_eq!((index::taste_weight(&u(5)), index::taste_weight(&u(3)), index::taste_weight(&u(1)), index::taste_weight(&u(0))), (1.0, 0.0, -1.0, 0.0));
}

#[test]
fn sort_orders_put_what_was_asked_first_and_games_without_the_figure_last_by_name() {
    use sort::Order;
    let ix = index_with(|p| {
        p.meta.entry(path("snes", "Super Metroid (Japan, USA) (En,Ja).sfc").to_string_lossy().into_owned()).or_default().rating = 5;
        p.meta.entry(path("gb", "Tetris (World) (Rev 1).gb").to_string_lossy().into_owned()).or_default().rating = 2;
        p.recents.insert(path("gb", "Tetris (World) (Rev 1).gb"), (p.now - 100, 600));
    });
    let all = ix.matches(&Lens::default());
    let names = |order: Order| ix.sorted(&all, true, order).into_iter().map(|g| ix.game(g).name.clone()).collect::<Vec<_>>();
    let by_name = names(Order::Name);
    assert_eq!(by_name, ix.list(&all, true).into_iter().map(|g| ix.game(g).name.clone()).collect::<Vec<_>>(), "by name is the old order");
    // Last played: Tetris (100 s ago), Gran Turismo 4, then Chrono Trigger (merged: the DS version was played); then the
    // never played by name.
    let last = names(Order::LastPlayed);
    assert_eq!(&last[..3], ["Tetris", "Gran Turismo 4", "Chrono Trigger"]);
    let rest: Vec<&String> = last[3..].iter().collect();
    let mut sorted_rest = rest.clone();
    sorted_rest.sort_by_key(|n| by_name.iter().position(|b| b == *n));
    assert_eq!(rest, sorted_rest, "the never played keep the order by name");
    // Most played: Gran Turismo 4 (30 h), Burnout 3 (14 h), Chrono Trigger (3 h), Pokémon (2 h), Tetris (10 min).
    assert_eq!(&names(Order::PlayTime)[..5], ["Gran Turismo 4", "Burnout 3 - Takedown", "Chrono Trigger", "Pokemon - Emerald Version", "Tetris"]);
    assert_eq!(&names(Order::Rating)[..2], ["Super Metroid", "Tetris"]);
    // Oldest first: every game with a year before every game without one, years rising.
    let years: Vec<Option<u16>> = ix.sorted(&all, true, Order::Year).into_iter().map(|g| ix.game(g).year).collect();
    let known = years.iter().take_while(|y| y.is_some()).count();
    assert!(known > 50 && years[known..].iter().all(Option::is_none), "{years:?}");
    assert!(years[..known].windows(2).all(|w| w[0] <= w[1]));
    assert_eq!(names(Order::Year).last().map(String::as_str), Some("Celeste Classic"), "the port without data last");
    // Shortest first: the buckets in order, unknown last.
    let bucket = |g: usize| ["length-short", "length-medium", "length-long", "length-epic", "length-endless"].iter().position(|k| ix.game(g).facets.iter().any(|(f, key, _)| *f == Facet::Length && key == k));
    let lengths: Vec<Option<usize>> = ix.sorted(&all, true, Order::Length).into_iter().map(bucket).collect();
    let known = lengths.iter().take_while(|l| l.is_some()).count();
    assert!(known > 20 && lengths[known..].iter().all(Option::is_none), "{lengths:?}");
    assert!(lengths[..known].windows(2).all(|w| w[0] <= w[1]));
    // Every order lists the same games, only in another order.
    for order in Order::ALL {
        let mut n = names(order);
        n.sort();
        let mut b = by_name.clone();
        b.sort();
        assert_eq!(n, b, "{order:?}");
        assert!(order.suffix().is_some() != (order == Order::Name));
    }
    // An empty library sorts to nothing, in any order.
    let empty = Index::build(Arc::new(Catalog::build(Vec::new(), Vec::new())), UserState::default());
    for order in Order::ALL {
        assert!(empty.sorted(&empty.matches(&Lens::default()), true, order).is_empty());
    }
}

#[test]
fn surprise_me_is_seeded_weighted_by_status_and_recency_and_says_why() {
    use surprise::Rng;
    let ix = index(&CuratorDbFeel);
    // The same seed, the same picks.
    let picks = |seed: u64| {
        let mut rng = Rng::new(seed);
        (0..5).map(|_| ix.surprise(&mut rng, &[]).unwrap().game).collect::<Vec<_>>()
    };
    assert_eq!(picks(42), picks(42));
    assert_ne!(picks(42), picks(43));
    // Finished and dropped games come up rarely; one played in the last day hardly ever.
    let ix = index_with(|p| {
        p.recents.insert(path("psp", "Lumines (USA).iso"), (p.now - 3600, 1800));
    });
    let mut rng = Rng::new(1);
    let mut times: HashMap<usize, u32> = HashMap::new();
    for _ in 0..20_000 {
        *times.entry(ix.surprise(&mut rng, &[]).unwrap().game).or_default() += 1;
    }
    let of = |name: &str, sys: &str| times.get(&find(&ix, name, sys)).copied().unwrap_or(0);
    let unplayed = of("Super Metroid", "snes");
    assert!(unplayed > 100, "an unplayed game comes up: {unplayed}");
    assert!(of("Burnout 3 - Takedown", "ps2") * 3 < unplayed, "finished: rarer");
    assert!(of("Pokemon - Emerald Version", "gba") * 6 < unplayed, "dropped: much rarer");
    assert!(of("Lumines", "psp") * 4 < unplayed, "played an hour ago: rarer");
    // Each work once: Chrono Trigger on three systems comes up as one game, its preferred version.
    let chrono: Vec<usize> = ["snes", "psx", "nds"].iter().map(|s| find(&ix, "Chrono Trigger", s)).collect();
    assert_eq!(chrono.iter().filter(|g| times.contains_key(g)).count(), 1);
    // "Another" brings a game not shown yet, until every one was; then it starts over.
    let mut rng = Rng::new(9);
    let mut seen = Vec::new();
    let works = ix.catalog.works.len();
    for _ in 0..works {
        let pick = ix.surprise(&mut rng, &seen).unwrap();
        assert!(!seen.iter().any(|s| ix.catalog.work_of[*s] == ix.catalog.work_of[pick.game]), "{} again", ix.game(pick.game).name);
        seen.push(pick.game);
    }
    assert!(ix.surprise(&mut rng, &seen).is_some(), "all shown: from the start again");
    // The reasons say what is true of the pick.
    let gt4 = find(&ix, "Gran Turismo 4", "ps2");
    assert_eq!(ix.surprise_reason(gt4), "Started, played yesterday · you like sim racing games", "30 hours of it shaped the taste");
    let ct = find(&ix, "Chrono Trigger", "nds");
    assert_eq!(ix.surprise_reason(ct), "Not played for 22 years · you like Japanese RPGs", "the starred SNES version shaped the taste");
    let metroid = find(&ix, "Super Metroid", "snes");
    assert!(ix.surprise_reason(metroid).starts_with("Never played"), "{}", ix.surprise_reason(metroid));
    // Taste is said only where the profile leans to the game: an arcade racer after finishing Burnout 3.
    let ridge = find(&ix, "Ridge Racer", "psp");
    let why = ix.surprise_reason(ridge);
    assert!(why.starts_with("Never played · you like ") && why.ends_with(" games"), "{why}");
    // A rating of 4 or 5 is said instead.
    let ix5 = index_with(|p| {
        p.meta.entry(path("snes", "Super Metroid (Japan, USA) (En,Ja).sfc").to_string_lossy().into_owned()).or_default().rating = 5;
    });
    assert_eq!(ix5.surprise_reason(find(&ix5, "Super Metroid", "snes")), "Never played · you gave it 5 stars");
    // No player at all (Curator knows nothing of your taste): picks and reasons still work, without "you like".
    let cat = catalog(&CuratorDbFeel);
    let blank = Index::build(cat.clone(), user_state(&cat, &Player::default()));
    let mut rng = Rng::new(3);
    for _ in 0..50 {
        let p = blank.surprise(&mut rng, &[]).unwrap();
        assert_eq!(p.reason, "Never played");
    }
    // An empty library: nothing to pick, no panic.
    let empty = Index::build(Arc::new(Catalog::build(Vec::new(), Vec::new())), UserState::default());
    assert_eq!(empty.surprise(&mut rng, &[]), None);
}

#[test]
fn surprise_reasons_read_in_plain_words() {
    let day = 24 * 3600;
    assert_eq!(surprise::since(3600), "Played today");
    assert_eq!(surprise::since(day + 5), "Played yesterday");
    assert_eq!(surprise::since(5 * day), "Played 5 days ago");
    assert_eq!(surprise::since(20 * day), "Not played for 2 weeks");
    assert_eq!(surprise::since(100 * day), "Not played for 3 months");
    assert_eq!(surprise::since(800 * day), "Not played for 2 years");
    assert_eq!(surprise::kind_of_games("platformer"), "platformer games");
    assert_eq!(surprise::kind_of_games("Japanese RPG"), "Japanese RPGs");
    assert_eq!(surprise::kind_of_games("party game"), "party games");
}

#[test]
fn a_game_its_checksum_named_is_matched_under_that_name_and_the_file_name_still_counts() {
    let mut db = GameDb::embedded();
    let game = |file: &str, identified: Option<&str>| LibraryGame {
        at: (0, 0),
        system: "gba".into(),
        path: path("gba", file),
        name: file.into(),
        choice: None,
        identified: identified.map(str::to_string),
    };
    let games = vec![
        // A scene name nothing matches by itself, recognised by its checksum.
        game("0144 - aos-final.gba", Some("Castlevania - Aria of Sorrow (USA)")),
        // Recognised under a name the game list doesn't know: the file name is used.
        game("Advance Wars (USA) (Rev 1).gba", Some("Some Prototype (USA) (Proto)")),
        game("0144 - aos-final.gba", None),
    ];
    let c = build_catalog(&games, systems(), &mut db, &NoFeel);
    let castlevania = db.lookup("gba", "Castlevania - Aria of Sorrow (USA)").map(|g| g.qid);
    assert!(castlevania.is_some());
    assert_eq!(c.games[0].qid, castlevania, "by its checksum's name");
    assert_eq!(c.games[1].qid, db.lookup("gba", "Advance Wars (USA)").map(|g| g.qid), "the file name after it");
    assert_eq!(c.games[2].qid, None, "not recognised: the file name alone finds nothing");
}

#[test]
fn today_is_one_pick_a_day_and_the_games_waiting_without_it() {
    use today::{Waiting, WAITING_SHOWN};
    const DAY: u64 = 24 * 3600;
    let on = |day: u64| index_with(move |p| p.now = 1_700_100_000 + day * DAY);
    // The same day, the same pick (between starts too: the seed is the day); another day, mostly another.
    let first = on(0).today();
    assert_eq!(first, on(0).today());
    assert!(first.pick.is_some());
    assert!((1..6).any(|d| on(d).today().pick.map(|p| p.game) != first.pick.as_ref().map(|p| p.game)), "the pick changes with the day");
    // Chrono Trigger on the DS, played 22 years ago and not finished, is to rediscover (once, as its work); the
    // finished, dropped and recent games are not; the pick is never among the covers.
    for d in 0..6 {
        let ix = on(d);
        let t = ix.today();
        let pick = t.pick.as_ref().unwrap();
        assert_eq!(pick.reason, ix.surprise_reason(pick.game), "the pick says why, as Surprise me does");
        let (kind, n, shown) = t.waiting.clone().expect("something waits");
        assert!(shown.len() <= WAITING_SHOWN && shown.len() <= n);
        assert!(!shown.iter().any(|g| ix.catalog.work_of[*g] == ix.catalog.work_of[pick.game]), "day {d}: the pick twice");
        let chrono = ix.catalog.work_of[find(&ix, "Chrono Trigger", "nds")];
        if ix.catalog.work_of[pick.game] == chrono {
            // Nothing else is to rediscover: the games never started wait instead.
            assert_eq!(kind, Waiting::NotStarted);
            continue;
        }
        assert_eq!((kind, n), (Waiting::Rediscover, 1), "day {d}");
        assert_eq!(ix.catalog.work_of[shown[0]], chrono);
    }
    // Gran Turismo 4, last played a month and a day ago and still Playing, waits too.
    let later = index_with(|p| p.now = 1_700_000_000 + 31 * DAY);
    let (kind, n, _) = later.today().waiting.unwrap();
    assert_eq!((kind, n), (Waiting::Rediscover, 2), "the pick counts when it waits too");
    // A player Curator knows nothing of: every game but the pick waits to be started, the likeliest first.
    let cat = catalog(&CuratorDbFeel);
    let blank = Index::build(cat.clone(), user_state(&cat, &Player::default()));
    let t = blank.today();
    let (kind, n, shown) = t.waiting.unwrap();
    // The count is every work never played, the pick included: what the Lens's Played → Never says (which counts each
    // version of a game; Home counts a game once).
    assert_eq!((kind, n, shown.len()), (Waiting::NotStarted, cat.works.len(), WAITING_SHOWN));
    let never = blank.facet(Facet::Played).find("never").map_or(0, |v| v.bits.count() as usize);
    assert_eq!(never, cat.games.len(), "Lens: every game never played");
    // No games: nothing to pick, nothing waits, no panic.
    let empty = Index::build(Arc::new(Catalog::build(Vec::new(), Vec::new())), UserState::default());
    assert_eq!(empty.today(), today::Today::default());
}

/// Home's count and pick among the systems on the shelf (`Index::today_on`): with the Super Nintendo and the PS2 hidden in
/// Systems on the shelf, "N never played" is the number of works the other shelves hold, and neither the pick nor a cover
/// comes from a hidden one. Chrono Trigger (also on the DS and the PS1) and Burnout Dominator (also on the PSP) still
/// count, once, by a version on the shelf.
#[test]
fn today_counts_and_picks_only_the_systems_on_the_shelf() {
    use today::Waiting;
    const DAY: u64 = 24 * 3600;
    let cat = catalog(&CuratorDbFeel);
    let hidden = vec!["snes".to_string(), "ps2".to_string()];
    let on_shelf = |g: usize| !hidden.contains(&cat.games[g].system);
    let works_on_shelf: HashSet<u32> = (0..cat.games.len()).filter(|&g| on_shelf(g)).map(|g| cat.work_of[g]).collect();
    assert!(works_on_shelf.len() < cat.works.len(), "the hidden systems hold works of their own");
    for day in 0..8 {
        let ix = Index::build(cat.clone(), user_state(&cat, &Player { now: 1_700_000_000 + day * DAY, ..Player::default() }));
        let t = ix.today_on(&hidden);
        let pick = t.pick.as_ref().expect("a pick on the shelf");
        assert!(on_shelf(pick.game), "day {day}: the pick {} stands on a hidden shelf", ix.game(pick.game).name);
        let (kind, n, covers) = t.waiting.clone().expect("games wait");
        assert_eq!((kind, n), (Waiting::NotStarted, works_on_shelf.len()), "day {day}: the shelves' works never played");
        assert!(covers.iter().all(|&g| on_shelf(g)), "day {day}: a cover from a hidden shelf");
        // Nothing hidden: every work, as before.
        assert_eq!(ix.today_on(&[]), ix.today());
        assert_eq!(ix.today().waiting.map(|w| w.1), Some(cat.works.len()));
    }
    // Every system hidden: nothing to pick, nothing waits.
    let all: Vec<String> = systems().into_iter().map(|s| s.id).collect();
    let ix = Index::build(cat.clone(), user_state(&cat, &Player::default()));
    assert_eq!(ix.today_on(&all), today::Today::default());
    // One game left on the shelf (Ports' Celeste Classic), never played: it is the pick, and it is counted.
    let all_but_ports: Vec<String> = all.into_iter().filter(|s| s != "ports").collect();
    let t = ix.today_on(&all_but_ports);
    let pick = t.pick.as_ref().expect("the one game is the pick");
    assert_eq!(cat.games[pick.game].system, "ports");
    assert_eq!(t.waiting, Some((Waiting::NotStarted, 1, Vec::new())), "\"1 never played\": the pick, with no cover beside it");
}

/// Curator knows only what the shelf lists (`app_curator`): with a Mac's and Windows' litter next to a game, one game.
#[test]
fn a_macs_and_windows_litter_never_reaches_the_curator() {
    let dir = crate::testutil::TestDir::new("curator-litter");
    let gba = dir.join("gba");
    for f in ["._Metroid Fusion.gba", ".Spotlight-V100/Store-V2/Stray.gba", ".Trashes/501/Deleted.gba", "System Volume Information/Indexed.gba", "$RECYCLE.BIN/S-1/$R1.gba"] {
        let p = gba.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "x").unwrap();
    }
    std::fs::write(gba.join("Metroid Fusion.gba"), "game").unwrap();
    let es = dir.join("es_systems.cfg");
    std::fs::write(&es, format!("<systemList><system><name>gba</name><fullname>Game Boy Advance</fullname><path>{}</path><extension>.gba</extension></system></systemList>", gba.display())).unwrap();
    let systems = crate::library::load(&es).unwrap();
    let names: Vec<&str> = systems.iter().flat_map(|s| s.games.iter().map(|g| g.name.as_str())).collect();
    assert_eq!(names, ["Metroid Fusion"]);
}

// ---- Just Play (justplay.rs) -------------------------------------------------------------------------------------

fn offer_all() -> justplay::Offer<'static> {
    justplay::Offer { allowed: &|_| true, heavy: &|_| false }
}

/// `n` Just Play presses with seeds 0..n on a player who starts everything.
fn just_plays(ix: &Index, offer: &justplay::Offer, n: u64) -> Vec<(usize, justplay::Why)> {
    (0..n).map(|s| ix.just_play(&mut surprise::Rng::new(s), offer, &[], &mut |_| true).unwrap()).collect()
}

#[test]
fn just_play_takes_an_unfinished_game_first_and_never_a_finished_one_while_others_wait() {
    let ix = index(&CuratorDbFeel);
    // The player: Gran Turismo 4 is Playing, Chrono Trigger has play time though Not started. Both are unfinished.
    let gt4 = find(&ix, "Gran Turismo 4", "ps2");
    let chrono = ix.preferred(find(&ix, "Chrono Trigger", "snes"));
    // Gran Turismo 4 was played last, so while Chrono Trigger waits it is the pick, every time.
    for (g, why) in just_plays(&ix, &offer_all(), 300) {
        assert_eq!((g, why), (chrono, justplay::Why::Unfinished), "{}", ix.game(g).name);
    }
    // With the last game out of the picture (it may be offered again) both unfinished games come up, nothing else.
    let ix = index_with(|p| {
        p.recents.insert(path("psp", "Lumines (USA).iso"), (p.now - 60, 60));
        p.meta.entry(path("psp", "Lumines (USA).iso").to_string_lossy().into_owned()).or_default().status = Status::Completed;
    });
    let picked: HashSet<usize> = just_plays(&ix, &offer_all(), 300).into_iter().inspect(|(_, why)| assert_eq!(*why, justplay::Why::Unfinished)).map(|(g, _)| g).collect();
    assert_eq!(picked, HashSet::from([gt4, chrono]));
}

#[test]
fn just_play_without_history_takes_a_starred_game_then_any_unplayed_one() {
    let cat = catalog(&CuratorDbFeel);
    // No history at all: everything is unplayed, nothing starred.
    let blank = Index::build(cat.clone(), user_state(&cat, &Player::default()));
    for (g, why) in just_plays(&blank, &offer_all(), 100) {
        assert_eq!(why, justplay::Why::Unplayed, "{}", blank.game(g).name);
    }
    // One starred game, nothing played: that one, every time.
    let mut p = Player::default();
    p.favorites.insert(path("snes", "Super Metroid (Japan, USA) (En,Ja).sfc"));
    let ix = Index::build(cat.clone(), user_state(&cat, &p));
    let metroid = find(&ix, "Super Metroid", "snes");
    for (g, why) in just_plays(&ix, &offer_all(), 50) {
        assert_eq!((g, why), (metroid, justplay::Why::Favorite));
    }
}

#[test]
fn just_play_with_every_game_finished_still_plays_one_and_never_guesses_completion_from_time() {
    // Every game Completed: no reasonable alternative, so a finished one is picked (not an error).
    let ix = index_with(|p| {
        for (_, files) in LIBRARY {
            let _ = files;
        }
        for (s, files) in LIBRARY {
            for f in *files {
                p.meta.entry(path(s, f).to_string_lossy().into_owned()).or_default().status = Status::Completed;
            }
        }
        p.favorites.clear();
    });
    for (_, why) in just_plays(&ix, &offer_all(), 50) {
        assert_eq!(why, justplay::Why::Other);
    }
    // Hours of play on a Not started game are unfinished, not finished; a Completed game with little time is finished.
    let ix = index_with(|p| {
        p.meta.entry(path("snes", "Super Metroid (Japan, USA) (En,Ja).sfc").to_string_lossy().into_owned()).or_default().secs = 90 * 3600;
    });
    let metroid = find(&ix, "Super Metroid", "snes");
    assert!(just_plays(&ix, &offer_all(), 200).iter().any(|(g, _)| *g == metroid), "90 hours and not marked finished: unfinished");
}

#[test]
fn just_play_leaves_dropped_games_to_the_end_and_picks_each_work_once_by_its_preferred_version() {
    let ix = index(&CuratorDbFeel);
    let pokemon = find(&ix, "Pokemon - Emerald Version", "gba");
    assert!(just_plays(&ix, &offer_all(), 500).iter().all(|(g, _)| *g != pokemon), "dropped, with unfinished games waiting");
    // Chrono Trigger owned three times is one work: only its preferred version ever comes up, even when all are unplayed.
    let cat = catalog(&CuratorDbFeel);
    let blank = Index::build(cat.clone(), user_state(&cat, &Player::default()));
    let versions: Vec<usize> = ["snes", "psx", "nds"].iter().map(|s| find(&blank, "Chrono Trigger", s)).collect();
    let came: HashSet<usize> = just_plays(&blank, &offer_all(), 3000).into_iter().map(|(g, _)| g).filter(|g| versions.contains(g)).collect();
    assert_eq!(came, HashSet::from([blank.preferred(versions[0])]));
}

#[test]
fn just_play_avoids_the_game_played_last_when_there_is_anybody_else() {
    // Gran Turismo 4 was the last game played and is the only unfinished one: an unplayed one is better than a repeat.
    let ix = index_with(|p| {
        let chrono = path("nds", "Chrono Trigger (USA) (En,Fr).nds");
        p.meta.entry(path("nds", "Chrono Trigger (USA) (En,Fr).nds").to_string_lossy().into_owned()).or_default().secs = 0;
        p.recents.remove(&chrono);
        p.recents.insert(path("ps2", "Gran Turismo 4 (USA).iso"), (p.now - 600, 30 * 3600));
    });
    let gt4 = find(&ix, "Gran Turismo 4", "ps2");
    assert!(just_plays(&ix, &offer_all(), 300).iter().all(|(g, _)| *g != gt4));
    // Only one game offered: the repeat is better than nothing.
    let only = justplay::Offer { allowed: &|g| g == gt4, heavy: &|_| false };
    assert_eq!(just_plays(&ix, &only, 10).iter().map(|(g, _)| *g).collect::<HashSet<_>>(), HashSet::from([gt4]));
}

#[test]
fn just_play_never_offers_hidden_games_and_says_so_when_nothing_is_left() {
    let ix = index(&CuratorDbFeel);
    let (gt4, chrono) = (find(&ix, "Gran Turismo 4", "ps2"), ix.preferred(find(&ix, "Chrono Trigger", "snes")));
    let hide = justplay::Offer { allowed: &|g| g != gt4 && ix.catalog.work_of[g] != ix.catalog.work_of[chrono], heavy: &|_| false };
    for (g, why) in just_plays(&ix, &hide, 300) {
        assert_ne!(why, justplay::Why::Unfinished, "both unfinished games are hidden: {}", ix.game(g).name);
        assert!(g != gt4 && ix.catalog.work_of[g] != ix.catalog.work_of[chrono]);
    }
    let nothing = justplay::Offer { allowed: &|_| false, heavy: &|_| false };
    assert_eq!(ix.just_play(&mut surprise::Rng::new(1), &nothing, &[], &mut |_| true), Err(justplay::Miss::NoGames));
    // An empty library.
    let empty = Index::build(Arc::new(Catalog::build(Vec::new(), Vec::new())), UserState::default());
    assert_eq!(empty.just_play(&mut surprise::Rng::new(1), &offer_all(), &[], &mut |_| true), Err(justplay::Miss::NoGames));
}

#[test]
fn just_play_skips_games_that_do_not_start_and_gives_up_after_a_few_tries() {
    let ix = index(&CuratorDbFeel);
    let gt4 = find(&ix, "Gran Turismo 4", "ps2");
    // The file of Gran Turismo 4 is gone: the other unfinished game comes, every time.
    for s in 0..100 {
        let (g, why) = ix.just_play(&mut surprise::Rng::new(s), &offer_all(), &[], &mut |g| g != gt4).unwrap();
        assert_ne!(g, gt4);
        assert_eq!(why, justplay::Why::Unfinished);
    }
    // Nothing starts: asked at most TRIES times, then a clear miss, no loop.
    let mut asked = 0;
    let r = ix.just_play(&mut surprise::Rng::new(1), &offer_all(), &[], &mut |_| {
        asked += 1;
        false
    });
    assert_eq!(r, Err(justplay::Miss::NothingStarts));
    assert!(asked <= justplay::TRIES, "{asked} checks");
}

#[test]
fn just_play_is_deterministic_and_prefers_not_to_throw_a_slow_system_at_a_press() {
    let ix = index(&CuratorDbFeel);
    let a: Vec<_> = (0..20).map(|_| ()).map(|_| ix.just_play(&mut surprise::Rng::new(7), &offer_all(), &[], &mut |_| true).unwrap()).collect();
    assert!(a.windows(2).all(|w| w[0] == w[1]), "same seed, same pick");
    // Nobody has played anything: PS2 and GameCube (slow here) are 15 of 66 games but come up far less than that.
    let cat = catalog(&CuratorDbFeel);
    let blank = Index::build(cat.clone(), user_state(&cat, &Player::default()));
    let slow = |g: usize| matches!(blank.game(g).system.as_str(), "ps2" | "gamecube");
    let heavy = justplay::Offer { allowed: &|_| true, heavy: &slow };
    let n_slow = |o: &justplay::Offer| just_plays(&blank, o, 3000).into_iter().filter(|(g, _)| slow(*g)).count();
    assert!(n_slow(&heavy) * 3 < n_slow(&offer_all()) * 2, "slow systems are picked less: {} vs {}", n_slow(&heavy), n_slow(&offer_all()));
    // An unfinished slow game is still taken: somebody chose it.
    let ix = index(&CuratorDbFeel);
    let all_slow = justplay::Offer { allowed: &|_| true, heavy: &|_| true };
    assert!(just_plays(&ix, &all_slow, 50).iter().all(|(_, w)| *w == justplay::Why::Unfinished));
}

/// Just Play's card brings another game with Right: the games shown so far are left out, like the game played last, while
/// anybody else is left; when nobody is, a game comes back rather than nothing.
#[test]
fn just_plays_card_brings_another_game_each_time_and_never_runs_dry() {
    let cat = catalog(&CuratorDbFeel);
    let blank = Index::build(cat.clone(), user_state(&cat, &Player::default()));
    let works = blank.catalog.works.len();
    assert!(works > 10, "a library to draw from");
    let mut shown: Vec<usize> = Vec::new();
    for s in 0..works as u64 {
        let (g, _) = blank.just_play(&mut surprise::Rng::new(s), &offer_all(), &shown, &mut |_| true).unwrap();
        let w = blank.catalog.work_of[g];
        assert!(!shown.iter().any(|&p| blank.catalog.work_of[p] == w), "pick {s}: a game of work {w} was shown already");
        shown.push(g);
    }
    // Every work was shown: the next press is a repeat, not a miss.
    assert!(blank.just_play(&mut surprise::Rng::new(99), &offer_all(), &shown, &mut |_| true).is_ok());
    // The reason on the card is the plain-words one.
    assert!(blank.surprise_reason(shown[0]).starts_with("Never played"), "{}", blank.surprise_reason(shown[0]));
}

#[test]
fn just_play_is_instant_for_10000_games() {
    let cat = big_catalog(10_000);
    let ix = Index::build(cat.clone(), big_user(&cat));
    let heavy = |g: usize| g % 20 == 3;
    let offer = justplay::Offer { allowed: &|g| g % 97 != 0, heavy: &heavy };
    let mut took = Vec::new();
    for s in 0..30 {
        let c = thread_cpu();
        let r = ix.just_play(&mut surprise::Rng::new(s), &offer, &[], &mut |_| true);
        took.push(thread_cpu() - c);
        assert!(r.is_ok());
    }
    took.sort();
    println!("just play, 10,000 games: median {:?}, worst {:?}", took[15], took[29]);
    budget("Just Play for 10,000 games (90th percentile)", took[27], Duration::from_millis(15));
}

#[test]
fn just_play_brings_the_open_game_played_last_back_before_a_dropped_or_completed_one() {
    // Two games: A is Playing and was played last, B was put away. A repeat beats B, in every seed.
    let cat = catalog(&CuratorDbFeel);
    let (a, b) = (path("snes", "Super Metroid (Japan, USA) (En,Ja).sfc"), path("snes", "EarthBound (USA).sfc"));
    let (ia, ib) = (cat.games.iter().position(|g| g.path == a).unwrap(), cat.games.iter().position(|g| g.path == b).unwrap());
    for put_away in [Status::Dropped, Status::Completed] {
        let mut p = Player { now: 1100, ..Default::default() };
        p.meta.insert(a.to_string_lossy().into_owned(), GameMeta { status: Status::Playing, status_set: true, secs: 600, ..Default::default() });
        p.meta.insert(b.to_string_lossy().into_owned(), GameMeta { status: put_away, status_set: true, ..Default::default() });
        p.recents.insert(a.clone(), (1000, 600));
        let ix = Index::build(cat.clone(), user_state(&cat, &p));
        let only = justplay::Offer { allowed: &|g| g == ia || g == ib, heavy: &|_| false };
        for (g, why) in just_plays(&ix, &only, 100) {
            assert_eq!((g, why), (ia, justplay::Why::Unfinished), "{put_away:?}");
        }
    }
}

#[test]
fn just_play_takes_the_second_version_when_the_preferred_one_does_not_start() {
    // Chrono Trigger on three systems: the preferred version is broken, another one starts; nothing else is offered.
    let ix = index(&CuratorDbFeel);
    let versions: Vec<usize> = ["snes", "psx", "nds"].iter().map(|s| find(&ix, "Chrono Trigger", s)).collect();
    let pref = ix.preferred(versions[0]);
    let only = justplay::Offer { allowed: &|g| versions.contains(&g), heavy: &|_| false };
    for s in 0..50 {
        let (g, _) = ix.just_play(&mut surprise::Rng::new(s), &only, &[], &mut |g| g != pref).unwrap();
        assert!(versions.contains(&g) && g != pref);
    }
    // All three broken: asked once each, then the miss.
    let mut asked = Vec::new();
    let r = ix.just_play(&mut surprise::Rng::new(1), &only, &[], &mut |g| {
        asked.push(g);
        false
    });
    assert_eq!(r, Err(justplay::Miss::NothingStarts));
    assert_eq!(asked.len(), 3);
}

/// Walk 2026-11-02: "Stickers" meant two things. The player's own tags are Labels everywhere; Stickers are the ones
/// on the case (and the card's row that holds both says so).
#[test]
fn retired_labels_still_filter_saved_shelves_but_are_not_offered() {
    let ix = index(&CuratorDbFeel);
    assert!(!ix.shown_facets().contains(&Facet::Stickers));
    let mut saved = Lens::default();
    saved.toggle(Facet::Stickers, "1");
    let matched = ix.matches(&saved).count();
    assert!(matched > 0 && (matched as usize) < ix.len(), "saved label filters still restrict their shelves");
    assert_eq!(Facet::Stickers.label(), "Labels");
    // What a saved smart shelf stores is not a word the player reads: it stays.
    assert_eq!(Facet::Stickers.id(), "stickers");
}

#[test]
fn a_save_without_a_timed_session_is_never_offered_as_never_played() {
    let cat = catalog(&NoFeel);
    let mut p = Player::default();
    let game = cat.games.iter().position(|g| g.name.contains("Super Metroid")).unwrap();
    p.played.insert(cat.games[game].path.clone());
    let ix = Index::build(cat.clone(), user_state(&cat, &p));
    assert!(ix.user.games[game].ever_played());
    assert!(!ix.surprise_reason(game).contains("Never played"));
    let never = ix.facet(Facet::Played).values.iter().find(|v| v.key == "never");
    assert!(never.is_none_or(|v| !v.bits.get(game)));
    let long_ago = ix.facet(Facet::Played).values.iter().find(|v| v.key == "long_ago");
    assert!(long_ago.is_none_or(|v| !v.bits.get(game)), "a save without a date is no proof of a long break");
    assert_eq!(ix.user.games[game].last_played, None, "no fabricated date");
    assert_eq!(ix.user.games[game].secs, 0, "no fabricated duration");
}

#[test]
fn r36s_pressure_catalog_does_not_keep_a_second_copy_of_indexed_terms() {
    let ix = index(&CuratorDbFeel);
    assert!(ix.catalog.vectors.iter().any(|v| !v.is_empty()));
    assert!(ix.catalog.games.iter().all(|g| g.terms.capacity() == 0));
}

/// A smart shelf the Lens named reads in the interface's language on its plate, case and spine, as its heading does; a
/// shelf the player named reads as typed everywhere, also when its words are the Lens's own ("Racing" on a PS2 shelf).
/// Every painter of the name translates what it gets (`read`); only the painted line changes, the stored name stays
/// English, as `curator.json` and Pocket Sync keep it.
#[test]
fn smart_shelf_names_the_lens_made_follow_the_language_and_typed_names_stay() {
    use super::lens::shelf_shown_name;
    use crate::i18n::{self, Lang, NAME_MARK};
    let ix = index(&CuratorDbFeel);
    let _language = i18n::for_this_thread(Lang::De);
    Lang::De.table().expect("the German table");
    let shown = |name: &str, lens: &Lens| shelf_shown_name(name, lens, Some(&ix.suggest_name(lens)));
    let read = |name: &str, lens: &Lens| i18n::tr(&shown(name, lens));
    let mut racing = Lens::default();
    racing.toggle(Facet::Family, "racing");
    assert_eq!(ix.suggest_name(&racing), "Racing");
    assert_eq!(read("Racing", &racing), "Rennspiel", "the Lens's own name, as the heading reads it");
    assert_eq!(shown("Racing 2", &racing), "Racing 2", "the number Prefs::add_shelf adds to a name taken");
    assert_eq!(shelf_shown_name("Racing", &racing, None), "Racing", "before the index: as stored, as it always was");
    // The player's own name stays theirs, with none of our words swapped in.
    let mut ps2 = Lens::default();
    ps2.toggle(Facet::System, "ps2");
    let typed = shown("Racing", &ps2);
    assert_eq!(typed.replace(NAME_MARK, ""), "Racing", "typed on a PS2 shelf: not the Lens's name for it");
    assert_eq!(i18n::tr(&typed), typed, "and no table entry, pattern or device word matches it");
    // Typed on a PS2-and-Racing shelf, on a device without PS2 games, whose Lens leaves PS2 out of the name: still
    // typed (one part for two facets picked).
    let mut ps2_racing = ps2.clone();
    ps2_racing.toggle(Facet::Family, "racing");
    let elsewhere = shelf_shown_name("Racing", &ps2_racing, Some("Racing"));
    assert_eq!(elsewhere.replace(NAME_MARK, ""), "Racing");
    assert_eq!(i18n::tr(&elsewhere), elsewhere);
    assert_eq!(shown(&ix.suggest_name(&ps2_racing), &ps2_racing), ix.suggest_name(&ps2_racing), "here it is the Lens's");
    // Typed "Racing" on a Racing-or-Platformer shelf, where a device without platformers suggests "Racing": typed
    // (one word for two picks).
    let mut racing_platformer = racing.clone();
    racing_platformer.toggle(Facet::Family, "platformer");
    assert!(i18n::is_as_typed(&shelf_shown_name("Racing", &racing_platformer, Some("Racing"))));
    // Typed "Rated 4 and up" on a 5-, 4- and 2-star shelf, where a device without 2-star games suggests just that:
    // typed. The Lens's own "Rated 4 and up" for 5 and 4 stars is the Lens's on every device.
    let mut gap = Lens::default();
    for stars in ["5", "4", "2"] {
        gap.toggle(Facet::Rating, stars);
    }
    assert!(i18n::is_as_typed(&shelf_shown_name("Rated 4 and up", &gap, Some("Rated 4 and up"))));
    let mut three_up = Lens::default();
    for stars in ["5", "4", "3"] {
        three_up.toggle(Facet::Rating, stars);
    }
    assert!(i18n::is_as_typed(&shelf_shown_name("Rated 4 and up", &three_up, Some("Rated 4 and up"))), "the picks say 3 and up");
    // Cut to the name limit, a typed name still has to be the picks' own name once made whole.
    let mut long_gap = three_up.clone();
    long_gap.toggle(Facet::System, "ps2");
    long_gap.toggle(Facet::Family, "racing");
    long_gap.toggle(Facet::Family, "platformer");
    let local = "PS2 · Racing or Platformer · Rated 4 and up";
    let typed: String = local.chars().take(super::prefs::SHELF_NAME_MAX).collect();
    assert!(i18n::is_as_typed(&shelf_shown_name(&typed, &long_gap, Some(local))) || shelf_shown_name(&typed, &long_gap, Some(local)) == typed);
    assert_ne!(shelf_shown_name(&typed, &long_gap, Some(local)), local, "not made whole into another range");
    let mut four_up = Lens::default();
    four_up.toggle(Facet::Rating, "5");
    four_up.toggle(Facet::Rating, "4");
    assert_eq!(shelf_shown_name("Rated 4 and up", &four_up, Some("Rated 4 and up")), "Rated 4 and up");
    assert_eq!(i18n::tr("Rated 4 and up"), "Ab 4 Sternen");
    // Before the index the picks alone decide: the Lens's name goes to the painters as before, a name of another shape
    // stays typed.
    assert_eq!(shelf_shown_name("PS2 · Racing", &ps2_racing, None), "PS2 · Racing");
    assert!(i18n::is_as_typed(&shelf_shown_name("Racing", &ps2_racing, None)));
    assert!(i18n::is_as_typed(&shelf_shown_name("Racing", &racing_platformer, None)));
    // A game called like the Lens's name: the heading's painter keeps a game's name, the case keeps it too.
    i18n::learn_names(["Zyxwv Kart"]);
    let named = shelf_shown_name("Zyxwv Kart", &racing, Some("Zyxwv Kart"));
    assert_eq!(named.replace(NAME_MARK, ""), "Zyxwv Kart");
    assert!(i18n::is_as_typed(&named));
    assert_eq!(shown("My Road Trips", &racing), "My Road Trips", "a name the table doesn't have: as stored, no marks");
    assert_eq!(shown("Rennspiele", &racing), "Rennspiele");
    // A name of parts: the same words in another order are still the Lens's (a library that counts its genres
    // differently lists a facet's picks the other way round).
    let mut two = Lens::default();
    two.toggle(Facet::Family, "racing");
    two.toggle(Facet::Family, "platformer");
    let suggested = ix.suggest_name(&two);
    let (a, b) = suggested.split_once(" or ").expect("two picks of one facet");
    let swapped = format!("{}{} or {}", b[..1].to_uppercase(), &b[1..], a.to_lowercase());
    assert_eq!(shown(&suggested, &two), suggested);
    assert_eq!(shown(&swapped, &two), swapped, "no marks: the painters translate it as the heading always did");
    // A long name `Prefs::add_shelf` cut to its first characters reads whole, translated.
    let mut long = Lens::default();
    for system in ["ps2", "snes", "gba", "n64", "gamecube"] {
        long.toggle(Facet::System, system);
    }
    long.toggle(Facet::Family, "racing");
    long.toggle(Facet::Players, "couch-coop");
    let whole = ix.suggest_name(&long);
    assert!(whole.chars().count() > super::prefs::SHELF_NAME_MAX, "{whole}");
    let mut p = super::prefs::Prefs::default();
    let at = p.add_shelf(&whole, long.clone());
    let stored = p.shelves[at].name.clone();
    assert_ne!(stored, whole);
    assert_eq!(shown(&stored, &long), whole);
    assert!(read(&stored, &long).contains("Rennspiel"), "{}", read(&stored, &long));
    // English: the stored name, as it is.
    i18n::set(Lang::En);
    assert_eq!(read("Racing", &racing), "Racing");
    assert_eq!(read("Racing 2", &racing), "Racing 2");
}

#[test]
fn mystery_box_draws_only_unplayed_non_hidden_games_and_never_repeats_in_chain() {
    let cat = catalog(&NoFeel);
    let mut p = Player::default();
    // Mark first half of works with various played states: Playing, Completed, Dropped, or play-time evidence.
    let mut played_works = std::collections::HashSet::new();
    for (i, w) in cat.works.iter().enumerate() {
        let g = w[0] as usize;
        let path = cat.games[g].path.clone();
        match i % 5 {
            0 => {
                p.meta.entry(path.to_string_lossy().into_owned()).or_default().status = Status::Playing;
                played_works.insert(i);
            }
            1 => {
                p.meta.entry(path.to_string_lossy().into_owned()).or_default().status = Status::Completed;
                played_works.insert(i);
            }
            2 => {
                p.meta.entry(path.to_string_lossy().into_owned()).or_default().status = Status::Dropped;
                played_works.insert(i);
            }
            3 => {
                // Save/play evidence without explicit status change must STILL be excluded as played!
                p.played.insert(path);
                played_works.insert(i);
            }
            _ => {}
        }
    }
    let ix = Index::build(cat.clone(), user_state(&cat, &p));
    let offer = offer_all();
    let total_unplayed = ix.mystery_box_unplayed_count(&offer);
    assert!(total_unplayed > 0, "fixture must have unplayed works");

    // Draw the entire chain: every single pick must be strictly unplayed and never repeat!
    let mut rng = surprise::Rng::new(42);
    let mut seen_paths = Vec::new();
    let mut seen_works = std::collections::HashSet::new();
    for _ in 0..total_unplayed {
        let g = ix
            .mystery_box_pick(&mut rng, &offer, &seen_paths, &mut |_| true)
            .expect("unplayed game remains");
        let w = ix.catalog.work_of[g] as usize;
        assert!(!played_works.contains(&w), "played work {w} must never be drawn");
        assert_eq!(ix.user.games[g].status, Status::NotStarted);
        assert!(!ix.user.games[g].ever_played());
        assert!(seen_works.insert(w), "work {w} must never repeat in the same chain");
        seen_paths.push(ix.catalog.games[g].path.clone());
    }

    // Once all unplayed works have been seen: honest Miss::NoUnplayed (never sneaks in played games!).
    assert_eq!(
        ix.mystery_box_pick(&mut rng, &offer, &seen_paths, &mut |_| true),
        Err(justplay::Miss::NoUnplayed),
        "must return NoUnplayed instead of drawing played games"
    );

    // Hidden games are also strictly excluded.
    let hide_all = justplay::Offer { allowed: &|_| false, heavy: &|_| false };
    assert_eq!(
        ix.mystery_box_pick(&mut rng, &hide_all, &[], &mut |_| true),
        Err(justplay::Miss::NoGames)
    );
}

/// Games made by a rule, with several values in a facet, a value two keys name, and games a facet says nothing about.
fn made_up(n: usize) -> Index {
    let games = (0..n)
        .map(|i| {
            let mut facets = vec![(Facet::System, ["gba", "snes", "ps2"][i % 3].to_string(), String::new())];
            // Two keys, one label: the Lens lists one value.
            if i % 4 == 0 {
                facets.push((Facet::SubGenre, if i % 8 == 0 { "kart" } else { "kart-racing" }.to_string(), "Kart racing".to_string()));
            }
            if i % 5 < 3 {
                facets.push((Facet::Family, "racing".to_string(), "Racing".to_string()));
            }
            if i % 7 < 3 {
                facets.push((Facet::Family, "sports".to_string(), "Sports".to_string()));
            }
            // Every other pair of files is one game on two systems.
            let work = (i % 4 < 2).then(|| format!("w{}", i / 4));
            Features { system: facets[0].1.clone(), path: PathBuf::from(format!("/roms/{i}")), name: format!("Game {i}"), work, facets, ..Default::default() }
        })
        .collect();
    Index::build(Arc::new(Catalog::build(games, systems())), UserState::default())
}

/// What the Lens shows with exclusions, against a look at each game by itself: a game with an excluded value is out, one that says
/// nothing about it stays, and freeing one exclusion brings back as many games as its row says.
#[test]
fn an_excluded_value_takes_out_exactly_its_games() {
    let sides: [(&[(Facet, &str)], &[(Facet, &str)]); 6] = [
        (&[], &[(Facet::Family, "sports")]),
        (&[], &[(Facet::Family, "sports"), (Facet::Family, "racing"), (Facet::SubGenre, "kart")]),
        (&[(Facet::System, "gba")], &[(Facet::Family, "sports")]),
        (&[(Facet::Family, "racing")], &[(Facet::SubGenre, "kart-racing"), (Facet::System, "ps2")]),
        (&[(Facet::System, "gba"), (Facet::System, "snes")], &[(Facet::System, "ps2")]),
        // Nobody here has it, whether it is picked or excluded.
        (&[], &[(Facet::Family, "nobody-has-it")]),
    ];
    for n in [0, 63, 64, 65, 400] {
        let ix = made_up(n);
        for (picks, excluded) in sides {
            let mut lens = Lens::default();
            picks.iter().for_each(|(f, k)| lens.set(ix.facet(*f), k, Mark::Included));
            excluded.iter().for_each(|(f, k)| lens.set(ix.facet(*f), k, Mark::Excluded));
            let reads = |k: &str| k.replace("kart-racing", "kart");
            let has = |g: usize, f: Facet, k: &str| ix.game(g).facets.iter().any(|x| x.0 == f && reads(&x.1) == reads(k));
            let shown = |lens_out: &[(Facet, &str)]| -> Vec<usize> {
                let of = |f: Facet| picks.iter().filter(move |p| p.0 == f);
                let picked = |g: usize| [Facet::System, Facet::Family].iter().all(|f| of(*f).next().is_none() || of(*f).any(|(f, k)| has(g, *f, k)));
                (0..n).filter(|&g| picked(g) && !lens_out.iter().any(|(f, k)| has(g, *f, k))).collect()
            };
            let masks = ix.masks(&Marks::of(&lens, &ix));
            assert_eq!(masks.games.ones().collect::<Vec<_>>(), shown(excluded), "{n} games: {picks:?} without {excluded:?}");
            for (i, (f, k)) in excluded.iter().enumerate() {
                let Some(at) = ix.facet(*f).position(k) else { continue };
                let mut rest = excluded.to_vec();
                rest.remove(i);
                let mut freed = lens.clone();
                freed.set(ix.facet(*f), k, Mark::Off);
                assert_eq!(ix.matches(&freed).ones().collect::<Vec<_>>(), shown(&rest));
                for merge in [false, true] {
                    let more = ix.comes_back(&masks, *f, at, merge);
                    assert_eq!(ix.count(&masks.games, merge) + more, ix.count(&ix.matches(&freed), merge), "{n} games, {k} free again, merge {merge}");
                }
            }
        }
    }
}

/// A value two keys name has one mark, whichever key set it, and both lists let go of it; what this library doesn't know stays.
#[test]
fn a_value_has_one_mark_under_all_its_keys() {
    let ix = made_up(64);
    let kart = ix.facet(Facet::SubGenre);
    let at = kart.position("kart").unwrap();
    assert_eq!(kart.position("kart-racing"), Some(at));
    // By hand in the file: picked under one key, excluded under the other. The exclusion counts.
    let id = Facet::SubGenre.id();
    let mut lens: Lens = serde_json::from_value(serde_json::json!({"picks": {id: ["kart"]}, "exclude": {id: ["kart-racing", "z"]}})).unwrap();
    assert_eq!(Marks::of(&lens, &ix).mark(Facet::SubGenre, at), Mark::Excluded);
    let without = ix.matches(&lens);
    lens.set(kart, "kart", Mark::Off);
    assert_eq!(Marks::of(&lens, &ix).mark(Facet::SubGenre, at), Mark::Off, "no hidden pick comes back");
    assert!(ix.matches(&lens).count() >= without.count());
    assert_eq!(lens.excluded_keys(Facet::SubGenre), ["z"], "a value of another library stays");
    for (key, mark) in [("kart-racing", Mark::Included), ("kart", Mark::Excluded), ("kart-racing", Mark::Excluded), ("kart", Mark::Included)] {
        lens.set(kart, key, mark);
        assert_eq!(Marks::of(&lens, &ix).mark(Facet::SubGenre, at), mark);
        assert_eq!(lens.keys(Facet::SubGenre).len() + lens.excluded_keys(Facet::SubGenre).len(), 2, "that one and this one");
    }
    // Y and Y held take the exclusions too, and a Lens with nothing but exclusions is not empty.
    lens.clear_all();
    assert!(lens.is_empty());
    lens.set(kart, "kart", Mark::Excluded);
    assert!(!lens.is_empty() && lens.excludes());
    lens.clear(Facet::SubGenre);
    assert!(lens.is_empty() && lens == Lens::default());
}

/// A shelf with exclusions gets a name that says them, one part each, and says it in the interface's language; a name the player
/// typed stays theirs.
#[test]
fn a_name_says_what_is_excluded_in_the_interfaces_language() {
    use super::lens::shelf_shown_name;
    use crate::i18n::{self, Lang};
    let ix = index(&CuratorDbFeel);
    let of = |picks: &[(Facet, &str)], not: &[(Facet, &str)]| {
        let mut lens = Lens::default();
        picks.iter().for_each(|(f, k)| lens.set(ix.facet(*f), k, Mark::Included));
        not.iter().for_each(|(f, k)| lens.set(ix.facet(*f), k, Mark::Excluded));
        lens
    };
    let _language = i18n::for_this_thread(Lang::De);
    Lang::De.table().expect("the German table");
    for (picks, not, english, german) in [
        (&[(Facet::System, "gba")][..], &[(Facet::Family, "racing"), (Facet::Family, "platformer")][..], None, None),
        (&[(Facet::System, "ps2"), (Facet::System, "snes")], &[(Facet::Family, "racing")], Some("PS2 or SNES · not racing"), Some("PS2 oder SNES · nicht Rennspiel")),
        (&[], &[(Facet::System, "gba")], Some("Not GBA"), Some("Nicht GBA")),
        (&[(Facet::System, "gba"), (Facet::Family, "racing")], &[(Facet::System, "snes"), (Facet::Status, "not_started")], Some("GBA · Racing · not SNES …"), Some("GBA · Rennspiel · nicht SNES …")),
        (&[], &[(Facet::Length, "length-short"), (Facet::Length, "length-medium")], Some("Not under 15 hours"), Some("Nicht unter 15 Stunden")),
        (&[], &[(Facet::Status, "not_started")], Some("Started"), Some("Angefangen")),
        (&[(Facet::Family, "racing")], &[(Facet::Played, "never"), (Facet::Rating, "unrated")], Some("Racing · rated · already played"), Some("Rennspiel · bewertet · schon gespielt")),
    ] {
        let lens = of(picks, not);
        let name = ix.suggest_name(&lens);
        if let (Some(english), Some(german)) = (english, german) {
            assert_eq!(name.to_lowercase(), english.to_lowercase());
            assert_eq!(i18n::tr(&name), german);
        } else {
            assert_eq!(name.matches(" · not ").count(), 2, "one part for each: {name}");
        }
        // The shelf reads as the Lens's own name; the same words typed on another shelf stay as typed.
        assert_eq!(shelf_shown_name(&name, &lens, Some(&name)), name);
        assert!(i18n::is_as_typed(&shelf_shown_name(&name, &of(&[(Facet::Mood, "cosy")], &[(Facet::System, "n64")]), None)), "{name}");
    }
    assert_eq!(ix.picks_line(&of(&[(Facet::System, "gba")], &[(Facet::System, "snes")]), Facet::System), "GBA, not SNES");
    // Whatever is excluded, nothing of the name stays English.
    let mut english = Vec::new();
    for facet in ix.shown_facets() {
        for v in &ix.facet(facet).values {
            // Racing can't be picked and excluded; the real short names of these two systems are GB and GBC.
            if v.key == "racing" || v.short.starts_with("Game Boy") {
                continue;
            }
            let name = ix.suggest_name(&of(&[(Facet::Family, "racing")], &[(facet, &v.key)]));
            let read = i18n::tr(&name);
            if read.contains(" not ") || !read.starts_with("Rennspiel") {
                english.push(format!("{name} -> {read}"));
            }
        }
    }
    assert_eq!(english, Vec::<String>::new());
}

/// A value with an "or" of its own is one word of a shelf's name, and every short name a console can have is known: the plate
/// says both in German.
#[test]
fn a_lens_name_with_an_or_within_or_a_regional_console_reads_in_german() {
    use super::lens::shelf_shown_name;
    use crate::i18n::{self, Lang};
    let ix = index(&CuratorDbFeel);
    let _language = i18n::for_this_thread(Lang::De);
    Lang::De.table().expect("the German table");
    for (picks, not, english, german) in [
        (&[(Facet::Players, "multi")][..], &[(Facet::System, "gba")][..], "Two or more · not GBA", "Zwei oder mehr · nicht GBA"),
        (&[(Facet::Setting, "licensed")], &[], "Film or tv tie-in", "Film- oder TV-Lizenz"),
    ] {
        let mut lens = Lens::default();
        picks.iter().for_each(|(f, k)| lens.set(ix.facet(*f), k, Mark::Included));
        not.iter().for_each(|(f, k)| lens.set(ix.facet(*f), k, Mark::Excluded));
        assert_eq!(ix.suggest_name(&lens), english);
        // Also where the library is not read yet, or has other games.
        for suggested in [Some(english), None] {
            assert_eq!(i18n::tr(&shelf_shown_name(english, &lens, suggested)), german, "{suggested:?}");
        }
    }
    assert_eq!(i18n::tr("Not Mega-CD"), "Nicht Mega-CD");
    let regional = crate::region_pairs::PAIRS.iter().flat_map(|p| p.names).map(|n| n.short);
    for short in crate::systems::SYSTEMS.iter().filter_map(|s| s.short).chain(regional) {
        assert_eq!(i18n::tr(&format!("Racing · not {short}")), format!("Rennspiel · nicht {short}"));
        assert_eq!(i18n::tr(&format!("Not {short}")), format!("Nicht {short}"));
    }
}

/// A key press on the Lens goes over the filters twice at most, however many there are.
#[test]
fn a_look_at_the_lens_goes_over_the_filters_twice_at_most() {
    let ix = made_up(400);
    let mut lens = Lens::default();
    for (f, k, mark) in [(Facet::System, "gba", Mark::Included), (Facet::System, "snes", Mark::Included), (Facet::Family, "sports", Mark::Excluded), (Facet::SubGenre, "kart", Mark::Excluded)] {
        lens.set(ix.facet(f), k, mark);
    }
    let page = crate::curator_page::LensPage::new(lens, None);
    let before = lens::MASK_PASSES.get();
    let view = page.view(&ix);
    assert!(!view.masks.games.is_empty() && lens::MASK_PASSES.get() - before <= 2);
}
