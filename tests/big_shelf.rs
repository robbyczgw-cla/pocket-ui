//! The Easy look ("Big" in the code) as a player meets it: the real program paints each state, and the words on the
//! screen say what is there (docs/BIG-SHELF.md). The moves are `pocket_ui::big_shelf`'s tests.

use std::path::Path;
use std::process::Command;

include!("common/root.rs");

struct Stub(std::process::Child);

impl Drop for Stub {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Card {
    dir: tempfile::TempDir,
    _stub: Option<Stub>,
}

struct Shown {
    stdout: String,
    words: String,
}

impl Card {
    fn new() -> Card {
        // A short path: the stub's socket has to fit.
        let dir = tempfile::Builder::new().prefix("pui-big-").tempdir().unwrap();
        let script = format!("{ROOT}/scripts/curator-fake-library.py");
        let status = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).args(["-I", &script, dir.path().to_str().unwrap(), "dark"]).stdout(std::process::Stdio::null()).status().unwrap();
        assert!(status.success());
        let stub = (cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_none_or(|w| w.is_empty())).then(|| {
            let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), dir.path().join("wl").to_str().unwrap()]).spawn().unwrap();
            test_clock::wait_for(|| dir.path().join("wl").exists(), std::time::Duration::from_secs(2), "Wayland stub listening");
            Stub(child)
        });
        Card { dir, _stub: stub }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn show_at(&self, state: &str, size: &str, text: &str, lang: &str) -> Shown {
        self.show_with(state, size, text, lang, &[])
    }

    /// Every string painted with its place (`nav_probe`): (x0, y0, x1, y1, the string).
    fn show_placed(&self, state: &str, size: &str, text: &str, lang: &str) -> (Shown, Vec<(i32, i32, i32, i32, String)>) {
        let probe = self.path().join("placed.tsv");
        let _ = std::fs::remove_file(&probe);
        let shown = self.show_with(state, size, text, lang, &[("POCKETUI_NAV_PROBE", &probe)]);
        let placed = std::fs::read_to_string(&probe).unwrap_or_default().lines().filter_map(|l| {
            let mut p = l.splitn(5, '\t');
            Some((p.next()?.parse().ok()?, p.next()?.parse().ok()?, p.next()?.parse().ok()?, p.next()?.parse().ok()?, p.next()?.to_string()))
        }).collect();
        (shown, placed)
    }

    fn show_with(&self, state: &str, size: &str, text: &str, lang: &str, env: &[(&str, &Path)]) -> Shown {
        let tmp = self.path();
        let (png, words) = (tmp.join("shot.png"), tmp.join("words.tsv"));
        let _ = std::fs::remove_file(&words);
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        if tmp.join("wl").exists() {
            cmd.env("WAYLAND_DISPLAY", tmp.join("wl"));
        }
        let out = cmd
            .args(["--snapshot", state, png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_LANG", lang)
            // A file there: the games route to pocket-core, as on a device.
            .env("POCKETUI_HOST_BIN", "/bin/sh")
            .env("POCKETUI_VISIBLE_TEXT", &words)
            .env("POCKETUI_SNAPSHOT_SIZE", size)
            .env("POCKETUI_TEXT_SIZE", text)
            .env("POCKETUI_DATA", tmp.join("data"))
            .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
            .envs(env.iter().copied())
            .output()
            .unwrap();
        assert!(out.status.success() && png.exists(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
        Shown { stdout: String::from_utf8_lossy(&out.stdout).into_owned(), words: std::fs::read_to_string(words).unwrap_or_default() }
    }

    fn show(&self, state: &str) -> Shown {
        self.show_at(state, "640x480", "normal", "en")
    }

    /// A card with exactly these games: `n` of them over `systems` systems, nothing played, nothing starred.
    fn with_games(n: usize, systems: &[&str]) -> Card {
        let card = Card::new();
        let roms = card.path().join("roms");
        std::fs::remove_dir_all(&roms).unwrap();
        for system in systems {
            std::fs::create_dir_all(roms.join(system)).unwrap();
        }
        for i in 0..n {
            let system = systems[i % systems.len()];
            let ext = if system == "gba" { "gba" } else { "sfc" };
            std::fs::write(roms.join(system).join(format!("Test Game {i:02}.{ext}")), b"x").unwrap();
        }
        std::fs::write(card.path().join("data/recents.json"), "[]").unwrap();
        std::fs::write(card.path().join("data/favorites.json"), "[]").unwrap();
        card
    }

    fn play(&self, system: &str, name: &str, file: &str) {
        let path = self.path().join("roms").join(system).join(file);
        let recents = serde_json::json!([{"system": system, "name": name, "path": path, "last_played": 1_790_000_000u64, "play_secs": 600}]);
        std::fs::write(self.path().join("data/recents.json"), recents.to_string()).unwrap();
    }
}

fn games_shown(stdout: &str) -> usize {
    let at = stdout.find("games=").expect("the state says how many games") + "games=".len();
    stdout[at..].split_whitespace().next().unwrap().parse().unwrap()
}

/// Easy's start on a big card: an RG35XX Plus with 1432 games stayed black until the launcher's 45-second guard restarted
/// it, again and again, because the list of games with a moment looked up every game's twins by parsing es_systems.cfg
/// and listing the card's ROM folders anew, game by game, before the first frame (which now also waits for the list,
/// `big_moments_refresh`). With 3,000 games, five of them with a hidden copy of the same name (the one case that needs
/// the sources), the list reads them exactly once.
#[test]
fn easy_starts_on_a_card_with_three_thousand_games_without_reading_the_sources_per_game() {
    let card = Card::with_games(3000, &["gba", "snes"]);
    let mut hidden = serde_json::Map::new();
    for i in 0..5 {
        let twin = card.path().join("roms/gba").join(format!("Test Game {:02}.zip", i * 2));
        std::fs::write(&twin, b"x").unwrap();
        hidden.insert(twin.to_string_lossy().into_owned(), serde_json::json!({"hidden": true}));
    }
    std::fs::write(card.path().join("data/library.json"), serde_json::json!({"version": 2, "games": hidden}).to_string()).unwrap();
    let started = std::time::Instant::now();
    let shelf = card.show("big-shelf");
    let took = started.elapsed();
    let line = shelf.stdout.lines().find(|l| l.starts_with("easy: moment list of ")).unwrap_or_else(|| panic!("no moment list: {}", shelf.stdout));
    let reads: usize = line.rsplit(", ").next().and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse().ok()).unwrap_or_else(|| panic!("{line}"));
    // The five with a hidden copy may stay out (their states are shared); every other game is on the list.
    let listed: usize = line.trim_start_matches("easy: moment list of ").split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(0);
    assert!((2995..=3000).contains(&listed), "{line}");
    assert_eq!(reads, 1, "the sources are read once for the whole list, not per game with a hidden twin: {line}");
    assert!(took < std::time::Duration::from_secs(20), "Easy painted its shelf after {took:?}: {line}");
    assert!(shelf.words.contains("Test Game"), "the shelf is painted: {}", shelf.words);
}

#[test]
fn zero_one_three_twenty_and_twenty_one_games() {
    let empty = Card::with_games(0, &["gba"]);
    assert!(empty.show("big-shelf").words.contains("No games yet"));
    for (n, systems) in [(1, vec!["gba"]), (3, vec!["gba"]), (3, vec!["gba", "snes"]), (20, vec!["gba", "snes"]), (21, vec!["gba", "snes"]), (21, vec!["gba"])] {
        let card = Card::with_games(n, &systems);
        let shelf = card.show("big-shelf");
        assert_eq!(games_shown(&shelf.stdout), n);
        let w = &shelf.words;
        // Easy shows four hints: A, SELECT Search, HOME and START; Details, Favourite and the jump are in the tour and the
        // manual.
        assert!(w.contains("Test Game") && w.contains("Search") && w.contains("Settings") && w.contains("Quick settings"), "{n}: {w}");
        assert!(!w.contains("Details") && !w.contains("Favourite") && !w.contains("Systems"), "{n}: four hints at most: {w}");
        assert_eq!(w.contains(&format!("1 of {n}")), n > 1, "the place is always there, except with one game: {w}");
        assert!(w.contains("Game Boy Advance") || w.contains("Super Nintendo"), "the game's system in the top line: {w}");
        assert!(!w.contains("Recently played") && !w.contains("Keep playing"), "{w}");
    }
}

#[test]
fn it_opens_on_the_game_played_last_and_playing_moves_nothing() {
    let card = Card::with_games(6, &["gba", "snes"]);
    let before = card.show("big-shelf:3").words;
    card.play("snes", "Test Game 03", "Test Game 03.sfc");
    let opens = card.show("big-shelf").words;
    assert!(opens.contains("Test Game 03") && opens.contains("Super Nintendo"), "{opens}");
    // Also when it is the saved look, through the start's own first list (seen on a device: the first game).
    let file = card.path().join("data/settings.json");
    let mut settings: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    settings["theme"] = serde_json::json!("big");
    std::fs::write(&file, settings.to_string()).unwrap();
    let opens = card.show("big-shelf").words;
    assert!(opens.contains("Test Game 03"), "{opens}");
    let after = card.show("big-shelf:3").words;
    let title = |w: &str| w.lines().find(|l| l.contains("Test Game")).map(str::to_string);
    assert_eq!(title(&before), title(&after), "the same game in the same place");
}

#[test]
fn favourites_stand_first_with_no_number_and_the_systems_count_in_their_order() {
    let card = Card::with_games(4, &["gba", "snes"]);
    let path = card.path().join("roms/snes/Test Game 03.sfc");
    let favourites = serde_json::json!([{"system": "snes", "name": "Test Game 03", "path": path}]);
    std::fs::write(card.path().join("data/favorites.json"), favourites.to_string()).unwrap();
    let front = card.show("big-shelf:0");
    assert_eq!(games_shown(&front.stdout), 5, "the favourite in front, and on its system: {}", front.stdout);
    assert!(front.words.contains("Test Game 03") && front.words.contains("Favourites"), "{}", front.words);
    assert!(!front.words.contains(" of "), "no place in the count there: {}", front.words);
    // The last place is the last number, not the favourite's 1 again.
    let last = card.show("big-shelf:4");
    assert!(last.words.contains("Test Game 03") && last.words.contains("4 of 4") && !last.words.contains("Favourites"), "{}", last.words);
    let first = card.show("big-shelf:1");
    assert!(first.words.contains("1 of 4"), "{}", first.words);
}

#[test]
fn resume_only_where_a_moment_is_kept() {
    let card = Card::with_games(3, &["gba"]);
    card.play("gba", "Test Game 00", "Test Game 00.gba");
    let shelf = card.show("big-shelf");
    assert!(shelf.words.contains("Play") && !shelf.words.contains("Continue"), "played before, no moment: {}", shelf.words);
    let frozen = card.show("big-frozen");
    assert!(frozen.words.contains("Continue"), "{}", frozen.words);
    let kids = card.show("kids-shelf");
    assert!(!kids.words.contains("Continue"), "Kids Mode's words stay: {}", kids.words);
}

/// First try on a device: the case that stands open "sometimes" was read as a bug. One line says what open means, the first
/// time one is on screen, once ever, in every language, never in Kids Mode.
#[test]
fn an_open_case_is_explained_once_ever_and_not_to_a_child() {
    let card = Card::with_games(3, &["gba"]);
    card.play("gba", "Test Game 00", "Test Game 00.gba");
    let line = [("en", "Open means your moment is waiting"), ("de", "Offen heißt: Dein Moment wartet"), ("es", "Abierta significa que tu momento te espera")];
    for (lang, said) in line {
        let open = card.show_at("big-frozen", "640x480", "normal", lang);
        assert!(open.words.contains(said), "{lang}: {}", open.words);
        let closed = card.show_at("big-shelf", "640x480", "normal", lang);
        assert!(!closed.words.contains(said), "{lang}: a closed case needs no words: {}", closed.words);
    }
    // At 1920x1080 and with large text it still fits.
    for (size, text) in [("1920x1080", "normal"), ("640x480", "large")] {
        let open = card.show_at("big-frozen", size, text, "de");
        assert!(open.words.contains("Offen heißt: Dein Moment wartet"), "{size} {text}: {}", open.words);
    }
    let kids = card.show("kids-shelf");
    assert!(!kids.words.contains("Open means"), "{}", kids.words);
    // Told once: the setting is kept and the line stays away.
    let file = card.path().join("data/settings.json");
    let mut settings: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap_or_else(|_| b"{}".to_vec())).unwrap();
    settings["open_case_told"] = serde_json::json!(true);
    std::fs::write(&file, settings.to_string()).unwrap();
    let again = card.show("big-frozen");
    assert!(again.words.contains("Continue") && !again.words.contains("Open means"), "{}", again.words);
}

/// Under the name: system · year · players, a line of what the game is, time and last played; a line with nothing
/// known is left out, and the open-case line stays under them.
#[test]
fn the_info_under_the_name_shows_what_is_known_and_leaves_out_the_rest() {
    let card = Card::new();
    for (size, text) in [("640x480", "normal"), ("1024x768", "normal"), ("1240x1080", "normal"), ("1920x1080", "normal"), ("640x480", "large")] {
        let shown = card.show_at("big-frozen", size, text, "en");
        let w = &shown.words;
        for part in ["Gran Turismo 4", "PlayStation 2", "2004", "1 player or more", "A 2004 racing game", "Played 30 h 00 min", "2 h ago", "Open means your moment is waiting"] {
            assert!(w.contains(part), "{size} {text}: {part}: {w}");
        }
    }
    let de = card.show_at("big-frozen", "640x480", "normal", "de").words;
    for part in ["PlayStation 2", "2004", "Rennspiel", "Gespielt 30 h 00 min", "vor 2 h"] {
        assert!(de.contains(part), "de: {part}: {de}");
    }
    let es = card.show_at("big-frozen", "640x480", "normal", "es").words;
    for part in ["Carreras", "Jugado 30 h 00 min", "hace 2 h"] {
        assert!(es.contains(part), "es: {part}: {es}");
    }
    // A game that nothing is known of and nobody played: only its system, no "Played", no gap-making empty lines.
    let bare = Card::with_games(3, &["snes"]);
    let w = bare.show("big-shelf").words;
    assert!(w.contains("Super Nintendo") && !w.contains("Played") && !w.contains(" ago"), "{w}");
}

#[test]
fn the_pause_says_what_quit_does_on_each_route_and_names_no_emulator() {
    let card = Card::new();
    for (state, button, line) in [
        ("big-pause", "Save & quit", "Next time, A brings you back"),
        ("big-pause:stop", "Save & quit", "Next time, A brings you back"),
        ("big-pause:retroarch", "Save & quit", "Next time, A brings you back"),
        ("big-pause:forgets", "Quit", "Doesn't save where you are. In-game saves are kept."),
        ("big-pause:port", "Quit", "keeps only what you save"),
        ("big-pause:port-asked", "Quit", "Have you saved in the game?"),
    ] {
        let shown = card.show(state);
        for words in ["Continue", button, line, "More: saves, brightness, options"] {
            assert!(shown.words.contains(words), "{state} says {words:?}: {}", shown.words);
        }
        assert!(!shown.words.contains("RetroArch") && !shown.words.contains("Stop"), "{state}: {}", shown.words);
    }
    assert!(!card.show("big-pause:port").words.contains("Save & quit"));
    let normal = card.show("big-pause:more-open");
    for words in ["Options", "Quick settings", "Save & quit"] {
        assert!(normal.words.contains(words), "{words}: {}", normal.words);
    }
    // No game switcher in this look: nothing names SELECT or "Games" on the normal menu behind More; the other looks keep it.
    assert!(!normal.words.contains("SELECT") && !normal.words.contains("Games"), "{}", normal.words);
    assert!(card.show("menu:pocket-core").words.contains("SELECT"), "the normal menu keeps its Games hint");
    let child = card.show("kids-pause");
    assert!(child.words.contains("Stop") && child.words.contains("It saves by itself") && !child.words.contains("More"), "{}", child.words);
}

/// X opens the 5-card game details screen as in the other looks, and Info → About the game holds the full record; B comes back to the shelf.
#[test]
fn x_opens_the_normal_game_card() {
    let card = Card::new();
    let w = card.show("big-details").words;
    for part in ["Gran Turismo 4", "Game details", "Play & options", "Saves", "Info", "Manual & media", "Cozy extras", "Back"] {
        assert!(w.contains(part), "details {part}: {w}");
    }
    let record = card.show("big-details:record").words;
    for part in ["Gran Turismo 4", "Developer", "Publisher", "Genre", "Series", "Played", "Rating", "Status", "Back"] {
        assert!(record.contains(part), "record {part}: {record}");
    }
    // Each action has one place: Game options in Play & options (and START, the hint bar's one), Artwork & match in
    // Manual & media, not as rows of the record too.
    assert!(!record.contains("Artwork & match"), "record repeats Artwork & match: {record}");
    assert!(record.matches("Game options").count() <= 1, "record repeats Game options beside START's hint: {record}");
}

#[test]
fn a_failed_start_stays_with_one_thing_to_do_and_no_emulator_on_it() {
    let card = Card::new();
    for (state, action) in [("big-failed:2", "Game check"), ("big-failed:2:port", "Game check"), ("big-failed:2:core", "Game check"), ("big-failed:2:bios", "Add games")] {
        let shown = card.show(state);
        let w = &shown.words;
        assert!(w.contains("This game didn't start") && w.contains("Some Game (USA).chd") && w.contains("Back") && w.contains(action), "{state}: {w}");
        assert!(!w.lines().any(|l| l == "Play" || l == "Details"), "not the shelf under it: {w}");
        for gone in ["RetroArch", "Flatpak", "log.txt", "Settings ›"] {
            assert!(!w.contains(gone), "{state}: {gone}: {w}");
        }
    }
    assert!(card.show("big-failed:2:bios").words.contains("scph5501.bin"));
}

#[test]
fn the_hints_teach_quick_settings_and_never_show_a_key_without_its_word_at_640x480() {
    let card = Card::new();
    for (lang, b, search, settings) in [("en", "Quick settings", "Search", "Settings"), ("de", "Schnellmenü", "Suchen", "Einstellungen"), ("es", "Ajustes rápidos", "Buscar", "Ajustes")] {
        let shelf = card.show_at("big-shelf", "640x480", "normal", lang);
        // Easy shows four hints, each with its word: A, SELECT (the search), HOME (the quick settings) and START (Settings).
        // Favourite, Details and the jump between systems are in the tour and the manual, so no key ever stands without its word.
        for word in [b, search, settings] {
            assert!(shelf.words.contains(word), "{lang}: {word}: {}", shelf.words);
        }
        let key = |k: &str| shelf.words.lines().any(|l| l == k);
        assert!(key("HOME") && key("SELECT") && key("START") && !key("B") && !key("X") && !key("Y"), "{lang}: {}", shelf.words);
        let pause = card.show_at("big-pause", "640x480", "normal", lang);
        assert!(pause.words.contains("START") && pause.words.contains(b), "{lang}: {}", pause.words);
    }
    assert!(!card.show("kids-pause").words.contains("Quick settings"), "Kids Mode's pause stays as it is");
}

#[test]
fn the_look_step_has_just_play_second_and_says_when_a_card_is_big() {
    let set = |card: &Card| {
        let file = card.path().join("data/settings.json");
        let mut settings: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        settings["theme"] = serde_json::json!("big");
        std::fs::write(&file, settings.to_string()).unwrap();
    };
    let many = Card::new();
    set(&many);
    let w = many.show("setup:look").words;
    assert!(w.contains("Easy") && w.contains("Great for smaller libraries"), "{w}");
    let few = Card::with_games(30, &["gba"]);
    set(&few);
    let w = few.show("setup:look").words;
    assert!(w.contains("One big case at a time, zero clutter.") && !w.contains("Great for smaller"), "{w}");
}

/// Seen on the Odin: coming back from the card the shelf flashed the neighbour case's colour.
#[test]
fn a_page_transition_fades_from_the_background_not_from_a_neighbour() {
    let card = Card::new();
    let shown = card.show("big-back:1");
    let hex = |key: &str| {
        let at = shown.stdout.find(key).unwrap_or_else(|| panic!("{}", shown.stdout)) + key.len();
        u32::from_str_radix(&shown.stdout[at..at + 6], 16).unwrap()
    };
    let (bg, side) = (hex("bg="), hex("neighbour-side="));
    let spread = |c: u32| { let (r, g, b) = (c >> 16 & 255, c >> 8 & 255, c & 255); r.max(g).max(b) - r.min(g).min(b) };
    assert!(spread(bg) < 12, "a grey of the page, not a case's colour: {bg:06x}");
    assert_ne!(bg, side, "a case stands on that pixel, which is why it can't be the page's colour");
}

#[test]
fn the_first_start_offers_the_shelf_then_just_play_and_all_five_rows_fit() {
    let card = Card::new();
    for (lang, shelf, just, enth, choose, child) in [("en", "The shelf", "Easy", "Enthusiast", "Choose for yourself", "For a child"), ("de", "Das Regal", "Einfach", "Enthusiast", "Selbst wählen", "Für ein Kind"), ("es", "El estante", "Fácil", "Entusiasta", "Elige tú", "Para un niño")] {
        for text in ["normal", "large"] {
            for state in ["setup:play", "setup:play:d"] {
                let w = card.show_at(state, "640x480", text, lang).words;
                let at: Vec<usize> = [shelf, just, enth, choose, child].iter().map(|r| w.find(r).unwrap_or_else(|| panic!("{lang} {text}: {r}: {w}"))).collect();
                assert!(at.windows(2).all(|p| p[0] < p[1]), "{lang} {text}: the order: {w}");
                assert!(!w.contains('…'), "{lang} {text}: no description cut: {w}");
            }
        }
    }
}

/// Found on a device, where covers come from the thread and a snapshot's are read at once: the case stayed blank.
#[test]
fn a_cover_read_on_the_thread_reaches_the_big_case() {
    let card = Card::new();
    let recents: serde_json::Value = serde_json::from_slice(&std::fs::read(card.path().join("data/recents.json")).unwrap()).unwrap();
    let first = &recents[0];
    let stem = Path::new(first["path"].as_str().unwrap()).file_stem().unwrap().to_str().unwrap().to_string();
    let dir = card.path().join("data/covers").join(first["system"].as_str().unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(Path::new(&ROOT).join("assets/media/3ds-front.png"), dir.join(format!("{stem}.png"))).unwrap();
    let shown = card.show("big-thread");
    assert!(shown.stdout.contains("big-cover ready=true"), "{}", shown.stdout);
}

/// It began as a switch: a saved one becomes the look; the other looks stay as they are.
#[test]
fn just_play_is_a_look_and_the_old_switch_becomes_it() {
    let card = Card::new();
    let file = card.path().join("data/settings.json");
    let mut settings: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    settings["big_shelf"] = serde_json::json!(true);
    std::fs::write(&file, settings.to_string()).unwrap();
    assert!(card.show("home").words.contains("Quick settings"), "the Easy look shows HOME for the quick settings");
    settings["big_shelf"] = serde_json::json!(false);
    settings["theme"] = serde_json::json!("big");
    std::fs::write(&file, settings.to_string()).unwrap();
    assert!(card.show("home").words.contains("Quick settings"), "the Easy look shows HOME for the quick settings");
    settings["theme"] = serde_json::json!("shelf");
    std::fs::write(&file, settings.to_string()).unwrap();
    assert!(!card.show("home").words.contains("Systems"), "the other looks as ever");
}

#[test]
fn resume_stands_on_the_case_where_a_moment_is_kept() {
    let card = Card::with_games(3, &["gba"]);
    let open = card.show("big-frozen");
    assert_eq!(open.words.matches("Continue").count(), 2, "on the case and on A: {}", open.words);
    let closed = card.show("big-shelf");
    assert!(!closed.words.contains("Continue"), "{}", closed.words);
}

/// Two games of one file name share their states: no Resume for a moment that may be the other's, and the note about it fits.
#[test]
fn the_twin_note_fits_640x480_and_a_shared_moment_is_no_resume() {
    let card = Card::with_games(0, &["gba"]);
    for dir in ["one", "two"] {
        std::fs::create_dir_all(card.path().join("roms/gba").join(dir)).unwrap();
        std::fs::write(card.path().join("roms/gba").join(dir).join("Same Game.gba"), b"x").unwrap();
    }
    std::fs::write(card.path().join("roms/gba/Other Game.gba"), b"x").unwrap();
    for lang in ["en", "de", "es"] {
        let shown = card.show_at("big-twin", "640x480", "normal", lang);
        let at = shown.stdout.find("candidates=").unwrap_or_else(|| panic!("{}", shown.stdout)) + "candidates=".len();
        let candidates: usize = shown.stdout[at..].split_whitespace().next().unwrap().parse().unwrap();
        assert_eq!((games_shown(&shown.stdout), candidates), (3, 1), "only the game of its own name may resume: {}", shown.stdout);
        let at = shown.stdout.find("pill=").unwrap() + "pill=".len();
        let (w, h) = shown.stdout[at..].split_whitespace().next().unwrap().split_once('x').unwrap();
        let (w, h): (i32, i32) = (w.parse().unwrap(), h.parse().unwrap());
        assert!(w <= 640 - 48 && h <= 240, "{lang}: on a 640x480 panel, {w}x{h}");
        assert!(!shown.words.contains('…'), "{lang}: the sentence whole: {}", shown.words);
    }
}

#[test]
fn it_fits_640x480_with_large_text_in_german_and_spanish() {
    let card = Card::new();
    for (lang, settings, more, quit) in [("de", "Einstellungen", "Mehr:", "Sichern & Ende"), ("es", "Ajustes", "Más:", "Guardar y salir")] {
        for text in ["normal", "large"] {
            let shelf = card.show_at("big-shelf", "640x480", text, lang);
            assert!(shelf.words.contains("START"), "the way out's key stays: {lang} {text} {}", shelf.words);
            if text == "normal" {
                assert!(shelf.words.contains(settings), "every label fits: {lang}: {}", shelf.words);
            }
            let pause = card.show_at("big-pause", "640x480", text, lang);
            assert!(pause.words.contains(more) && pause.words.contains(quit), "{lang} {text}: {}", pause.words);
            assert!(!pause.words.contains('…'), "no line cut: {lang} {text}: {}", pause.words);
            let asked = card.show_at("big-pause:port-asked", "640x480", text, lang);
            assert!(!asked.words.contains('…'), "no line cut: {lang} {text}: {}", asked.words);
        }
    }
}

/// Not what it is for, and it says so in the look step; it must still not break.
#[test]
fn eight_hundred_games_dont_break_it() {
    let card = Card::with_games(800, &["gba", "snes"]);
    let far = card.show("big-shelf:700");
    assert_eq!(games_shown(&far.stdout), 800);
    assert!(far.words.contains("701 of 800"), "{}", far.words);
}

/// Found rendering the homepage's pictures (0.5.1): on the Brick's 1024x768 the big case began at 7 % of the screen, 53
/// pixels, above the top line's baseline at 72, and the place ("53 of 81 · PlayStation 2" in Large) ran into the cover.
/// Every panel under 1000 lines had the case in the top line's band; a short place only missed it to the side. Each
/// panel size, Normal and Large, English and German, with a place long enough to reach the clock: the case starts below
/// everything the top line paints.
#[test]
fn the_big_case_stays_below_the_top_line_on_every_panel() {
    let card = Card::new();
    // Long places: every system's name runs on, so the top line reaches across the screen to the clock.
    let cfg = card.path().join("es_systems.cfg");
    let long = std::fs::read_to_string(&cfg).unwrap().replace("</fullname>", ", every game of it in one long name</fullname>");
    std::fs::write(&cfg, long).unwrap();
    for size in ["640x480", "720x720", "960x544", "1024x768", "1280x720", "1280x960", "1240x1080", "1920x1080"] {
        for (text, lang) in [("normal", "en"), ("large", "en"), ("large", "de")] {
            let (shown, placed) = card.show_placed("big-shelf", size, text, lang);
            let case = shown.stdout.lines().find_map(|l| l.strip_prefix("big-case ")).unwrap_or_else(|| panic!("{size}: no case: {}", shown.stdout));
            let num = |key: &str| case.split_whitespace().find_map(|kv| kv.strip_prefix(key)?.parse::<i32>().ok()).unwrap();
            let (x, y, w, h) = (num("x="), num("y="), num("w="), num("h="));
            assert!(w > 0 && h > 0, "{size}: {case}");
            // The top line: what is painted across its baseline (72), the place at the left and the corner at the right.
            let line: Vec<_> = placed.iter().filter(|p| p.1 < 72 && p.3 > 60).collect();
            assert!(line.iter().any(|p| p.4.contains("PlayStation") || p.4.contains('…')), "{size} {text} {lang}: the place is on the top line: {placed:?}");
            let bottom = line.iter().map(|p| p.3).max().unwrap();
            assert!(y > bottom, "{size} {text} {lang}: the case ({x},{y} {w}x{h}) starts at {y}, the top line ends at {bottom}: {line:?}");
            // And nothing painted over it from above: no string of the top line inside the case.
            for p in &line {
                assert!(p.3 <= y || p.2 <= x || p.0 >= x + w, "{size} {text} {lang}: {:?} over the case", p.4);
            }
        }
    }
}
