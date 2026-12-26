use super::*;
use crate::testutil::TestDir;

fn fixture() -> Facts {
    parse(&std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/screenscraper/jeuInfos-facts.json")).unwrap())
}

#[test]
fn an_answer_gives_the_description_in_our_languages_the_main_genre_and_clean_text() {
    let f = fixture();
    let langs: Vec<&str> = f.synopsis.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(langs, ["en", "de", "fr"], "only the languages pocket-ui speaks");
    assert_eq!(f.text_in("en"), Some("Run the old farm. Plant, harvest and raise a family. The \"best\" part: any way you want!"), "entities decoded, line breaks one space");
    assert_eq!(f.genre_in("de"), Some("Simulation"), "the main genre, not the first one listed");
    assert_eq!(f.genre_in("es"), Some("Simulación"));
    assert_eq!(f.players, "1-4");
    assert_eq!((f.developer.as_str(), f.publisher.as_str()), ("Field Works", "Barn & Co"));
    assert_eq!(f.rating, Some(18));
    assert_eq!(f.released.len(), 4);
}

#[test]
fn the_description_comes_in_the_players_language_else_in_english() {
    let f = fixture();
    assert!(f.text_in("de").unwrap().starts_with("Bewirtschafte"));
    assert!(f.text_in("fr").unwrap().starts_with("Reprends"));
    for lang in ["ko", "ja", "zh", "vi", "it", "pt"] {
        assert!(f.text_in(lang).unwrap().starts_with("Run the old farm"), "{lang}: English when ScreenScraper has none in it");
    }
}

#[test]
fn the_year_is_the_roms_regions_and_differing_years_are_named_per_region() {
    let f = fixture();
    assert_eq!(f.year_for("Farm Days (Europe)"), Some(2004));
    assert_eq!(f.year_for("Farm Days (USA)"), Some(2003));
    assert_eq!(f.year_for("Farm Days (Japan)"), Some(2003));
    assert_eq!(f.year_for("Farm Days"), Some(2003), "no tag: world, then the US");
    assert_eq!(f.released_line().as_deref(), Some("JP/US 2003 · EU/FR 2004"));
    let same = Facts { released: vec![("us".into(), 1991), ("eu".into(), 1991)], ..Facts::default() };
    assert_eq!(same.released_line(), None, "one year everywhere: the Year says it");
}

#[test]
fn an_empty_card_gets_every_fact_and_the_text_with_its_source() {
    let mut d = CardData::default();
    assert!(fill_card(&mut d, &fixture(), "de", "Farm Days (Europe)", &[]));
    assert_eq!(d.year, Some(2004));
    assert_eq!(d.players.as_deref(), Some("1-4 players"));
    let facts: Vec<(&str, &str)> = d.facts.iter().map(|(k, v)| (*k, v.as_str())).collect();
    assert_eq!(facts, [("Released", "JP/US 2003 · EU/FR 2004"), ("Developer", "Field Works"), ("Publisher", "Barn & Co"), ("Genre", "Simulation"), ("Community rating", "18 of 20 on ScreenScraper")]);
    assert_eq!(d.scores, None, "named apart from reviews and from the player's own rating");
    assert!(matches!(&d.summary, Summary::ScreenScraper(t) if t.starts_with("Bewirtschafte")));
    assert_eq!(d.summary.note().as_deref(), Some("Text: ScreenScraper.fr, CC BY-NC-SA 4.0"), "the source is named under the text");
    assert!(d.from_screenscraper, "the card names ScreenScraper under the facts");
    assert_eq!(crate::game_card_model::SCREENSCRAPER_CREDIT, crate::screenscraper::CREDIT, "one credit line, the settings row's");
    assert!(!fill_card(&mut d, &fixture(), "de", "Farm Days (Europe)", &[]), "a second time changes nothing (no fact twice)");
}

#[test]
fn what_the_card_has_stays_and_the_players_own_gamelist_text_too() {
    let mut d = CardData {
        year: Some(2001),
        players: Some("2 players".into()),
        facts: vec![("Developer", "Our Developer".into()), ("Genre", "Farming".into())],
        scores: Some("4 of 5 in EmulationStation".into()),
        summary: Summary::Gamelist("The player's own text.".into()),
        ..CardData::default()
    };
    fill_card(&mut d, &fixture(), "de", "Farm Days (Europe)", &[]);
    assert_eq!(d.year, Some(2001));
    assert_eq!(d.players.as_deref(), Some("2 players"));
    assert_eq!(d.scores.as_deref(), Some("4 of 5 in EmulationStation"));
    assert_eq!(d.summary, Summary::Gamelist("The player's own text.".into()));
    let get = |k: &str| d.facts.iter().find(|(l, _)| *l == k).map(|(_, v)| v.clone());
    assert_eq!(get("Developer").as_deref(), Some("Our Developer"), "never overwritten");
    assert_eq!(get("Genre").as_deref(), Some("Farming"), "never overwritten");
    assert_eq!(get("Publisher").as_deref(), Some("Barn & Co"), "what was missing is added");
    assert_eq!(get("Community rating"), None, "reviews known: no second rating");
}

#[test]
fn the_text_in_the_players_language_comes_before_wikipedias_english_one() {
    for before in [Summary::Wikipedia { text: "English lead.".into(), title: "Farm Days".into() }, Summary::Loading, Summary::Unavailable("offline".into()), Summary::Romm("RomM's.".into()), Summary::None] {
        let mut d = CardData { summary: before.clone(), ..CardData::default() };
        fill_card(&mut d, &fixture(), "de", "Farm Days", &[]);
        assert!(matches!(&d.summary, Summary::ScreenScraper(t) if t.starts_with("Bewirtschafte")), "{before:?}");
    }
    // Without any description from ScreenScraper the card keeps what it has.
    let none = Facts { developer: "Field Works".into(), ..Facts::default() };
    let mut d = CardData { summary: Summary::Wikipedia { text: "English lead.".into(), title: "Farm Days".into() }, ..CardData::default() };
    fill_card(&mut d, &none, "de", "Farm Days", &[]);
    assert!(matches!(d.summary, Summary::Wikipedia { .. }));
}

#[test]
fn facts_are_kept_per_game_and_a_broken_or_missing_file_is_no_facts() {
    let dir = TestDir::new("screenscraper-facts");
    let rom = Path::new("/roms/gba/Farm Days (Europe).gba");
    assert_eq!(load(&dir, "gba", rom), None, "never asked");
    save(&dir, "gba", rom, &Facts::default());
    assert!(!file(&dir, "gba", rom).exists(), "an answer without facts keeps no file");
    save(&dir, "gba", rom, &fixture());
    assert_eq!(load(&dir, "gba", rom), Some(fixture()));
    assert_eq!(load(&dir, "snes", rom), None, "another system's game of the same name");
    std::fs::write(file(&dir, "gba", rom), b"{\"synopsis\": [[\"en\", \"cut off").unwrap();
    assert_eq!(load(&dir, "gba", rom), None, "a broken file is no facts, no panic");
}

#[test]
fn an_error_page_or_a_game_without_facts_gives_none() {
    assert!(parse(b"Erreur : Jeu non trouve !").is_empty());
    assert!(parse(br#"{"response":{"jeu":{"id":"1","joueurs":{"text":"many"},"note":{"text":"0"},"dates":[{"region":"us","text":"19xx"}]}}}"#).is_empty(), "a word for players, a 0 rating and a broken date are no facts");
    assert!(parse(&std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/screenscraper/jeuInfos-found.json")).unwrap()).is_empty());
}

#[test]
fn a_long_description_ends_after_a_whole_sentence() {
    let long = format!(r#"{{"response":{{"jeu":{{"synopsis":[{{"langue":"en","text":"{}"}}]}}}}}}"#, "A sentence of the game. ".repeat(400));
    let f = parse(long.as_bytes());
    let t = f.text_in("en").unwrap();
    assert!(t.chars().count() <= MAX_TEXT && t.ends_with('.'), "{} chars", t.chars().count());
}

#[test]
fn our_english_genre_reads_in_the_players_language_and_the_players_own_stays() {
    // pocket-ui's offline list says it in English (Wikidata); ScreenScraper has it in German.
    let ours = vec![("Genre", "Simulation game".to_string()), ("Developer", "Field Works".to_string())];
    let mut d = CardData { facts: ours.clone(), ..CardData::default() };
    fill_card(&mut d, &fixture(), "de", "Farm Days", &ours);
    assert!(d.facts.contains(&("Genre", "Simulation".into())), "{:?}", d.facts);
    assert_eq!(d.facts.iter().filter(|(l, _)| *l == "Genre").count(), 1);
    // English, or a language ScreenScraper has no genre in: ours stays.
    for lang in ["en", "ko"] {
        let mut d = CardData { facts: ours.clone(), ..CardData::default() };
        fill_card(&mut d, &fixture(), lang, "Farm Days", &ours);
        assert!(d.facts.contains(&("Genre", "Simulation game".into())), "{lang}");
    }
    // The player's gamelist genre (not in ours) is never replaced.
    let mut d = CardData { facts: vec![("Genre", "Landwirtschaft".into())], ..CardData::default() };
    fill_card(&mut d, &fixture(), "de", "Farm Days", &ours);
    assert!(d.facts.contains(&("Genre", "Landwirtschaft".into())));
}

/// A later answer that says less takes nothing away; what it says is taken.
#[test]
fn facts_a_later_answer_lacks_stay() {
    let t = crate::testutil::TestDir::new("facts-add");
    let rom = Path::new("/roms/psx/Game.bin");
    let old = Facts { synopsis: vec![("en".into(), "Old text.".into())], players: "1-2".into(), rating: Some(12), ..Facts::default() };
    save(&t, "psx", rom, &old);
    add(&t, "psx", rom, Facts { players: "1-4".into(), developer: "Studio".into(), ..Facts::default() });
    assert_eq!(load(&t, "psx", rom), Some(Facts { players: "1-4".into(), developer: "Studio".into(), ..old }));
}

/// A text and a genre are kept per language and a year per region: an answer in one language, for one region, renews that
/// one and leaves the others.
#[test]
fn facts_in_other_languages_and_regions_stay() {
    let t = crate::testutil::TestDir::new("facts-add-lang");
    let rom = Path::new("/roms/psx/Game (Europe).bin");
    let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> { list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() };
    save(&t, "psx", rom, &Facts {
        synopsis: pairs(&[("en", "Old."), ("de", "Alt.")]),
        genre: pairs(&[("en", "Racing"), ("de", "Rennspiel")]),
        released: vec![("us".into(), 1990), ("eu".into(), 1999)],
        ..Facts::default()
    });
    add(&t, "psx", rom, Facts {
        synopsis: pairs(&[("en", "New.")]),
        genre: pairs(&[("en", "Race"), ("fr", "Course")]),
        released: vec![("us".into(), 1998), ("jp".into(), 1997)],
        ..Facts::default()
    });
    let f = load(&t, "psx", rom).unwrap();
    assert_eq!(["en", "de"].map(|l| f.text_in(l)), [Some("New."), Some("Alt.")]);
    assert_eq!(["en", "de", "fr"].map(|l| f.genre_in(l)), [Some("Race"), Some("Rennspiel"), Some("Course")]);
    assert_eq!(f.released_line().as_deref(), Some("JP 1997 · US 1998 · EU 1999"));
    assert_eq!((f.synopsis.len(), f.genre.len(), f.released.len()), (2, 3, 3), "nothing twice: {f:?}");
}

/// Facts that are there but can't be read stay byte for byte: nothing is added to a file nobody could look into. Only
/// where there is no file does an answer start one.
#[test]
fn facts_that_cant_be_read_are_never_written_over() {
    let t = TestDir::new("facts-unread");
    let rom = Path::new("/roms/psx/Game.bin");
    let new = || Facts { synopsis: vec![("en".into(), "New.".into())], ..Facts::default() };
    let path = file(&t, "psx", rom);

    // The job lost the card to a game: a missing file is no reason to write either, the job may not even look.
    crate::background_io::after_launch_request(|| add(&t, "psx", rom, new()));
    assert!(!path.exists());
    add(&t, "psx", rom, new());
    assert_eq!(load(&t, "psx", rom), Some(new()), "no file yet: the answer starts it");

    save(&t, "psx", rom, &fixture());
    let known = std::fs::read(&path).unwrap();
    crate::background_io::after_launch_request(|| add(&t, "psx", rom, new()));
    assert_eq!(std::fs::read(&path).unwrap(), known, "a game took the card");

    for broken in [&known[..known.len() / 2], b"\xff\xfe".as_slice(), b""] {
        std::fs::write(&path, broken).unwrap();
        add(&t, "psx", rom, new());
        assert_eq!(std::fs::read(&path).unwrap(), broken, "a broken file");
    }
}

/// A language or a region an answer names twice, in whatever letters, is kept once, with the first one that says something;
/// a file that already has one twice is put right by the next answer.
#[test]
fn a_language_or_region_named_twice_is_kept_once() {
    let twice = br#"{"response":{"jeu":{
        "synopsis":[{"langue":"en","text":" "},{"langue":"EN","text":"First."},{"langue":"en","text":"Second."},{"langue":"fr","text":"Un."}],
        "genres":[{"principale":"1","noms":[{"langue":"EN","text":"Race"},{"langue":"en","text":"Racing"}]}],
        "dates":[{"region":"US","text":"1998-10-21"},{"region":"us","text":"1999"},{"region":"eu","text":"1999"}]}}}"#;
    let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> { list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() };
    let f = parse(twice);
    assert_eq!(f.synopsis, pairs(&[("en", "First."), ("fr", "Un.")]));
    assert_eq!(f.genre, pairs(&[("en", "Race")]));
    assert_eq!(f.released, [("us".to_string(), 1998), ("eu".to_string(), 1999)]);

    let t = TestDir::new("facts-twice");
    let rom = Path::new("/roms/psx/Game.bin");
    save(&t, "psx", rom, &Facts {
        synopsis: pairs(&[("it", "Uno."), ("it", "Due."), ("en", "Old."), ("en", "Older.")]),
        released: vec![("jp".into(), 1997), ("jp".into(), 1996)],
        ..Facts::default()
    });
    add(&t, "psx", rom, f);
    let f = load(&t, "psx", rom).unwrap();
    assert_eq!(f.synopsis, pairs(&[("en", "First."), ("fr", "Un."), ("it", "Uno.")]));
    assert_eq!(f.released, [("us".to_string(), 1998), ("eu".to_string(), 1999), ("jp".to_string(), 1997)]);
}
