//! The 0.8.0 "New in this version" cards (Real box pictures from ScreenScraper, Shelves by series) keep every word whole
//! in every language, both type styles and both text sizes, at 640x480, on the Brick's 1024x768 and a 1920x1080 screen:
//! the title, the line, the way to the setting and, on ScreenScraper's card, what it sends (`features::NOTES`), its four
//! kinds and its example's game and credit. A player who reads
//! half of the privacy line has not been told what is sent.
use std::{fs, path::PathBuf, process::Command};
use pocket_ui::i18n::{self, Lang};
include!("common/root.rs");

struct Scene {
    dir: tempfile::TempDir,
    stub: std::process::Child,
}
impl Drop for Scene {
    fn drop(&mut self) { let _ = self.stub.kill(); let _ = self.stub.wait(); }
}
impl Scene {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let out = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), dir.path().to_str().unwrap(),
                // Proof pictures in the other appearance: `POCKETUI_TEXT_FIT_APPEARANCE=light`.
                &std::env::var("POCKETUI_TEXT_FIT_APPEARANCE").unwrap_or_else(|_| "dark".into())]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let socket = dir.path().join("wl");
        let stub = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), socket.to_str().unwrap()]).spawn().unwrap();
        test_clock::wait_for(|| socket.exists(), std::time::Duration::from_secs(2), "Wayland stub");
        Self { dir, stub }
    }

    /// The text seen and the text boxes' faults of one snapshot.
    fn shot(&self, state: &str, resolution: &str, lang: &str, font: &str, size: &str) -> (String, String) {
        self.shot_on(state, resolution, lang, font, size, false)
    }

    fn shot_on(&self, state: &str, resolution: &str, lang: &str, font: &str, size: &str, android: bool) -> (String, String) {
        let root = self.dir.path();
        let name = format!("{}-{resolution}-{lang}-{font}-{size}", state.replace([':', ','], "-"));
        let png = root.join(format!("{name}.png"));
        let seen = root.join(format!("{name}.txt"));
        let boxes = root.join(format!("{name}.box"));
        let bin = std::env::var_os("POCKETUI_NAV_BINARY").map(PathBuf::from).unwrap_or_else(|| env!("CARGO_BIN_EXE_pocket-ui").into());
        let mut cmd = Command::new(bin);
        if android { cmd.env("POCKETUI_ANDROID_PROFILE", "1"); }
        let out = cmd.args(["--snapshot", state]).arg(&png)
            .env("WAYLAND_DISPLAY", root.join("wl")).env_remove("SWAYSOCK")
            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("POCKETUI_SCREENSCRAPER_ROW", "1")
            .env("POCKETUI_ES_SYSTEMS", root.join("es_systems.cfg")).env("POCKETUI_DATA", root.join("data"))
            .env("POCKETUI_SNAPSHOT_FROZEN", "1").env("POCKETUI_SNAPSHOT_SIZE", resolution)
            .env("POCKETUI_LANG", lang).env("POCKETUI_FONT", font).env("POCKETUI_TEXT_SIZE", size)
            .env("POCKETUI_RETRO", if font == "barlow" { "off" } else { "cocoa" })
            .env("POCKETUI_RETRO_LETTERS", if font == "pixelify" { "pixelify" } else { "departure" })
            .env("POCKETUI_VISIBLE_TEXT", &seen).env("POCKETUI_TEXT_BOXES", &boxes)
            .output().unwrap();
        assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        if let Some(proof) = std::env::var_os("POCKETUI_TEXT_FIT_PROOF") {
            let proof = PathBuf::from(proof);
            fs::create_dir_all(&proof).unwrap();
            for path in [&png, &seen, &boxes] { fs::copy(path, proof.join(path.file_name().unwrap())).unwrap(); }
        }
        (fs::read_to_string(seen).unwrap(), fs::read_to_string(boxes).unwrap())
    }
}

