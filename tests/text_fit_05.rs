//! The three remaining 0.5 candidate text losses: whole words, whole hints, no overlaps.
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
            .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), dir.path().to_str().unwrap(), "dark"]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        // A newly opened game, the exact long duration wording seen on the Brick. No save-derived case line.
        let recent = dir.path().join("data/recents.json");
        let mut rows: serde_json::Value = serde_json::from_slice(&fs::read(&recent).unwrap()).unwrap();
        rows[0]["system"] = "gba".into();
        rows[0]["name"] = "Advance Wars".into();
        rows[0]["path"] = dir.path().join("roms/gba/Advance Wars (USA) (Rev 1).gba").to_str().unwrap().into();
        rows[0]["last_played"] = (FIXTURE_NOW.parse::<u64>().unwrap() - 53 * 60).into();
        rows[0]["play_secs"] = 20.into();
        fs::write(recent, serde_json::to_vec(&rows).unwrap()).unwrap();
        fs::write(dir.path().join("data/open-case-told"), b"").unwrap();
        let socket = dir.path().join("wl");
        let stub = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), socket.to_str().unwrap()]).spawn().unwrap();
        test_clock::wait_for(|| socket.exists(), std::time::Duration::from_secs(2), "Wayland stub");
        Self { dir, stub }
    }

    fn shot(&self, state: &str, device: &str, resolution: &str, lang: &str, font: &str, size: &str) -> (String, String, String) {
        self.shot_env(state, device, resolution, lang, font, size, &[])
    }

    #[allow(clippy::too_many_arguments)]
    fn shot_env(&self, state: &str, device: &str, resolution: &str, lang: &str, font: &str, size: &str, env: &[(&str, &str)]) -> (String, String, String) {
        let root = self.dir.path();
        let settings: serde_json::Value = serde_json::from_slice(&fs::read(root.join("data/settings.json")).unwrap()).unwrap();
        let look = settings["theme"].as_str().unwrap();
        let name = format!("{}-{look}-{device}-{resolution}-{lang}-{font}-{size}", state.replace(':', "-"));
        let png = root.join(format!("{name}.png"));
        let seen = root.join(format!("{name}.txt"));
        let boxes = root.join(format!("{name}.box"));
        let nav = root.join(format!("{name}.nav"));
        let bin = std::env::var_os("POCKETUI_NAV_BINARY").map(PathBuf::from).unwrap_or_else(|| env!("CARGO_BIN_EXE_pocket-ui").into());
        let out = Command::new(bin).args(["--snapshot", state]).arg(&png)
            .env("WAYLAND_DISPLAY", root.join("wl")).env_remove("SWAYSOCK")
            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_DEVICE", device).env("POCKETUI_BRICK_STANDALONE", "1")
            .env("POCKETUI_ES_SYSTEMS", root.join("es_systems.cfg")).env("POCKETUI_DATA", root.join("data"))
            .env("POCKETUI_SNAPSHOT_FROZEN", "1").env("POCKETUI_SNAPSHOT_SIZE", resolution)
            .env("POCKETUI_LANG", lang).env("POCKETUI_FONT", font).env("POCKETUI_TEXT_SIZE", size)
            .env("POCKETUI_RETRO", if font == "retro" { "cocoa" } else { "off" })
            .env("POCKETUI_VISIBLE_TEXT", &seen).env("POCKETUI_TEXT_BOXES", &boxes).env("POCKETUI_NAV_PROBE", &nav)
            .envs(env.iter().copied())
            .output().unwrap();
        assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        if let Some(proof) = std::env::var_os("POCKETUI_TEXT_FIT_PROOF") {
            let proof = PathBuf::from(proof);
            fs::create_dir_all(&proof).unwrap();
            for path in [&png, &seen, &boxes, &nav] { fs::copy(path, proof.join(path.file_name().unwrap())).unwrap(); }
        }
        (fs::read_to_string(seen).unwrap(), fs::read_to_string(boxes).unwrap(), fs::read_to_string(nav).unwrap())
    }

    fn look(&self, look: &str) {
        let path = self.dir.path().join("data/settings.json");
        let mut settings: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        settings["theme"] = look.into();
        fs::write(path, serde_json::to_vec(&settings).unwrap()).unwrap();
    }
}

