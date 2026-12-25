//! Android's handheld view (2026-11-13, HANDHELD-ROUGH-EDGES): the About page and a game's "Game options" page show only what
//! Android has. The real program paints each page in Android's profile (`POCKETUI_ANDROID_PROFILE=1`, the Odin 2 Mini's size);
//! the words on the screen are read back, as the other page tests do.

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

impl Card {
    fn new() -> Card {
        Card::with("dark")
    }

    /// A card whose settings say `appearance` ("dark" or "light").
    fn with(appearance: &str) -> Card {
        let dir = tempfile::Builder::new().prefix("pui-ahp-").tempdir().unwrap();
        let ok = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), dir.path().to_str().unwrap(), appearance]).stdout(std::process::Stdio::null()).status().unwrap();
        assert!(ok.success());
        let stub = (cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_none_or(|w| w.is_empty())).then(|| {
            let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), dir.path().join("wl").to_str().unwrap()]).spawn().unwrap();
            test_clock::wait_for(|| dir.path().join("wl").exists(), std::time::Duration::from_secs(2), "Wayland stub listening");
            Stub(child)
        });
        Card { dir, _stub: stub }
    }

    /// The words the state paints on the Odin 2 Mini's screen, one per line; `android` puts the program in Android's profile.
    fn screen(&self, state: &str, android: bool) -> String {
        self.screen_in(state, android, "en")
    }

    /// [`Card::screen`] with the menus in `lang`.
    fn screen_in(&self, state: &str, android: bool, lang: &str) -> String {
        self.paint(&format!("{state}:device=odin2mini"), android, lang)
    }

    /// [`Card::screen`] on the default handheld (the card's rows are below its info page on the Odin 2 Mini's).
    fn screen_default(&self, state: &str, android: bool) -> String {
        self.paint(state, android, "en")
    }

    fn paint(&self, state: &str, android: bool, lang: &str) -> String {
        self.paint_with_hits(state, android, lang, None)
    }

    /// [`Card::paint`], and what a finger can tap written to `hits` (`POCKETUI_HITS_OUT`, set for this child only: two
    /// tests at once must not write into each other's file).
    fn paint_with_hits(&self, state: &str, android: bool, lang: &str, hits: Option<&std::path::Path>) -> String {
        let tmp = self.dir.path();
        let (png, words) = (tmp.join("shot.png"), tmp.join("words.tsv"));
        let _ = std::fs::remove_file(&words);
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        if tmp.join("wl").exists() {
            cmd.env("WAYLAND_DISPLAY", tmp.join("wl"));
        }
        if android {
            cmd.env("POCKETUI_ANDROID_PROFILE", "1");
        }
        if let Some(hits) = hits {
            cmd.env("POCKETUI_HITS_OUT", hits);
        }
        let out = cmd
            .args(["--snapshot", state, png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_LANG", lang)
            .env("POCKETUI_VISIBLE_TEXT", &words)
            .env("POCKETUI_DATA", tmp.join("data"))
            .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
            .output()
            .unwrap();
        assert!(out.status.success() && png.exists(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
        std::fs::read_to_string(words).unwrap_or_default()
    }
}

fn sees(screen: &str, what: &str) -> bool {
    screen.lines().any(|l| l.contains(what))
}

/// About on Android: the version and the games, no Linux facts (the address of a Wi-Fi Android owns, the logs' and the
/// licences' folders of a Linux card), no report, no EmulationStation. Linux's About keeps them all.
#[test]
fn about_shows_what_android_has_and_not_a_linux_card() {
    let card = Card::new();
    let page = card.screen("about", true);
    for want in ["Version", "Games"] {
        assert!(sees(&page, want), "{want} is missing: {page}");
    }
    for gone in ["Network", "Not connected", "Connected,", "Logs", "Licences", "Report a problem", "EmulationStation", "/storage"] {
        assert!(!sees(&page, gone), "{gone} on Android's About: {page}");
    }
    let linux = card.screen("about", false);
    for want in ["Network", "Logs", "Report a problem", "EmulationStation"] {
        assert!(sees(&linux, want), "{want} is missing on Linux: {linux}");
    }
}

/// SELECT + START held on the shelf (night notes 03.12.2026: nothing opened on Android): Android's own dialog, Restart
/// pocket-ui and Report a problem, never EmulationStation; in the menu's language. Linux keeps its four rows.
#[test]
fn select_start_asks_to_restart_or_report_on_android() {
    let card = Card::new();
    let page = card.screen_default("leave", true);
    for want in ["Restart pocket-ui?", "Cancel", "Restart pocket-ui", "Report a problem"] {
        assert!(sees(&page, want), "{want} is missing: {page}");
    }
    for gone in ["EmulationStation", "Leave pocket-ui?", "Factory reset"] {
        assert!(!sees(&page, gone), "{gone} on Android's SELECT + START: {page}");
    }
    let de = card.paint("leave", true, "de");
    for want in ["pocket-ui neu starten?", "Abbrechen"] {
        assert!(sees(&de, want), "{want} is missing in German: {de}");
    }
    let linux = card.screen_default("leave", false);
    for want in ["Leave pocket-ui?", "Open EmulationStation", "Report a problem"] {
        assert!(sees(&linux, want), "{want} is missing on Linux: {linux}");
    }
}

/// "Game options" on Android: the picture rows, Controls and Runs on; none of the pocket-core rows the Android player has no
/// switch for (Rewind, Earlier states, the shortcuts ...). Linux's page keeps them.
#[test]
fn this_game_shows_only_the_rows_the_android_player_has() {
    let card = Card::new();
    let page = card.screen("this-game:gba", true);
    for gone in ["Speed & shortcuts", "Rewind", "Earlier states", "Rumble", "Fast-forward", "Fan", "Performance", "Run-ahead", "Screen orientation", "Over the game", "Shortcut:", "runs on pocket-core"] {
        assert!(!sees(&page, gone), "{gone} on Android's Game options: {page}");
    }
    for want in ["Picture", "Controls", "Runs on"] {
        assert!(sees(&page, want), "{want} is missing: {page}");
    }
    // Linux's Game options has the four calm groups, and Speed & shortcuts holds its shortcuts.
    let linux = card.screen("this-game:gba", false);
    for view in [&page, &linux] {
        assert!(view.find("Runs on").unwrap() < view.find("Picture").unwrap(), "{view}");
    }
    for want in ["Picture", "Controls", "Speed & shortcuts", "Runs on"] {
        assert!(sees(&linux, want), "{want} is missing on Linux: {linux}");
    }
    let linux_speed = card.screen("this-game:gba:speed:99", false);
    assert!(sees(&linux_speed, "Shortcut:"), "Shortcut: is missing in Linux Speed & shortcuts: {linux_speed}");
}

/// The picture rows on Android: Screen scaling, Look and Screen frame only (the player's four effects are the Look's four values,
/// so Custom's Sharpness and Effect rows are not there), and the frame row's words are the player's, not Linux's Auto/Ambient/Glow.
#[test]
fn this_game_s_picture_rows_are_the_players() {
    let card = Card::new();
    let page = card.screen("this-game:gba:picture", true);
    for gone in ["Sharpness", "Effect", "LCD colours", "GBC colour", "Ambient", "Glow", "Woodgrain", "Integer, smaller"] {
        assert!(!sees(&page, gone), "{gone} on Android's Game options: {page}");
    }
    for want in ["Screen scaling", "Look", "Screen frame"] {
        assert!(sees(&page, want), "{want} is missing: {page}");
    }
}

/// Help & tools on Android: the first start's line names the steps Android has (no Wi-Fi), About's line no network. Linux's names them.
#[test]
fn help_and_tools_lines_match_what_android_has() {
    let card = Card::new();
    // First-start setup, the fifth row of Help & tools (category 7) on both (Shortcuts, Manual, Tour, How you like to play before it).
    let page = card.screen("settings:7:4", true);
    assert!(sees(&page, "First-start setup"), "{page}");
    assert!(!sees(&page, "Wi-Fi"), "Wi-Fi on Android's Help & tools: {page}");
    let linux = card.screen("settings:7:4", false);
    assert!(sees(&linux, "Wi-Fi"), "Linux's line names Wi-Fi: {linux}");
}

/// About and its row in Settings say the APK's version (`android:versionName`, what Android's app info says), not the library's
/// Cargo version with "-dev (unknown)" (the Odin 2 Mini's About said "pocket-ui 0.2.0-dev (unknown)" on 0.4.0-android.3, 13.11.).
#[test]
fn about_says_the_apk_s_version() {
    let manifest = std::fs::read_to_string(format!("{ROOT}/android/AndroidManifest.xml")).unwrap();
    let apk = manifest.split("android:versionName=\"").nth(1).and_then(|r| r.split('"').next()).unwrap();
    assert!(apk.contains("-android."), "{apk}");
    let card = Card::new();
    let page = card.screen("about", true);
    assert!(sees(&page, &format!("pocket-ui {apk}")), "About on Android doesn't say {apk}: {page}");
    assert!(!sees(&page, "-dev") && !sees(&page, "unknown)"), "{page}");
    let linux = card.screen("about", false);
    assert!(!sees(&linux, apk), "Linux's About says the APK's version: {linux}");
}

/// Settings › System › Updates (android.9) and its row say the APK's version too, the one Android's list offers by: the row
/// said "0.2.0", the library's Cargo version, in the emulator (17.11.2026).
#[test]
fn updates_and_its_row_say_the_apk_s_version() {
    let manifest = std::fs::read_to_string(format!("{ROOT}/android/AndroidManifest.xml")).unwrap();
    let apk = manifest.split("android:versionName=\"").nth(1).and_then(|r| r.split('"').next()).unwrap();
    let card = Card::new();
    let page = card.screen("updates", true);
    assert!(sees(&page, apk), "Updates on Android doesn't say {apk}: {page}");
    let system = card.screen("settings:6", true);
    assert!(sees(&system, "Updates") && sees(&system, apk), "the Updates row in System doesn't say {apk}: {system}");
    let linux = card.screen("settings:6", false);
    assert!(!sees(&linux, apk), "Linux's Updates row says the APK's version: {linux}");
}

/// The Linux handheld's words that the pages below must not show on Android (the class test over every text is
/// `android_pages_name_nothing_only_linux_has` in app_settings_groups; this one sees the real program paint them).
const LINUX_WORDS: &[&str] = &["ROCKNIX", "pocket-core", "SD card", "SD-Karte", "tarjeta SD", "Wi-Fi", "WLAN", "Bluetooth", "Lüfter", "ventilador", "Vol+", "Pocket ", "rewind", "Zoom in the pause menu"];

/// The pages Android's handheld view paints where the Odin 2 Mini showed Linux's words (13.11.): `(snapshot state, a phrase
/// only Android's text has)`. Each in English, German and Spanish.
const ANDROID_SURFACES: &[(&str, &str)] = &[
    ("tour:quick", "BACK"),
    ("tour:add_games", "ROMs"),
    ("tour:easy_to_read", ""),
    ("sys:quick:0", ""),
    ("sys:quick:1", ""),
    ("manual:0", "Android"),
    ("manual:1", ""),
    ("manual:2", ""),
    ("achievements", "pocket-ui"),
    ("setup:first-buttons", "BACK"),
];

#[test]
fn android_pages_paint_no_linux_words() {
    let card = Card::new();
    let mut found = Vec::new();
    for (state, own) in ANDROID_SURFACES {
        for lang in ["en", "de", "es", "pt", "fr", "it"] {
            let page = card.screen_in(state, true, lang);
            assert!(!page.trim().is_empty(), "{state} ({lang}) painted no words");
            if !own.is_empty() {
                assert!(sees(&page, own), "{state} ({lang}) lacks {own:?}: {page}");
            }
            for word in LINUX_WORDS.iter().filter(|w| sees(&page, w)) {
                found.push(format!("{state} ({lang}): {word:?} in {page}"));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
    // Linux's Tour card and quick settings keep their words.
    assert!(sees(&card.screen("tour:quick", false), "Wi-Fi"));
    assert!(sees(&card.screen("manual:0", false), "ROCKNIX"));
}

/// A game's own cover on Android (24.11.2026, a player's wish): the card offers "Choose cover…" (Android's photo picker),
/// and "Reset to automatic" once a cover was chosen. Linux's card has neither: there the web companion chooses one.
#[test]
fn the_card_offers_choose_cover_on_android_and_reset_once_one_is_chosen() {
    let card = Card::new();
    // The card from its top down to its end (Down n times), all its words.
    let whole = |android: bool| [0, 4, 8, 12, 16, 20, 24, 60].iter().map(|n| card.screen_default(&format!("curator:card:snes:chrono:{n}"), android)).collect::<Vec<_>>().join("\n");
    let linux = whole(false);
    let menu = card.screen_default("curator:card:snes:chrono:artwork", false);
    assert!(sees(&menu, "Wrong game? Choose another") && !sees(&menu, "Choose cover"), "{menu}");
    // Hide from the shelf has its one place on Cozy extras' page.
    let extras = card.screen_default("details:snes:chrono:ua", false);
    assert!(sees(&extras, "Hide from the shelf"), "Cozy extras: {extras}");
    assert!(!sees(&linux, "Choose cover"), "Linux chooses covers in the web companion: {linux}");

    let android = card.screen_default("curator:card:snes:chrono:artwork", true);
    assert!(sees(&android, "Choose cover…"), "Android's card: {android}");
    assert!(!sees(&android, "Reset to automatic"), "nothing to reset yet: {android}");

    let rom = card.dir.path().join("roms/snes/Chrono Trigger (USA).sfc");
    assert!(rom.exists(), "the fake library's game");
    let chosen = pocket_ui::covers::custom::path(&card.dir.path().join("data"), "snes", &rom);
    std::fs::create_dir_all(chosen.parent().unwrap()).unwrap();
    let mut png = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png, 8, 8);
        enc.set_color(png::ColorType::Rgb);
        enc.write_header().unwrap().write_image_data(&[0x80; 8 * 8 * 3]).unwrap();
    }
    std::fs::write(&chosen, png).unwrap();
    let android = card.screen_default("curator:card:snes:chrono:artwork", true);
    assert!(sees(&android, "Choose cover…") && sees(&android, "Reset to automatic"), "a chosen cover can be reset: {android}");
}

/// "Read your games" (26.11.2026): Android's files dialog is a sheet of pocket-ui's own now, over the page, in the menus'
/// language, with its two ways in the hint bar. `POCKETUI_TEST_SHOTS=<dir>` keeps the pictures to look at.
#[test]
fn read_your_games_is_a_pocket_ui_sheet_in_the_menus_language() {
    // Dark and light (the sheet looked at in both).
    let light = Card::with("light");
    for lang in ["en", "de"] {
        let page = light.paint("android-files", true, lang);
        assert!(sees(&page, if lang == "en" { "Read your games" } else { "Deine Spiele lesen" }), "light {lang}: {page}");
        if let Some(dir) = std::env::var_os("POCKETUI_TEST_SHOTS") {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::copy(light.dir.path().join("shot.png"), std::path::Path::new(&dir).join(format!("read-your-games-{lang}-light.png")));
        }
    }
    let card = Card::new();
    // The saves line points at Save backup (the copy into "pocket-ui saves" is only the Mobile view's);
    // one word of it, as the line wraps where the screen says.
    // 0.9.1: X is Android's folder picker (the Mobile view is gone).
    for (lang, want) in [("en", ["Read your games", "Allow access", "Pick a folder", "backup"]), ("de", ["Deine Spiele lesen", "Zugriff erlauben", "Ordner wählen", "sichern"])] {
        let page = card.paint("android-files", true, lang);
        for w in want {
            assert!(sees(&page, w), "{lang}: {w} is missing: {page}");
        }
        if let Some(dir) = std::env::var_os("POCKETUI_TEST_SHOTS") {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::copy(card.dir.path().join("shot.png"), std::path::Path::new(&dir).join(format!("read-your-games-{lang}.png")));
        }
    }
    // A finger gets out too: the two ways are the only targets, the pills at the bottom, nothing of the page
    // behind (a tap there must never start a game).
    let hits = card.dir.path().join("hits.txt");
    card.paint_with_hits("android-files", true, "en", Some(&hits));
    let targets = std::fs::read_to_string(&hits).expect("the sheet's targets");
    let kinds: Vec<&str> = targets.lines().map(|l| l.splitn(5, ' ').nth(4).unwrap_or("")).collect();
    assert_eq!(kinds.len(), 2, "only the two ways: {targets}");
    assert!(kinds.contains(&"Button(East)") && kinds.contains(&"Button(North)"), "A and X: {targets}");
    // Without the sheet asked for, the same program paints none of it.
    let shelf = card.paint("home", true, "en");
    assert!(!sees(&shelf, "Read your games"), "{shelf}");
}

/// On Android a finger alone gets through the first start. Every step of it, the look step
/// included (the App paints that one itself, `previewing`), offers its A pill to tap; on Linux the same steps don't.
#[test]
fn every_first_start_step_offers_its_a_pill_to_a_finger_on_android() {
    let card = Card::new();
    let hits = card.dir.path().join("hits.txt");
    let targets = |state: &str, android: bool| {
        let _ = std::fs::remove_file(&hits);
        card.paint_with_hits(state, android, "en", Some(&hits));
        std::fs::read_to_string(&hits).unwrap_or_default()
    };
    for step in ["setup:welcome", "setup:first-games", "setup:first-look", "setup:first-cozy", "setup:first-buttons"] {
        let found = targets(step, true);
        assert!(found.lines().any(|l| l.ends_with("Button(East)")), "{step}: no A to tap on Android:\n{found}");
    }
    let linux = targets("setup:welcome", false);
    assert!(!linux.lines().any(|l| l.ends_with("Button(East)")), "the Linux welcome stays pad only:\n{linux}");
}

/// Two pages a pad's cursor walks have touch areas of their own: the pairing code of another Pocket (a box away moves there,
/// the box in use counts up and down) and the name of a Curator shelf (every key of the keyboard).
#[test]
fn the_pairing_code_and_a_shelf_s_name_can_be_entered_by_touch() {
    let card = Card::new();
    let hits = card.dir.path().join("hits.txt");
    let targets = |state: &str| -> Vec<(Vec<i32>, String)> {
        let _ = std::fs::remove_file(&hits);
        card.paint_with_hits(state, true, "en", Some(&hits));
        let lines = std::fs::read_to_string(&hits).unwrap();
        lines
            .lines()
            .map(|l| {
                let v: Vec<&str> = l.splitn(5, ' ').collect();
                (v[..4].iter().map(|n| n.parse().unwrap()).collect(), v[4].to_string())
            })
            .collect()
    };
    let code = targets("pockets:code");
    let of = |b: &str| code.iter().filter(|(_, t)| t.contains(b)).map(|(r, _)| r.clone()).collect::<Vec<_>>();
    let (up, down) = (of("(Up)"), of("(Down)"));
    assert_eq!((up.len(), down.len()), (1, 1), "the digit in use counts both ways: {code:?}");
    assert!(up[0][0] == down[0][0] && up[0][1] + up[0][3] == down[0][1], "up is the box's upper half: {code:?}");
    let boxes = code.iter().filter(|(r, _)| r[1] == up[0][1]).count();
    assert_eq!(boxes, 6, "every digit has its box: {code:?}");
    assert!(code.iter().any(|(_, t)| t == "Button(East)"), "A pairs: {code:?}");

    let name = targets("curator:save");
    assert_eq!(name.iter().filter(|(_, t)| t.starts_with("Key(")).count(), 45, "every key: {name:?}");
    assert!(name.iter().any(|(_, t)| t == "Button(Start)"), "START saves: {name:?}");
}

/// A long list scrolled down still takes only an upward or downward swipe: how far it had scrolled used to count as the
/// distance between columns, so a finger that drifted sideways ran through the rows.
#[test]
fn a_scrolled_settings_list_is_not_swiped_sideways() {
    let card = Card::new();
    let hits = card.dir.path().join("hits.txt");
    card.paint_with_hits("controllers:14:device=rg35xx-plus", true, "en", Some(&hits));
    let lines = std::fs::read_to_string(&hits).unwrap();
    let first = lines.lines().find_map(|l| l.split_once("Row(")?.1.strip_suffix(')')?.parse::<usize>().ok());
    assert!(first.is_some_and(|i| i > 0), "the list is scrolled:\n{lines}");
    let pitch: Vec<i32> = lines.lines().find_map(|l| l.strip_suffix(" Pitch")).unwrap().split(' ').map(|n| n.parse().unwrap()).collect();
    assert!(pitch[0] == 0 && pitch[1] > 0, "steps by a swipe up or down only: {pitch:?}");
}

/// Settings › Controls › Buttons on Android: Button symbols and Game buttons (where A sits in games), no Button layout (Android's
/// A confirms in the menus). Right on Game buttons steps Auto → Xbox and keeps it in settings.json, where the player reads it.
/// Linux has no Game buttons row (pocket-core reads Linux pads by place).
#[test]
fn android_buttons_page_has_game_buttons_and_keeps_the_choice() {
    let card = Card::new();
    let page = card.screen("buttons:1", true);
    for want in ["Button symbols", "Game buttons", "Auto", "Where A sits in games"] {
        assert!(sees(&page, want), "{want} is missing: {page}");
    }
    assert!(!sees(&page, "Button layout"), "no Button layout on Android: {page}");
    let page = card.screen("buttons:1:r", true);
    assert!(sees(&page, "Xbox"), "Right steps to Xbox: {page}");
    let saved = std::fs::read_to_string(card.dir.path().join("data/settings.json")).unwrap_or_default();
    assert!(saved.contains("\"game_buttons\":\"xbox\"") || saved.contains("\"game_buttons\": \"xbox\""), "kept for the player: {saved}");
    let linux = card.screen("buttons", false);
    assert!(!sees(&linux, "Game buttons") && sees(&linux, "Button layout"), "{linux}");
}

/// Settings › Controls on Android: the Buttons row's line names what its page has (symbols, Game buttons), not "which
/// button confirms", which Android decides itself (RG Rotate on Android, 05.12.2026).
#[test]
fn android_controls_buttons_line_names_no_confirm_choice() {
    let card = Card::new();
    let controls = (0..9).map(|i| card.screen(&format!("settings:{i}"), true)).find(|p| sees(p, "Game rumble")).expect("a Controls page");
    assert!(sees(&controls, "where A sits in games"), "{controls}");
    assert!(!sees(&controls, "Which button confirms"), "{controls}");
}

/// Android's handheld view had no licences page (only the retiring Mobile view had one; About hid "Licences" there): Help &
/// tools now has Licences, a page of the manual made from the APK's list of cores. Off a device the list can't be read and the
/// page says so, never an empty page. Linux keeps its About row instead.
#[test]
fn android_help_has_licences_and_its_page_is_never_empty() {
    let card = Card::new();
    let help = (0..9).map(|i| card.screen(&format!("settings:{i}"), true)).find(|p| sees(p, "First-start setup")).expect("Help & tools");
    assert!(sees(&help, "Licences"), "{help}");
    let page = card.screen("manual:5", true);
    assert!(sees(&page, "Licences") && sees(&page, "GPL"), "{page}");
    // The page's words come one a line: the sentence over all of them.
    let words = page.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(words.contains("could not be read"), "{page}");
    let linux = (0..9).map(|i| card.screen(&format!("settings:{i}"), false)).find(|p| sees(p, "First-start setup")).expect("Help & tools on Linux");
    assert!(!sees(&linux, "Licences"), "{linux}");
}

/// Settings › System › Save backup on Android shows the visible save mirror, standalone emulator
/// save protection, and folder restore rows in both English and German, with zero Linux-only words.
#[test]
fn android_save_backup_shows_visible_save_mirror_and_emulator_protection() {
    let card = Card::new();
    let en = card.screen("save-backup:mirror", true);
    for want in [
        "Save backup",
        "Save mirror",
        "Internal storage",
        "Emulator app saves",
        "Mirror now",
        "Restore from folder",
        "Export saves",
        "Import saves",
    ] {
        assert!(sees(&en, want), "{want} is missing on Android Save backup: {en}");
    }
    for gone in ["SD card", "ROCKNIX", "pocket-core"] {
        assert!(!sees(&en, gone), "{gone} on Android Save backup: {en}");
    }
    let de = card.screen_in("save-backup:mirror", true, "de");
    for want in [
        "Speicherdaten sichern",
        "Speicher-Spiegel",
        "Interner Speicher",
        "Emulator-App-Saves",
        "Jetzt spiegeln",
        "Aus Ordner wiederherstellen",
    ] {
        assert!(sees(&de, want), "{want} is missing in German Android Save backup: {de}");
    }
    assert!(!sees(&de, "SD-Karte"), "SD-Karte on Android Save backup (de): {de}");
}

/// Settings › System › Artwork storage on Android: where the artwork is, what A does, and that saves stay inside, in
/// English and German. With no card, or the card taken out, the page says so in words, never an empty space.
#[test]
fn android_artwork_storage_says_where_the_artwork_is_and_what_a_move_does() {
    let card = Card::new();
    let rest = card.screen("media-place", true);
    for want in ["Artwork storage", "Keep artwork on", "Internal storage", "Free on internal storage", "Saves and settings always stay"] {
        assert!(sees(&rest, want), "{want} is missing: {rest}");
    }
    let ask = card.screen("media-place:ask", true);
    assert!(sees(&ask, "microSD card") && sees(&ask, "Press A to move your artwork"), "{ask}");
    let none = card.screen("media-place:nocard", true);
    assert!(sees(&none, "No microSD card found."), "{none}");
    let out = card.screen("media-place:out", true);
    assert!(sees(&out, "is not inserted."), "{out}");
    let moving = card.screen("media-place:moving", true);
    assert!(sees(&moving, "Moving your artwork:") && sees(&moving, "B stops"), "{moving}");
    let de = card.screen_in("media-place:card", true, "de");
    for want in ["Cover-Speicherort", "microSD-Karte", "Speicherdaten und Einstellungen"] {
        assert!(sees(&de, want), "{want} is missing in German: {de}");
    }
    for gone in ["ROCKNIX", "pocket-core", "Storage card"] {
        assert!(!sees(&rest, gone) && !sees(&de, gone), "{gone} on Artwork storage");
    }
}

#[test]
fn easy_start_requires_both_start_settings() {
    let card = Card::new();
    for android in [true, false] {
        let page = card.screen_default("setup:first-look", android);
        assert!(sees(&page, "How your games stand") && sees(&page, "Next"), "{page}");
        assert_eq!(sees(&page, "Easy + Quick"), !android, "{page}");
    }
}

#[test]
fn rotate_guard_game_options_keep_the_defaults_line_still() {
    let card = Card::new();
    let dir = card.dir.path();
    let (png, nav, boxes) = (dir.join("options.png"), dir.join("positions"), dir.join("boxes"));
    let phone = dir.join("phone.json");
    std::fs::write(&phone, r#"{"apps":{},"cores":["mgba"],"offers":[],"channel_open":false}"#).unwrap();
    for panel in [(720, 720), (640, 480), (960, 720), (1024, 768), (1280, 720), (1920, 1080), (2560, 1600)] {
        let resolution = format!("{}x{}", panel.0, panel.1);
        for font in ["departure", "pixelify", "barlow"] {
            for size in ["large", "normal"] {
                let mut previous = None;
                for row in [0, 1, 2] {
                    let label = format!("{resolution}-{font}-{size}-{row}");
                    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
                    if dir.join("wl").exists() {
                        cmd.env("WAYLAND_DISPLAY", dir.join("wl"));
                    }
                    if panel == (720, 720) {
                        cmd.env("POCKETUI_DEVICE", "rgrotate");
                    }
                    let out = cmd.env("POCKETUI_PHONE", &phone).args(["--snapshot", &format!("this-game:gb:{row}")]).arg(&png)
                        .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
                        .env("POCKETUI_DATA", dir.join("data")).env("POCKETUI_ES_SYSTEMS", dir.join("es_systems.cfg"))
                        .env("POCKETUI_ANDROID_PROFILE", "1").env("POCKETUI_LANG", "en")
                        .env("POCKETUI_SNAPSHOT_SIZE", &resolution).env("POCKETUI_TEXT_SIZE", size)
                        .env("POCKETUI_FONT", if font == "barlow" { "barlow" } else { "retro" })
                        .env("POCKETUI_RETRO", if font == "barlow" { "off" } else { "cocoa" })
                        .env("POCKETUI_RETRO_LETTERS", font)
                        .env("POCKETUI_NAV_PROBE", &nav).env("POCKETUI_TEXT_BOXES", &boxes).output().unwrap();
                    assert!(out.status.success(), "{label}: {}", String::from_utf8_lossy(&out.stderr));
                    assert_eq!(std::fs::read_to_string(&boxes).unwrap(), "", "{label}");
                    let placed = std::fs::read_to_string(&nav).unwrap();
                    let words = placed.lines().filter_map(|l| l.split('\t').nth(4)).collect::<Vec<_>>().join(" ");
                    if row == 0 {
                        assert!(words.contains("another emulator app on this device."), "{label}: {words}");
                    }
                    assert!(words.contains("Using the defaults. Changing a row gives this game its own settings."), "{label}: {words}");
                    let line = placed.lines().find(|l| l.contains("Using the defaults")).unwrap_or_else(|| panic!("{label}: {placed}"));
                    let coords: Vec<u32> = line.split('\t').take(4).map(|s| s.parse().unwrap()).collect();
                    let (y, bottom) = (coords[1], coords[3]);
                    let logical = pocket_ui::scaled_layout::logical_size_for(panel, true);
                    let mut reader = png::Decoder::new(std::fs::File::open(&png).unwrap()).read_info().unwrap();
                    let mut buf = vec![0; reader.output_buffer_size()];
                    let info = reader.next_frame(&mut buf).unwrap();
                    assert_eq!((info.width, info.height), panel);
                    let stride = info.line_size / panel.0 as usize;
                    if row == 2 {
                        // Controls is the last row. Find its solid highlight and the first ink below it.
                        let lit: Vec<_> = buf[..info.buffer_size()].chunks_exact(info.line_size)
                            .map(|line| line.chunks_exact(stride).filter(|p| p[0] > 100).count()).collect();
                        let bottom = lit.iter().rposition(|&n| n > panel.0 as usize * 2 / 3).expect("selection bar");
                        let gap = lit[bottom + 1..].iter().position(|&n| n != 0).expect("explanation");
                        assert!(gap >= 3, "{label}: only {gap} clear pixels below the selection");
                    }
                    let start = (y * panel.1 / logical.1) as usize * info.line_size;
                    let end = (bottom * panel.1 / logical.1) as usize * info.line_size;
                    let ink = &buf[start..end];
                    assert!(ink.chunks_exact(stride).any(|p| p[0] > 120), "{label}: blank line");
                    if let Some((base, pixels)) = &previous {
                        assert_eq!(y, *base, "{label}: the defaults line moved");
                        assert!(ink == pixels, "{label}: the defaults line changed");
                    }
                    previous = Some((y, ink.to_vec()));
                    if let Some(dest) = std::env::var_os("POCKETUI_TEST_SHOTS") {
                        std::fs::copy(&png, std::path::Path::new(&dest).join(format!("{label}.png"))).unwrap();
                    }
                }
            }
        }
    }
}