/// Without any white space: wrapped CJK lines join without a space, Latin ones with one.
fn squeezed(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

#[test]
fn the_0_8_cards_keep_title_line_place_and_note_whole_in_every_language() {
    let scene = Scene::new();
    // The first start's Real box pictures page is the same painter (Your games › its row › A; the fixture's fourth row).
    let cards: [(&str, &str); 3] = [("tour-card:screenscraper,shelf_by_series", "screenscraper"), ("tour-card:shelf_by_series", "shelf_by_series"),
        ("setup:first-games:ddda", "screenscraper")];
    let mut bad = Vec::new();
    for lang in ["en", "de", "es", "pt", "fr", "it", "ko", "zh", "ja", "vi"] {
        let l = Lang::from_locale(lang);
        for (state, id) in cards {
            let f = pocket_ui::features::FEATURES.iter().find(|f| f.id == id).unwrap();
            let mut want: Vec<String> = vec![f.title.into(), f.line.into()];
            want.extend(pocket_ui::features::note(f).map(String::from));
            if id == "screenscraper" {
                // The four kinds to tick, the example's game and its art's credit (owner 27.11.2026). The way to the
                // setting may give way on a short screen: the rows are the setting's own rows.
                want.extend(pocket_ui::screenscraper::PICTURE_NAMES.iter().map(|n| n.to_string()));
                want.push(format!("Example: {}", pocket_ui::features::SAMPLE_GAME));
                want.push(pocket_ui::features::SAMPLE_CREDIT.into());
                want.push(pocket_ui::features::NOTHING_BEFORE_START.into());
            } else {
                want.push(f.place.into());
            }
            for resolution in ["640x480", "1024x768", "1920x1080"] {
                for font in ["barlow", "retro"] {
                    for size in ["normal", "large"] {
                        let (shown, boxes) = scene.shot(state, resolution, lang, font, size);
                        let at = format!("{lang}/{resolution}/{font}/{size} {state}");
                        if state.starts_with("setup:") && !shown.contains(&i18n::tr_in(l, "Real spines")) {
                            bad.push(format!("{at}: the first start's Real box pictures page did not open"));
                        }
                        bad.extend(boxes.lines().filter(|s| s.starts_with(['O', 'E', 'T', 'V'])).map(|s| format!("{at}: {s}")));
                        let all = squeezed(&shown);
                        for source in &want {
                            let expected = if source == pocket_ui::features::SAMPLE_CREDIT { source.clone() } else { i18n::tr_in(l, source) };
                            if !all.contains(&squeezed(&expected)) {
                                bad.push(format!("{at}: missing whole {expected:?}"));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// 0.9: the update tour's "Also new" lines (the old computers' floppy disks and tapes; 0.9.1: where the 80s, 90s and
/// 2000s rooms are, and that SELECT now opens Search) keep their title and their sentence whole in every language and
/// both type styles at Large, on a 640x480 screen, the Smart Pro's 1280x720 and 1920x1080: a line that doesn't fit is
/// left out of the page, so a missing one is a line the player never sees.
#[test]
fn the_0_9_floppy_line_stays_whole_on_also_new_in_every_language() {
    let scene = Scene::new();
    let mut bad = Vec::new();
    for id in ["computer_media", "era_rooms", "select_search"] {
        let f = pocket_ui::features::FEATURES.iter().find(|f| f.id == id).unwrap();
        let state = format!("tour-new:{id}");
        for lang in ["en", "de", "es", "pt", "fr", "it", "ko", "zh", "ja", "vi"] {
            let l = Lang::from_locale(lang);
            for resolution in ["640x480", "1280x720", "1920x1080"] {
                for font in ["barlow", "retro"] {
                    let (shown, boxes) = scene.shot(&state, resolution, lang, font, "large");
                    let at = format!("{id} {lang}/{resolution}/{font}/large");
                    bad.extend(boxes.lines().filter(|s| s.starts_with(['O', 'E', 'T', 'V'])).map(|s| format!("{at}: {s}")));
                    let all = squeezed(&shown);
                    for source in [f.title, f.line] {
                        let expected = i18n::tr_in(l, source);
                        if !all.contains(&squeezed(&expected)) {
                            bad.push(format!("{at}: missing whole {expected:?}"));
                        }
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn artwork_and_multi_disc_titles_fit_beside_their_neighbours() {
    let scene = Scene::new();
    let mut bad = Vec::new();
    let card = "curator:card:snes:chrono:artwork";
    for lang in ["en", "de", "es", "pt", "fr", "it", "ko", "zh", "ja", "vi"] {
        for (page, title) in [("multidisc:charging", "Multi-disc games"), (card, "Look up artwork again")] {
            let translated = i18n::tr_in(Lang::from_locale(lang), title);
            if lang != "en" { assert_ne!(title, translated, "{lang}"); }
            for panel in ["640x480", "720x720", "960x720", "1024x768", "1280x720", "1920x1080", "2560x1600"] {
                for font in ["barlow", "retro", "pixelify"] {
                    for size in ["normal", "large"] {
                        let (seen, faults) = scene.shot(page, panel, lang, font, size);
                        if !squeezed(&seen).contains(&squeezed(&translated)) || !faults.trim().is_empty() {
                            bad.push(format!("{panel} {font} {size} {lang} {translated}: {faults} {}", seen.lines().take(4).collect::<Vec<_>>().join(" | ")));
                        }
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} failures:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn game_card_paths_are_visible() {
    let scene = Scene::new();
    let mut bad = Vec::new();
    for panel in ["640x480", "720x720", "960x720", "1024x768", "1280x720", "1920x1080", "2560x1600"] {
        for font in ["barlow", "retro", "pixelify"] {
            for size in ["normal", "large"] {
                for (page, words) in [
                    ("curator:card:snes:chrono", &["Your game", "Game options", "Artwork & match"][..]),
                    ("curator:card:snes:chrono:y", &["Status and rating", "My rating"]),
                    ("this-game:snes:Chrono Trigger (USA).sfc", &["Game options", "Runs on"]),
                    ("box:snes:chrono", &["Turn over", "START", "Game options"]),
                    ("box:snes:chrono:x", &["Details", "Game options", "Note", "Console page"]),
                ] {
                    let (seen, faults) = scene.shot(page, panel, "en", font, size);
                    let at = format!("{page} {panel} {font} {size}");
                    if !faults.trim().is_empty() { bad.push(format!("{at}: {faults}")); }
                    for word in words {
                        if !seen.contains(word) { bad.push(format!("{at}: missing {word}")); }
                    }
                    if page.ends_with(":x") && ["Hide from the shelf", "Delete from the card", "Achievements", "Patch"].iter().any(|label| seen.contains(label)) {
                        bad.push(format!("{at}: duplicate action in More"));
                    }
                    if page.ends_with(":y") && seen.contains("Wrong game?") { bad.push(format!("{at}: match in status")); }
                    if page.starts_with("this-game") && seen.find("Runs on") >= seen.find("Picture") {
                        bad.push(format!("{at}: emulator below picture"));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} failures:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn live_transfer_and_ds_mic_fit_in_every_language() {
    let scene = Scene::new();
    let mut bad = Vec::new();
    for lang in Lang::ALL {
        let saved = i18n::tr_in(lang, "Files saved: 3");
        let mic = i18n::tr_in(lang, "Blow into mic");
        let help = i18n::tr_in(lang, "Hold to blow into the DS microphone.");
        if lang != Lang::En {
            assert_ne!(saved, "Files saved: 3");
            assert_ne!(mic, "Blow into mic");
            assert_ne!(help, "Hold to blow into the DS microphone.");
        }
        for resolution in ["640x480", "720x720", "1024x768", "1280x720", "960x720", "1920x1080", "2560x1600"] {
            for font in ["barlow", "retro", "pixelify"] {
                for size in ["normal", "large"] {
                    for (state, want) in [
                        ("web:transfer", &["NDS", "38%", "24.8 / 64.0 MB", "4.2 MB/s", ".nds"][..]),
                        ("web:saved", &["NDS", &saved, "64.0 MB", ".nds"][..]),
                        ("controls:nds:7:mic", &[mic.as_str(), help.as_str()][..]),
                    ] {
                        let (shown, boxes) = scene.shot(state, resolution, lang.code(), font, size);
                        let at = format!("{lang:?}/{resolution}/{font}/{size} {state}");
                        bad.extend(boxes.lines().filter(|s| s.starts_with(['O', 'E', 'T', 'V'])).map(|s| format!("{at}: {s}")));
                        for source in want {
                            if !squeezed(&shown).contains(&squeezed(source)) {
                                bad.push(format!("{at}: missing {source:?}"));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} failures:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn the_0_11_tour_keeps_titles_and_descriptions_on_all_three_pages() {
    use pocket_ui::features::{line_in, FEATURES};
    let scene = Scene::new();
    let mut bad = Vec::new();
    let ids = "companion,firefly,desk_charge_mode,game_details_011,art_011,romm_011,lower_table_011,card_achievements_011,discs_011";
    let groups: [&[&str]; 3] = [
        &["companion"],
        &["firefly", "desk_charge_mode"],
        &["game_details_011", "art_011", "romm_011", "lower_table_011", "card_achievements_011", "discs_011"],
    ];
    for android in [false, true] {
        for (page, group) in groups.iter().enumerate() {
            let state = format!("tour-new:{ids}:{}", "a".repeat(page));
            for lang in Lang::ALL {
                for panel in ["640x480", "720x720", "960x720", "1024x768", "1280x720", "1920x1080", "2560x1600"] {
                    for font in ["barlow", "retro", "pixelify"] {
                        for size in ["normal", "large"] {
                            let (shown, boxes) = scene.shot_on(&state, panel, lang.code(), font, size, android);
                            let at = format!("{panel} {lang:?} {font} {size} android={android} page={page}");
                            if !boxes.trim().is_empty() { bad.push(format!("{at}: {boxes}")); }
                            let seen = squeezed(&shown);
                            // "Also new" (docs/dev/tour.md): every name always; every line in Normal text, and in Large
                            // every line or none (the names alone where six lines leave too little room).
                            let mut lines = (0, 0);
                            for id in group.iter() {
                                let f = FEATURES.iter().find(|f| f.id == *id).unwrap();
                                let title = i18n::tr_in(lang, f.title);
                                if !seen.contains(&squeezed(&title)) { bad.push(format!("{at}: missing {title}")); }
                                let line = i18n::tr_in(lang, line_in(f, android));
                                if seen.contains(&squeezed(&line)) { lines.0 += 1; } else { lines.1 += 1; }
                                if (page < 2 || size == "normal") && !seen.contains(&squeezed(&line)) { bad.push(format!("{at}: missing {line}")); }
                            }
                            if page == 2 && size == "large" && lines.0 > 0 && lines.1 > 0 {
                                bad.push(format!("{at}: {} lines shown, {} left out", lines.0, lines.1));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} failures:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn game_details_sections_and_box_hint_fit_in_every_language() {
    let scene = Scene::new();
    let mut bad = Vec::new();
    for lang in ["en", "de", "es", "pt", "fr", "it", "ko", "zh", "ja", "vi"] {
        for panel in ["640x480", "720x720", "960x720", "1024x768", "1280x720", "1920x1080", "2560x1600"] {
            for font in ["barlow", "retro", "pixelify"] {
                for size in ["normal", "large"] {
                    let (seen, faults) = scene.shot("details:snes:chrono", panel, lang, font, size);
                    let at = format!("{lang}/{panel}/{font}/{size}");
                    if !faults.trim().is_empty() { bad.push(format!("{at}: {faults}")); }
                    for label in ["Game details", "Play & options", "Saves", "Info", "Manual & media", "Cozy extras", "3D Box"] {
                        let want = i18n::tr_in(Lang::from_locale(lang), label);
                        // A stale language pack could make both the expected and displayed strings fall back to English.
                        if lang != "en" && matches!(label, "Game details" | "Play & options" | "Manual & media" | "3D Box") {
                            assert_ne!(want, label, "{lang}: missing translation for {label}");
                        }
                        if !seen.lines().any(|line| line == want) { bad.push(format!("{at}: missing {want}: {seen}")); }
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} failures:\n{}", bad.len(), bad.join("\n"));
}