fn matrix(mut check: impl FnMut(&Scene, &str, &str, &str) -> Vec<String>) {
    let scene = Scene::new();
    let mut bad = Vec::new();
    for lang in ["en", "de", "es", "pt", "fr", "it"] {
        for font in ["barlow", "retro"] {
            for size in ["normal", "large"] {
                bad.extend(check(&scene, lang, font, size).into_iter().map(|s| format!("{lang}/{font}/{size}: {s}")));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

fn faults(boxes: &str) -> Vec<String> {
    boxes.lines().filter(|s| s.starts_with(['O', 'E', 'T', 'V'])).map(str::to_string).collect()
}

#[test]
fn portal_sheet_keeps_whole_text_above_its_buttons_at_1280x720() {
    matrix(|scene, lang, font, size| {
        let (shown, boxes, _) = scene.shot("setup:wifi-portal-sheet", "smartpro", "1280x720", lang, font, size);
        let mut bad = faults(&boxes);
        let whole = shown.split_whitespace().collect::<Vec<_>>().join(" ");
        for source in ["This network wants a sign-in", "Hotel, train and café Wi-Fi often need a browser login or terms check before going online.",
            "pocket-ui checks again every 15 seconds and says when you're online.", "Sign in…", "Other ways", "Hotspot, front desk"] {
            let expected = i18n::tr_in(Lang::from_locale(lang), source);
            if !whole.contains(&expected.split_whitespace().collect::<Vec<_>>().join(" ")) { bad.push(format!("missing {expected:?}: {shown}")); }
        }
        bad
    });
}

#[cfg(feature = "brick")]
#[test]
fn brick_home_keeps_system_age_and_short_play_time_at_1024x768() {
    matrix(|scene, lang, font, size| {
        scene.look("cabinet");
        let (shown, boxes, _) = scene.shot("home:1", "brick", "1024x768", lang, font, size);
        let mut bad = faults(&boxes);
        let expected = i18n::tr_in(Lang::from_locale(lang), "Game Boy Advance, 53 min ago, under a minute played");
        let normalize = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        if !normalize(&shown).contains(&normalize(&expected)) { bad.push(format!("missing whole {expected:?}: {shown}")); }
        bad
    });
}

#[cfg(not(feature = "brick"))]
#[test]
fn mini_v2_home_keeps_details_beside_search_quick_settings_and_resume() {
    matrix(|scene, lang, font, size| {
        let mut bad = Vec::new();
        for (look, state) in [("shelf", "home:3"), ("cabinet", "home:1")] {
            scene.look(look);
            let (shown, boxes, nav) = scene.shot(state, "", "1240x1080", lang, font, size);
            bad.extend(faults(&boxes));
            // START Settings joins where the bar has room; Details and SELECT Search come first (`kit::SHELF_LEAD`).
            for (key, label) in [("HOME", "Quick settings"), ("SELECT", "Search"), ("X", "Details"), ("A", "Continue")] {
                let label = i18n::tr_in(Lang::from_locale(lang), label);
                if !nav.contains(&format!("{}{}\t", pocket_ui::nav_probe::HINT, key)) || !shown.lines().any(|s| s == label) { bad.push(format!("{look}: missing {key} {label}: {shown}")); }
            }
        }
        bad
    });
}

/// Every UI language (the release check needs them all), both letters, both text sizes.
fn every_language(mut check: impl FnMut(&Scene, &str, &str, &str) -> Vec<String>) {
    let scene = Scene::new();
    let mut bad = Vec::new();
    for lang in ["en", "de", "es", "pt", "fr", "it", "ko", "zh", "vi", "ja"] {
        for font in ["barlow", "retro"] {
            for size in ["normal", "large"] {
                bad.extend(check(&scene, lang, font, size).into_iter().map(|s| format!("{lang}/{font}/{size}: {s}")));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

fn squeeze(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 0.8 check video on the Brick (27.11.2026): Load's value at its last stop read "From the…" in the pause menu. The
/// value is whole on 1024x768, selected (with its arrows) and at rest, in every language, letters and size.
#[test]
fn pause_load_from_the_start_is_whole_at_1024x768() {
    every_language(|scene, lang, font, size| {
        let mut bad = Vec::new();
        for state in ["slot-restart:snes", "slot-restart"] {
            let (shown, boxes, _) = scene.shot(state, "brick", "1024x768", lang, font, size);
            bad.extend(faults(&boxes).into_iter().map(|f| format!("{state}: {f}")));
            // The window says it too: the row's value is the line after Load's name, and it is never cut short ("…").
            let (want, load) = (i18n::tr_in(Lang::from_locale(lang), "From the start"), i18n::tr_in(Lang::from_locale(lang), "Load"));
            let lines: Vec<&str> = shown.lines().map(str::trim).collect();
            // Its arrows, where they fit, are drawn as marks of their own around it.
            let value = lines.iter().position(|l| *l == load).and_then(|i| lines[i + 1..].iter().find(|l| **l != "‹")).copied().unwrap_or("");
            // Whole on Load's row (the video's case: English at the usual size, both letters); where a long translation
            // or Large text leaves the row no room beside the preview, a size smaller first, and the window says it
            // whole (as for every long value, `pause_page`).
            let whole = squeeze(value) == squeeze(&want);
            if lang == "en" && size == "normal" && !whole { bad.push(format!("{state}: Load's value {value:?}, not {want:?}")); }
            if !lines.iter().any(|l| squeeze(l) == squeeze(&want)) { bad.push(format!("{state}: {want:?} whole nowhere: {shown}")); }
        }
        bad
    });
}

/// 0.8 check video on the Brick: on the ScreenScraper row its long text pushed Real box backs and Real manuals off the
/// page, and the credit broke as "(CC" / "BY-NC-SA 4.0)" beside the hint bar. On 1024x768, every language, letters and
/// size, guest, running, signed in and at the day's limit: the four rows under ScreenScraper are on the page (at Large as
/// many as fit, the rest a scroll away) and the licence stays one piece.
#[test]
fn screenscraper_row_keeps_its_rows_and_licence_whole_at_1024x768() {
    every_language(|scene, lang, font, size| {
        let l = Lang::from_locale(lang);
        let mut bad = Vec::new();
        for demo in ["on", "running", "signed", "quota"] {
            let state = format!("setup:extras-screenscraper={demo}");
            let (shown, boxes, _) = scene.shot_env(&state, "brick", "1024x768", lang, font, size, &[("POCKETUI_SCREENSCRAPER_ROW", "1")]);
            bad.extend(faults(&boxes).into_iter().map(|f| format!("{demo}: {f}")));
            // At the usual size all five rows; at Large the list scrolls (`extras_page`): ScreenScraper and the rows
            // right under it as far as they fit, never fewer than two.
            let rows: &[&str] = if size == "normal" { &["ScreenScraper", "Real spines", "Real labels", "Real box backs", "Real manuals"] } else { &["ScreenScraper", "Real spines", "Real labels"] };
            for row in rows {
                let row = i18n::tr_in(l, row);
                if !shown.lines().any(|s| s.trim() == row) { bad.push(format!("{demo}: row {row:?} not on the page: {shown}")); }
            }
            // The credit in the interface's language, its licence's name never split over two lines.
            let credit = squeeze(&i18n::tr_in(l, "Data and media: ScreenScraper.fr (CC BY-NC-SA 4.0)"));
            let all = squeeze(&shown.replace('\n', " ")).replace("（ ", "（").replace(" ）", "）");
            if !all.contains(&credit) && !all.replace(" ", "").contains(&credit.replace(" ", "")) { bad.push(format!("{demo}: the credit {credit:?} missing: {shown}")); }
            if !shown.lines().any(|s| squeeze(s).contains("CC BY-NC-SA 4.0")) { bad.push(format!("{demo}: \"CC BY-NC-SA 4.0\" broken apart: {shown}")); }
        }
        bad
    });
}

/// With ScreenScraper On and Pictures Off nothing downloads, and the row said nothing about why. On the RG35XX Plus
/// (640x480), every language, letters and size: the ScreenScraper row says "Paused while Pictures is Off." in the
/// interface's language, whole and inside the page; with Pictures on, the same row says nothing about a pause.
#[test]
fn screenscraper_on_with_pictures_off_says_it_is_paused_at_640x480() {
    every_language(|scene, lang, font, size| {
        let l = Lang::from_locale(lang);
        let note = squeeze(&i18n::tr_in(l, "Paused while Pictures is Off."));
        let mut bad = Vec::new();
        for demo in ["paused", "on"] {
            let state = format!("setup:extras-screenscraper={demo}");
            let (shown, boxes, _) = scene.shot_env(&state, "rg35xx-plus", "640x480", lang, font, size, &[("POCKETUI_SCREENSCRAPER_ROW", "1")]);
            bad.extend(faults(&boxes).into_iter().map(|f| format!("{demo}: {f}")));
            if !shown.lines().any(|s| s.trim() == i18n::tr_in(l, "ScreenScraper")) { bad.push(format!("{demo}: no ScreenScraper row: {shown}")); }
            let all = squeeze(&shown.replace('\n', " "));
            let says = all.contains(&note) || all.replace(' ', "").contains(&note.replace(' ', ""));
            match demo {
                "paused" if !says => bad.push(format!("paused: {note:?} not on the page: {shown}")),
                "on" if says => bad.push(format!("on: a pause with Pictures on: {shown}")),
                _ => {}
            }
        }
        bad
    });
}

/// The five screens of the 0.9 text checks: the RG35XX Plus, the square (RG CubeXX, RG Rotate), the
/// Brick, the Mini V2 and the Smart Pro, each with its device; Normal and Large text, English and German, plain letters.
fn five_screens(mut check: impl FnMut(&Scene, &str, &str, &str, &str) -> Vec<String>) {
    let scene = Scene::new();
    let mut bad = Vec::new();
    for (resolution, device) in [("640x480", "rg35xx-plus"), ("720x720", "rgcubexx"), ("1024x768", "brick"), ("1240x1080", "miniv2"), ("1280x720", "smartpro")] {
        for size in ["normal", "large"] {
            for lang in ["en", "de"] {
                bad.extend(check(&scene, resolution, device, lang, size).into_iter().map(|s| format!("{resolution}/{size}/{lang}: {s}")));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The question before Quit while saves fail read "Speichern ging nicht. Trotzdem…" on the Brick
/// in Large German text, its verb cut off. The questions over a game (Quit, and Switch off and Restart after a refused
/// power off) are whole titles on every screen.
#[test]
fn save_questions_keep_their_whole_title_on_every_screen() {
    five_screens(|scene, resolution, device, lang, size| {
        let l = Lang::from_locale(lang);
        let mut bad = Vec::new();
        for (state, title) in [("quit-unsaved:0", "Couldn't save. Quit anyway?"), ("quit-unsaved:1:unwritable", "Couldn't save. Quit anyway?"),
            ("power-unsaved:1:full", "Couldn't save. Switch off?"), ("power-unsaved:1:full:restart", "Couldn't save. Restart?"),
            ("power-unsaved:1:hung", "Game didn't quit. Switch off?")] {
            let (shown, boxes, _) = scene.shot(state, device, resolution, lang, "barlow", size);
            bad.extend(faults(&boxes).into_iter().map(|f| format!("{state}: {f}")));
            let want = i18n::tr_in(l, title);
            if !shown.lines().any(|s| squeeze(s) == squeeze(&want)) { bad.push(format!("{state}: title {want:?} not whole: {shown}")); }
        }
        bad
    });
}

/// In the pause menu on the square and the Brick the selected Earlier and Load rows lost their
/// "‹ ›" (the only sign on the row that Left/Right step through the states) and cut the value short ("Earlier just n…",
/// "Load Before l…"). On every screen the selected row keeps its arrows and exact whole value, and the window's line
/// under the picture names that state in full.
#[test]
fn pause_state_rows_keep_their_arrows_and_a_whole_value_on_every_screen() {
    five_screens(|scene, resolution, device, lang, size| {
        let l = Lang::from_locale(lang);
        let mut bad = Vec::new();
        for (state, row, want_value, caption_head) in [
            ("slot-earlier", "Earlier", "just now", "Earlier"),
            ("slot-undo", "Load", "Before load", "Before load"),
        ] {
            let (shown, boxes, _) = scene.shot(state, device, resolution, lang, "barlow", size);
            bad.extend(faults(&boxes).into_iter().map(|f| format!("{state}: {f}")));
            let lines: Vec<&str> = shown.lines().map(str::trim).collect();
            let row = i18n::tr_in(l, row);
            let want_value = i18n::tr_in(l, want_value);
            let caption_prefix = format!("{} · ", i18n::tr_in(l, caption_head));
            // The row's name, then its value drawn between its arrows (marks of their own, `kit::row_value_in`).
            let at = lines.iter().position(|s| *s == row);
            let value = at.and_then(|i| lines.get(i + 1..i + 4)).filter(|v| v[0] == "‹" && v[2] == "›").map(|v| v[1]);
            match value {
                None => bad.push(format!("{state}: {row:?} without \"‹ {want_value} ›\": {shown}")),
                Some(v) if v != want_value => bad.push(format!("{state}: {row:?}'s value was {v:?}, expected {want_value:?}")),
                // The line under the picture names the state whole ("Earlier · just now", "Before load · today 03:02").
                Some(_) if !lines.iter().any(|s| s.starts_with(&caption_prefix) && !s.contains('…')) => {
                    bad.push(format!("{state}: no whole caption starting with {caption_prefix:?}: {shown}"));
                }
                Some(_) => {}
            }
        }
        bad
    });
}

/// With saves failing (the SD card full) the pause menu's warning stood over Quit / Save & quit,
/// whose line still promised the moment or in-game saves. While saves fail it says what A does instead: asks before
/// quitting (normal and without-saving) or before powering off (cartridge mode).
#[test]
fn save_and_quit_promises_no_moment_while_saves_fail() {
    let scene = Scene::new();
    for lang in ["en", "de"] {
        let l = Lang::from_locale(lang);
        for (state, old_promise, want) in [
            ("menu:pocket-core:5:save=full", "Next time, A continues from this moment.", "Saving fails right now. A asks before quitting."),
            ("menu:pocket-core:5:save=full:nosave", "Doesn't save where you are. In-game saves are kept.", "Saving fails right now. A asks before quitting."),
            ("menu:pocket-core:5:save=full:cartridge", "Powers off. The next start continues from this moment.", "Saving fails right now. A asks before powering off."),
        ] {
            let (shown, _, _) = scene.shot(state, "smartpro", "1280x720", lang, "barlow", "normal");
            let all = squeeze(&shown.replace('\n', " "));
            let promise = squeeze(&i18n::tr_in(l, old_promise));
            let instead = squeeze(&i18n::tr_in(l, want));
            assert!(!all.contains(&promise) && all.contains(&instead), "{lang} {state}: {shown}");
        }
    }
}

/// ScreenScraper's status card (running & offline), Played games on TV in Cozy extras, and Load on a numbered slot
/// fit cleanly in Normal and Large across 640x480, 720x720, 1024x768, 1240x1080 and 1280x720 with zero text-box faults.
#[test]
fn ux_010_screens_fit_normal_and_large_without_faults() {
    five_screens(|scene, resolution, device, lang, size| {
        let l = Lang::from_locale(lang);
        let mut bad = Vec::new();
        for (state, must_show) in [
            ("setup:extras-screenscraper=running", i18n::tr_in(l, "Found 7")),
            ("setup:extras-screenscraper=offline", i18n::tr_in(l, "ScreenScraper · Offline")),
            ("cozy:26", i18n::tr_in(l, "Played games on TV")),
            ("slot-load:snes", i18n::tr_in(l, "Load")),
        ] {
            let (shown, boxes, _) = scene.shot_env(state, device, resolution, lang, "barlow", size, &[("POCKETUI_SCREENSCRAPER_ROW", "1")]);
            bad.extend(faults(&boxes).into_iter().map(|f| format!("{state}: {f}")));
            if !shown.lines().any(|line| line.contains(&must_show)) {
                bad.push(format!("{state}: missing {must_show:?} in {shown}"));
            }
        }
        bad
    });
}

/// The ScreenScraper status card sits above the list on Box art & downloads. On the small screens (640x480, 720x720) in
/// Normal and Large, Barlow and Retro, English and German, the ScreenScraper row and the four picture rows under it stay
/// whole on the page in every state of the card, with no text cut or running into other text (the card must never
/// push Real manuals off the page).
#[test]
fn screenscraper_card_keeps_the_five_rows_on_small_screens() {
    let scene = Scene::new();
    let mut bad = Vec::new();
    for (resolution, device) in [("640x480", "rg35xx-plus"), ("720x720", "rgcubexx")] {
        for size in ["normal", "large"] {
            for font in ["barlow", "retro"] {
                for lang in ["en", "de"] {
                    let l = Lang::from_locale(lang);
                    for demo in ["running", "quota", "offline", "paused", "signed", "off"] {
                        let state = format!("setup:extras-screenscraper={demo}");
                        let (shown, boxes, _) = scene.shot_env(&state, device, resolution, lang, font, size, &[("POCKETUI_SCREENSCRAPER_ROW", "1")]);
                        let at = format!("{resolution}/{size}/{font}/{lang} {demo}");
                        bad.extend(faults(&boxes).into_iter().map(|f| format!("{at}: {f}")));
                        for row in ["ScreenScraper", "Real spines", "Real labels", "Real box backs", "Real manuals"] {
                            let want = i18n::tr_in(l, row);
                            if !shown.lines().any(|line| squeeze(line) == squeeze(&want)) {
                                bad.push(format!("{at}: row {want:?} not on the page"));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// RomM single-game download, shelf batch download (confirm, low space, progress, done), and single-game save sync
/// fit cleanly with zero overlap/clipping in Normal and Large text across screens and languages.
#[test]
fn romm_download_and_single_game_sync_fit_normal_and_large() {
    let scene = Scene::new();
    let saves_dir = scene.dir.path().join("saves");
    fs::create_dir_all(&saves_dir).unwrap();
    let saves_env = saves_dir.to_string_lossy().to_string();
    let mut bad = Vec::new();
    for (resolution, device) in [("1280x720", "smartpro"), ("1024x768", "brick"), ("640x480", "rg35xx-plus")] {
        for lang in ["en", "de"] {
            for size in ["normal", "large"] {
                for state in [
                    "romm:batch-confirm",
                    "romm:batch-nospace",
                    "romm:batch-progress",
                    "romm:batch-done",
                    "romm:card-download",
                    "romm:card-sync",
                    "romm:card-sync-done",
                    "romm:card-conflict",
                    "romm:save-choice",
                    "romm:save-choice-changed",
                ] {
                    let (shown, boxes, _) = scene.shot_env(state, device, resolution, lang, "barlow", size, &[("POCKET_CORE_SAVE_DIR", &saves_env)]);
                    for f in faults(&boxes) {
                        bad.push(format!("{state} {device}/{resolution}/{lang}/{size}: {f}"));
                    }
                    let l = Lang::from_locale(lang);
                    let must = match state {
                        "romm:batch-confirm" => "Download all games",
                        "romm:batch-nospace" => "Free up space on this Pocket, then try again.",
                        "romm:batch-progress" => "Stop download",
                        "romm:batch-done" => "Download complete",
                        "romm:card-download" => "Download",
                        "romm:card-sync" => "Sync saves",
                        "romm:card-sync-done" => "Synced: save sent to RomM",
                        "romm:card-conflict" => "Two different saves",
                        "romm:save-choice" => "The other one stays in Older saves.",
                        "romm:save-choice-changed" => "One of the saves changed. Choose again.",
                        _ => unreachable!(),
                    };
                    let line = i18n::tr_in(l, must);
                    // The Brick build calls the handheld by its own word (`i18n::brick_words`).
                    #[cfg(feature = "brick")]
                    let line = line.replace("Pocket", pocket_ui::brick_profile::Board::by_key(device).unwrap().word());
                    let want = squeeze(&line);
                    let all = squeeze(&shown.replace('\n', " "));
                    if !all.contains(&want) {
                        bad.push(format!("{state} {device}/{resolution}/{lang}/{size}: missing {want:?} in {shown:?}"));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
