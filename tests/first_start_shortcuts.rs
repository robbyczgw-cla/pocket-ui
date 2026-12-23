//! The first-start shortcuts of 2026-11-02 (new-player walk): the real program paints each page at 640x480, the H700
//! handhelds' size, in English, German and Spanish, and nothing may run into the hints or off the edge.

use std::path::PathBuf;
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
        let dir = tempfile::Builder::new().prefix("pui-fs-").tempdir().unwrap();
        let ok = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), dir.path().to_str().unwrap(), "dark"]).stdout(std::process::Stdio::null()).status().unwrap();
        assert!(ok.success());
        let stub = (cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_none_or(|w| w.is_empty())).then(|| {
            let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), dir.path().join("wl").to_str().unwrap()]).spawn().unwrap();
            test_clock::wait_for(|| dir.path().join("wl").exists(), std::time::Duration::from_secs(2), "Wayland stub listening");
            Stub(child)
        });
        Card { dir, _stub: stub }
    }

    /// What the state paints at `size` in `lang`: the words, one per line. Fails when the text painter found text running
    /// into other text or the hints, or cut by an edge.
    fn screen(&self, state: &str, lang: &str, size: &str) -> String {
        let tmp = self.dir.path();
        let (png, words, boxes): (PathBuf, PathBuf, PathBuf) = (tmp.join("shot.png"), tmp.join("words.tsv"), tmp.join("boxes.tsv"));
        let _ = std::fs::remove_file(&words);
        let _ = std::fs::remove_file(&boxes);
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        if tmp.join("wl").exists() {
            cmd.env("WAYLAND_DISPLAY", tmp.join("wl"));
        }
        let out = cmd
            .args(["--snapshot", state, png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_LANG", lang)
            .env("POCKETUI_SNAPSHOT_SIZE", size)
            .env("POCKETUI_VISIBLE_TEXT", &words)
            .env("POCKETUI_TEXT_BOXES", &boxes)
            .env("POCKETUI_DATA", tmp.join("data"))
            .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
            .output()
            .unwrap();
        assert!(out.status.success() && png.exists(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
        let problems = std::fs::read_to_string(&boxes).unwrap_or_default();
        assert!(problems.trim().is_empty(), "{state} {lang} {size}: text clipped or overlapping: {problems}");
        std::fs::read_to_string(words).unwrap_or_default()
    }
}

fn sees(screen: &str, what: &str) -> bool {
    screen.lines().any(|l| l.contains(what))
}

/// B: no Wi-Fi chip (RG28XX): the language, then the time zone in Wi-Fi's place, then your games. No Wi-Fi page.
#[test]
fn a_handheld_without_wifi_asks_the_time_zone_in_wifis_place() {
    let card = Card::new();
    for (lang, zone, wifi, games) in [("en", "Time zone", "Wi-Fi", "Your games"), ("de", "Zeitzone", "WLAN", "Deine Spiele"), ("es", "Zona horaria", "Wi-Fi", "Tus juegos")] {
        // The welcome, A: the zone, not Wi-Fi.
        let page = card.screen("setup:first:a:device=rg28xx", lang, "640x480");
        assert!(sees(&page, zone) && !page.lines().any(|l| l == wifi), "{lang}: {page}");
        assert!(sees(&page, "Skip the rest") || lang != "en", "the first start's keys: {page}");
        // A on its first row (Keep UTC): your games. B would go back to the welcome, as on every stage.
        let found = card.screen("setup:first:aa:device=rg28xx", lang, "640x480");
        assert!(sees(&found, games), "{lang}: {found}");
    }
    // A handheld with Wi-Fi has its Wi-Fi page, with the Time zone row.
    let page = card.screen("setup:first:a:device=rg35xx-sp", "en", "640x480");
    assert!(sees(&page, "Wi-Fi") && sees(&page, "Time zone"), "{page}");
}

/// C: Kids Mode's page with no games offers the starter pack (X), in every language, without crowding the hints.
#[test]
fn the_kids_page_with_no_games_offers_the_starter_pack() {
    let card = Card::new();
    for (lang, label, none) in [("en", "Starter pack", "No games to pick yet"), ("de", "Startpaket", "Noch keine Spiele zum Aussuchen"), ("es", "Pack inicial", "Aún no hay juegos")] {
        let page = card.screen("kids-flow:games-empty", lang, "640x480");
        assert!(sees(&page, none), "{lang}: {page}");
        assert!(sees(&page, label), "{lang}: the starter pack is offered: {page}");
        assert!(sees(&page, "X"), "{lang}: {page}");
    }
}

/// D: the profile page opened from Settings: four answers, none "For a child", at 640x480 in all three languages.
#[test]
fn the_play_style_page_from_settings_has_four_answers_and_no_child_mode() {
    let card = Card::new();
    for (lang, names) in [("en", ["The shelf", "Easy", "Enthusiast", "Choose for yourself"]), ("de", ["Das Regal", "Einfach", "Enthusiast", "Selbst wählen"]), ("es", ["El estante", "Fácil", "Entusiasta", "Elige tú"])] {
        let page = card.screen("setup:play-later", lang, "640x480");
        for name in names {
            assert!(sees(&page, name), "{lang} {name}: {page}");
        }
        assert!(!sees(&page, "For a child") && !sees(&page, "Für ein Kind") && !sees(&page, "Para un niño"), "{lang}: {page}");
    }
    // The row itself: in Help & tools above First-start setup, with where the switches stand.
    let row = card.screen("settings:7:3", "en", "640x480");
    assert!(sees(&row, "How you like to play") && sees(&row, "The shelf") && sees(&row, "First-start setup"), "{row}");
}

/// E: Home with no games, offline: the one button leads to Wi-Fi, and says what waits afterwards. Online: the pack.
#[test]
fn an_empty_home_offline_offers_wifi_and_online_the_pack() {
    let card = Card::new();
    for (lang, connect) in [("en", "Connect to Wi-Fi"), ("de", "Mit dem WLAN verbinden"), ("es", "Conectar a Wi-Fi")] {
        let page = card.screen("starter-home:wifi-off", lang, "640x480");
        assert!(sees(&page, connect), "{lang}: {page}");
        assert!(!sees(&page, "Get the starter pack") && !sees(&page, "Startpaket holen"), "{lang}: {page}");
    }
    let online = card.screen("starter-home", "en", "640x480");
    assert!(sees(&online, "Get the starter pack") && !sees(&online, "Connect to Wi-Fi"), "{online}");
}

/// F: Home with no games has a second action (Add games, X) and a way past the hint (B, Look around); the empty Home after B
/// says so and how to bring the hint back. In en, de and es, small and large screens, nothing clipped or overlapping.
#[test]
fn an_empty_home_offers_add_games_and_looking_around_in_every_language_and_size() {
    let card = Card::new();
    let words = [
        ("en", "Add games", "Look around", "No games yet", "Show the starter pack"),
        ("de", "Spiele hinzufügen", "Umsehen", "Noch keine Spiele", "Startpaket zeigen"),
        ("es", "Añadir juegos", "Echa un vistazo", "Aún sin juegos", "Mostrar el pack inicial"),
    ];
    for (lang, add, around, none, back) in words {
        for size in ["640x480", "800x600", "1024x768", "1280x800"] {
            for state in ["starter-home", "starter-home:wifi-off", "starter-home:busy"] {
                let hint = card.screen(state, lang, size);
                assert!(sees(&hint, add) && sees(&hint, around) && sees(&hint, none), "{state} {lang} {size}: {hint}");
            }
            let empty = card.screen("starter-home:around", lang, size);
            assert!(sees(&empty, none) && sees(&empty, back), "{lang} {size}: {empty}");
            assert!(!sees(&empty, around), "the hint is away: {empty}");
        }
    }
}

/// The Cabinet, the start look, stands empty behind "No games yet" after Look around: a top board, the shaded back of a
/// compartment and the board under it, between the words and the hints. Split, whose list has nothing to show, stays plain.
#[test]
fn an_empty_cabinet_stands_under_no_games_yet() {
    let card = Card::new();
    let settings = card.dir.path().join("data/settings.json");
    let read = |path: &std::path::Path| {
        let img = pocket_ui::image::load_image(path).expect("the picture");
        (img.w as usize, img.h as usize, img.px)
    };
    for size in ["640x480", "720x720", "1024x768", "1280x720", "1920x1080"] {
        for text in ["normal", "large"] {
            for look in ["dark", "light"] {
                let shot = |theme: &str| {
                    let set = serde_json::json!({"onboarded": true, "seen_version": "9.9.9", "theme": theme, "text_size": text, "appearance": look});
                    std::fs::write(&settings, set.to_string()).unwrap();
                    card.screen("starter-home:around", "en", size);
                    read(&card.dir.path().join("shot.png"))
                };
                let (w, h, cabinet) = shot("cabinet");
                let (_, _, plain) = shot("split");
                let what = format!("{size} {text} {look}");
                // The rows the cabinet covers from side to side: one block, in the lower part, clear of the bottom.
                let rows: Vec<usize> = (0..h).filter(|y| {
                    let differ = (0..w).filter(|x| cabinet[y * w + x] != plain[y * w + x]).count();
                    differ > w * 9 / 10
                }).collect();
                let (first, last) = (*rows.first().unwrap_or_else(|| panic!("{what}: no cabinet")), *rows.last().unwrap());
                assert_eq!(rows.len(), last - first + 1, "{what}: one block of rows, {first}..{last}");
                assert!(rows.len() >= h / 30 && rows.len() <= h / 2, "{what}: {} rows of {h}", rows.len());
                assert!(first > h * 40 / 100 && last < h * 95 / 100, "{what}: {first}..{last} of {h}");
                // Wood: warm, more red than blue, and the compartment's back darker than the board over it.
                let mean = |y: usize| -> [u32; 3] {
                    let sum = (w / 4..w * 3 / 4).fold([0u32; 3], |s, x| {
                        let p = cabinet[y * w + x];
                        [s[0] + (p >> 16 & 255), s[1] + (p >> 8 & 255), s[2] + (p & 255)]
                    });
                    sum.map(|v| v / (w / 2) as u32)
                };
                let board = mean(first + (rows.len() / 40).max(2));
                assert!(board[0] > board[2] + 8, "{what}: the board is wood: {board:?}");
                if rows.len() > h / 6 {
                    let back = mean(first + rows.len() * 45 / 100);
                    assert!(back.iter().sum::<u32>() + 12 < board.iter().sum::<u32>(), "{what}: the back {back:?} lies in the shade of {board:?}");
                }
            }
        }
    }
}

/// Your games on a new card with a ROCKNIX card in slot 2, whole in every language, text size and at the handhelds' sizes.
#[test]
fn your_games_offers_the_rocknix_card_in_every_language_and_size() {
    let card = Card::new();
    let tmp = card.dir.path();
    // An empty library: the page is for a card without games.
    std::fs::create_dir_all(tmp.join("empty/gb")).unwrap();
    std::fs::write(tmp.join("es_systems.cfg"), format!(
        "<systemList><system><name>gb</name><fullname>Game Boy</fullname><path>{}</path><extension>.gb</extension><command>x</command></system></systemList>",
        tmp.join("empty/gb").display())).unwrap();
    for lang in pocket_ui::i18n::Lang::ALL {
        let tr = |s: &str| pocket_ui::i18n::tr_in(lang, s).to_string();
        for size in ["640x480", "720x720", "1024x768", "1280x720"] {
            for text in ["normal", "large"] {
                std::fs::write(tmp.join("data/settings.json"), format!(r#"{{"text_size":"{text}"}}"#)).unwrap();
                let page = card.screen("setup:first-games-rocknix", lang.code(), size);
                assert!(sees(&page, &tr("Move from another card")), "{lang:?} {size} {text}: {page}");
                assert!(page.contains("ROCKNIX"), "{lang:?} {size} {text}: {page}");
            }
        }
    }
    let plain = card.screen("setup:first-games", "en", "640x480");
    assert!(!plain.contains("ROCKNIX") && !sees(&plain, "Move from another card"), "{plain}");
}

/// The password keyboard after a refused password: the hint for emptying the field is there, and nothing is clipped.
#[test]
fn the_password_keyboard_offers_to_empty_the_field() {
    let card = Card::new();
    for (lang, clear) in [("en", "Clear"), ("de", "Leeren"), ("es", "Limpiar")] {
        // One letter typed: L1 empties the field. Nothing typed: B is the way back.
        let page = card.screen("setup:wifi-refused:a", lang, "640x480");
        assert!(sees(&page, clear), "{lang}: {page}");
        let empty = card.screen("setup:wifi-refused", lang, "640x480");
        assert!(!sees(&empty, clear), "{lang}: {empty}");
    }
}


/// The starter pack's page over Kids Mode's picker says that B goes back to picking, not to a shelf.
#[test]
fn the_starter_page_in_kids_mode_says_where_b_goes() {
    let card = Card::new();
    for (lang, want, not) in [("en", "B goes back to pick games", "B shows your shelf"), ("de", "B geht zurück zur Auswahl", "B zeigt dein Regal"), ("es", "B vuelve a la selección", "B muestra tu estante")] {
        let kids = card.screen("starter:0:there-kids", lang, "640x480");
        assert!(sees(&kids, want) && !sees(&kids, not), "{lang}: {kids}");
        let plain = card.screen("starter:0:there", lang, "640x480");
        assert!(sees(&plain, not), "{lang}: {plain}");
    }
}

/// The first start's last page names the pause key in a plain line (a first game in RetroArch or another emulator
/// has no line over it), by the name printed on the handheld (MENU on the RG28XX, `device::pause_key`), fits 640x480 in
/// all three languages, and stays away in Kids Mode and in Settings' Add games.
#[test]
fn the_last_page_of_the_first_start_says_what_home_does() {
    let card = Card::new();
    for (lang, line) in [
        ("en", "In a game, MENU opens the menu: save, load, quit."),
        ("de", "Im Spiel öffnet MENU das Menü: Speichern, Laden, Beenden."),
        ("es", "En un juego, MENU abre el menú: guardar, cargar, salir."),
    ] {
        // Said once, on "You're all set" (26.11.: the look step said it too).
        let done = card.screen("setup:first-done:device=rg28xx", lang, "640x480");
        assert!(sees(&done, line), "{lang}: {done}");
        let page = card.screen("setup:first-look:device=rg28xx", lang, "640x480");
        assert!(!sees(&page, line), "{lang}: once is enough: {page}");
        let extras = match lang {
            "de" => "Jederzeit mehr laden: Einstellungen › Spiele › Cover & Downloads.",
            "es" => "Consigue más cuando quieras: Ajustes › Juegos › Carátulas y descargas.",
            _ => "Get more any time: Settings › Games › Box art & downloads.",
        };
        assert!(sees(&page, extras), "{lang}: the final first-start page points to the optional downloads: {page}");
        // Settings' Add games is not the first start.
        assert!(!sees(&card.screen("setup:games", lang, "640x480"), line), "{lang}: Settings");
    }
    let kids = Card::new();
    std::fs::create_dir_all(kids.dir.path().join("data")).unwrap();
    std::fs::write(kids.dir.path().join("data/kids.json"), br#"{"on":true}"#).unwrap();
    let page = kids.screen("setup:first-done:device=rg28xx", "en", "640x480");
    assert!(!sees(&page, "HOME") && !sees(&page, "MENU"), "Kids Mode: {page}");
}

/// One render of a state with the frame's records: the words, the text painter's faults (`POCKETUI_TEXT_BOXES`), the
/// hint bar's box and every string's box (`POCKETUI_NAV_PROBE`), and the page's logical height.
struct Shot {
    words: String,
    faults: String,
    bar: Option<(i32, i32, i32, i32)>,
    /// Each string with whether it was painted after the bar began (`‹hints›`).
    strings: Vec<((i32, i32, i32, i32), String, bool)>,
    /// Each hint's box (`‹nav:hint›`: its key and its word).
    keys: Vec<(i32, i32, i32, i32)>,
    height: i32,
}

static SHOTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl Card {
    /// `state` at `size` in `lang` with `text` size (`normal`, `large`); its own files, so several may run at once.
    fn shot(&self, state: &str, lang: &str, size: (u32, u32), text: &str) -> Shot {
        let tmp = self.dir.path();
        let i = SHOTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (png, words, boxes, nav) = (tmp.join(format!("{i}.png")), tmp.join(format!("{i}.words")), tmp.join(format!("{i}.boxes")), tmp.join(format!("{i}.nav")));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        if tmp.join("wl").exists() {
            cmd.env("WAYLAND_DISPLAY", tmp.join("wl"));
        }
        let out = cmd
            .args(["--snapshot", state, png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_LANG", lang).env("POCKETUI_TEXT_SIZE", text)
            .env("POCKETUI_SNAPSHOT_SIZE", format!("{}x{}", size.0, size.1))
            .env("POCKETUI_FONTS_DIR", format!("{ROOT}/assets/fonts"))
            .env("POCKETUI_VISIBLE_TEXT", &words).env("POCKETUI_TEXT_BOXES", &boxes).env("POCKETUI_NAV_PROBE", &nav)
            .env("POCKETUI_DATA", tmp.join("data"))
            .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
            .output()
            .unwrap();
        assert!(out.status.success() && png.exists(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
        let (mut bar, mut strings, mut keys) = (None, Vec::new(), Vec::new());
        for line in std::fs::read_to_string(&nav).unwrap_or_default().lines() {
            let f: Vec<&str> = line.splitn(5, '\t').collect();
            let Some(r) = (f.len() == 5).then(|| (f[0].parse().ok(), f[1].parse().ok(), f[2].parse().ok(), f[3].parse().ok())) else { continue };
            let (Some(x0), Some(y0), Some(x1), Some(y1)) = r else { continue };
            if f[4] == "‹hints›" {
                bar = Some((x0, y0, x1, y1));
            } else if f[4].starts_with("‹nav:hint›") {
                keys.push((x0, y0, x1, y1));
            } else if !f[4].starts_with('‹') {
                // Painted before the bar (the probe keeps paint order): the page's own, whatever stands over it.
                strings.push(((x0, y0, x1, y1), f[4].to_string(), bar.is_some()));
            }
        }
        let shot = Shot {
            words: std::fs::read_to_string(&words).unwrap_or_default(),
            faults: std::fs::read_to_string(&boxes).unwrap_or_default(),
            bar,
            strings,
            keys,
            height: pocket_ui::scaled_layout::logical_size(size).1 as i32,
        };
        for f in [png, words, boxes, nav] {
            let _ = std::fs::remove_file(f);
        }
        shot
    }
}

/// Every language pocket-ui has a table for, and English.
fn all_langs() -> Vec<String> {
    let mut langs: Vec<String> = std::fs::read_dir(format!("{ROOT}/assets/i18n")).unwrap().flatten()
        .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".tsv")).filter(|n| !n.contains('-')).map(str::to_string)).collect();
    langs.push("en".to_string());
    langs.sort();
    langs
}

/// Home with no games and files that can't be read (a `.rar`, a copy that stopped). On the Brick at
/// Large text in German the warning made the buttons stack, and the line under them ran into the hint bar and off the
/// bottom edge; the text checks passed, because the bar covers what is under it. Here every string of the page must end
/// above the bar's top and on the screen, on every handheld's screen, Normal and Large, in every language, online,
/// offline, with a failed download's message, while a download runs, and after B (Look around).
#[test]
fn an_empty_home_with_unreadable_files_stays_above_the_hint_bar_on_every_screen_text_size_and_language() {
    let card = Card::new();
    // `disk-error`: a long error from the card, the longest message the page shows.
    let states = ["starter-home:unread", "starter-home:wifi-off:unread", "starter-home:offline:unread", "starter-home:disk-error:unread", "starter-home:busy:unread", "starter-home:around:unread"];
    let mut jobs = Vec::new();
    for lang in all_langs() {
        for size in [(640, 480), (720, 720), (1024, 768), (1240, 1080), (1280, 720)] {
            for text in ["normal", "large"] {
                for state in states {
                    jobs.push((state, lang.clone(), size, text));
                }
            }
        }
    }
    let jobs = std::sync::Mutex::new(jobs);
    let failed = std::sync::Mutex::new(Vec::<String>::new());
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get().min(6)) {
            s.spawn(|| loop {
                let Some((state, lang, size, text)) = jobs.lock().unwrap().pop() else { break };
                let shot = card.shot(state, &lang, size, text);
                let name = format!("{state} {lang} {}x{} {text}", size.0, size.1);
                let mut bad = Vec::new();
                let Some((_, top, _, _)) = shot.bar else {
                    failed.lock().unwrap().push(format!("{name}: no hint bar"));
                    continue;
                };
                for ((x0, y0, x1, y1), s, after_bar) in &shot.strings {
                    // The bar's own keys and words: painted with the bar and inside the box the probe gives each hint
                    // (`‹nav:hint›`); page text painted before it is checked wherever it stands.
                    if *after_bar && shot.keys.iter().any(|(kx0, ky0, kx1, ky1)| x0 >= kx0 && x1 <= kx1 && y0 >= ky0 && *y1 <= ky1 + 8) {
                        continue;
                    }
                    if *y1 > top {
                        bad.push(format!("'{s}' ends at {y1}, under the hint bar's top {top}"));
                    } else if *y1 > shot.height {
                        bad.push(format!("'{s}' runs off the bottom edge"));
                    }
                }
                if !shot.faults.trim().is_empty() {
                    bad.push(format!("text cut or overlapping: {}", shot.faults.trim()));
                }
                if !bad.is_empty() {
                    failed.lock().unwrap().push(format!("{name}: {}", bad.join("; ")));
                }
            });
        }
    });
    let mut failed = failed.into_inner().unwrap();
    failed.sort();
    assert!(failed.is_empty(), "{} page(s) run into the hint bar or off the screen:\n{}", failed.len(), failed.join("\n"));
}

/// The warning on the empty Home speaks of game files, as the shelf's notice does ("Some game files can't be read"), not
/// of "ROM files", names Game check and the key that opens it, and stays on the empty shelf after B.
#[test]
fn an_empty_home_with_unreadable_files_says_game_files_and_how_to_open_game_check() {
    let card = Card::new();
    for state in ["starter-home:unread", "starter-home:around:unread"] {
        let page = card.shot(state, "en", (640, 480), "normal").words;
        let flat = page.lines().collect::<Vec<_>>().join(" ");
        assert!(flat.contains("Some game files couldn't be read.") && !flat.contains("ROM files"), "{state}: {page}");
        assert!(flat.contains("Press Y") && flat.contains("Game check"), "{state}: Y opens Game check: {page}");
        let de = card.shot(state, "de", (640, 480), "normal").words;
        assert!(de.lines().collect::<Vec<_>>().join(" ").contains("Spiele-Check"), "{state}: {de}");
    }
    // Nothing to read on the card: no warning.
    let plain = card.shot("starter-home", "en", (640, 480), "normal").words;
    assert!(!plain.contains("couldn't be read"), "{plain}");
}

/// First start welcome language preview (Right previews live with B Restore, B restores English) and the final
/// "Your 4 buttons" card across EN/DE/ES at 640x480 with zero text-box faults.
#[test]
fn first_start_language_preview_and_your_4_buttons_fit_640x480() {
    let card = Card::new();
    // Run without POCKETUI_LANG (which pins `i18n::set` for snapshot suites) so Right genuinely previews German live.
    let unlocked = |state: &str| {
        let tmp = card.dir.path();
        let (png, words, boxes) = (tmp.join("lang.png"), tmp.join("lang.tsv"), tmp.join("lang.boxes"));
        let _ = std::fs::remove_file(&words);
        let _ = std::fs::remove_file(&boxes);
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        if tmp.join("wl").exists() {
            cmd.env("WAYLAND_DISPLAY", tmp.join("wl"));
        }
        let out = cmd
            .args(["--snapshot", state, png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env_remove("POCKETUI_LANG").env("LC_ALL", "C").env("LANG", "C")
            .env("POCKETUI_SNAPSHOT_SIZE", "640x480")
            .env("POCKETUI_VISIBLE_TEXT", &words)
            .env("POCKETUI_TEXT_BOXES", &boxes)
            .env("POCKETUI_DATA", tmp.join("data"))
            .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
            .output()
            .unwrap();
        assert!(out.status.success() && png.exists(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
        let problems = std::fs::read_to_string(&boxes).unwrap_or_default();
        assert!(problems.trim().is_empty(), "{state} 640x480: text clipped or overlapping: {problems}");
        std::fs::read_to_string(words).unwrap_or_default()
    };
    let preview = unlocked("setup:first:r");
    assert!(sees(&preview, "Willkommen") && sees(&preview, "Wiederherstellen"), "preview in German: {preview}");
    let restored = unlocked("setup:first:rb");
    assert!(sees(&restored, "Welcome to your Pocket") && !sees(&restored, "Restore") && !sees(&restored, "Wiederherstellen"), "restored to English: {restored}");

    // "Your 4 buttons" fits cleanly in EN, DE, and ES at 640x480 with all 4 keys present; the RG28XX names its MENU key.
    for (lang, title, start_hint) in [
        ("en", "Your 4 buttons", "Open Settings from the shelf."),
        ("de", "Deine 4 Tasten", "Einstellungen vom Regal aus öffnen."),
        ("es", "Tus 4 botones", "Abrir Ajustes desde el estante."),
    ] {
        let page = card.screen("setup:first-buttons:device=rg28xx", lang, "640x480");
        assert!(sees(&page, title), "{lang} title missing: {page}");
        assert!(sees(&page, start_hint), "{lang} START line missing: {page}");
        for key in ["A", "B", "START", "MENU"] {
            assert!(page.lines().any(|l| l.trim() == key), "{lang} missing key {key}: {page}");
        }
    }
    // PlayStation button symbols + Large German text on Your 4 buttons: zero text-box faults and no A/B mismatch on preview.
    for (state, lang, size) in [("setup:first-buttons:device=rg28xx", "de", "large"), ("setup:first:r", "en", "normal")] {
        let tmp = card.dir.path();
        let (png, words, boxes) = (tmp.join("ps.png"), tmp.join("ps.tsv"), tmp.join("ps.boxes"));
        let _ = std::fs::remove_file(&words);
        let _ = std::fs::remove_file(&boxes);
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        if tmp.join("wl").exists() {
            cmd.env("WAYLAND_DISPLAY", tmp.join("wl"));
        }
        cmd.args(["--snapshot", state, png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_PROMPTS", "playstation")
            .env("POCKETUI_TEXT_SIZE", size)
            .env("POCKETUI_SNAPSHOT_SIZE", "640x480")
            .env("POCKETUI_VISIBLE_TEXT", &words)
            .env("POCKETUI_TEXT_BOXES", &boxes)
            .env("POCKETUI_DATA", tmp.join("data"))
            .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"));
        if state == "setup:first:r" {
            cmd.env_remove("POCKETUI_LANG").env("LC_ALL", "C").env("LANG", "C");
        } else {
            cmd.env("POCKETUI_LANG", lang);
        }
        let out = cmd.output().unwrap();
        assert!(out.status.success() && png.exists(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
        let problems = std::fs::read_to_string(&boxes).unwrap_or_default();
        assert!(problems.trim().is_empty(), "{state} playstation {lang} {size}: {problems}");
        let shown = std::fs::read_to_string(&words).unwrap_or_default();
        if state == "setup:first:r" {
            assert!(!sees(&shown, "A takes it") && !sees(&shown, "A übernimmt"), "no hardcoded A/B in PlayStation mode: {shown}");
        }
    }
}

/// Help & tools › Shortcuts keeps one rhythm: every row's first line sits on its key the same way, whether the
/// description takes one line or more (a longer one used to begin half a line higher, so the rows after a one-line row
/// sat closer than the rest). Measured on the painted strings in paint order (each key, then its lines): the distance
/// from each row's first line to its key is the same for every row, on six screens in Normal and Large text.
#[test]
fn the_shortcuts_rows_keep_one_rhythm() {
    let card = Card::new();
    let mut wrong = Vec::new();
    for size in [(1024, 768), (640, 480), (1280, 720), (1240, 1080), (720, 720), (1920, 1080)] {
        for text in ["normal", "large"] {
            let shot = card.shot("settings:shortcuts", "en", size, text);
            let page: Vec<(i32, i32, i32, i32)> = shot.strings.iter().filter(|(_, _, after_bar)| !after_bar).map(|(r, _, _)| *r).collect();
            // The descriptions' column: the left edge most strings share (glyph ink may start a pixel or two inside it).
            let xs: Vec<i32> = page.iter().map(|r| r.0).collect();
            let desc_x = xs.iter().copied().max_by_key(|x| xs.iter().filter(|y| (*y - x).abs() <= 3).count()).unwrap_or(0);
            let in_column = |r: &(i32, i32, i32, i32)| (r.0 - desc_x).abs() <= 6;
            let Some(top) = page.iter().filter(|r| in_column(r)).map(|r| r.1).min() else {
                wrong.push(format!("{size:?} {text}: no descriptions painted"));
                continue;
            };
            // Paint order: a key (in its pill, left of the column, below the title), then its description's lines.
            let mut rows: Vec<((i32, i32, i32, i32), Vec<(i32, i32, i32, i32)>)> = Vec::new();
            for r in &page {
                if r.2 <= desc_x - 6 && r.3 > top - 30 {
                    rows.push((*r, Vec::new()));
                } else if in_column(r) {
                    if let Some(row) = rows.last_mut() {
                        row.1.push(*r);
                    }
                }
            }
            if rows.len() < 4 || rows.iter().any(|(_, lines)| lines.is_empty()) {
                wrong.push(format!("{size:?} {text}: rows not found: {rows:?}"));
                continue;
            }
            let mid = |r: &(i32, i32, i32, i32)| (r.1 + r.3) as f32 / 2.0;
            let offsets: Vec<f32> = rows.iter().map(|(key, lines)| mid(&lines[0]) - mid(key)).collect();
            let (lo, hi) = offsets.iter().fold((f32::MAX, f32::MIN), |(lo, hi), o| (lo.min(*o), hi.max(*o)));
            if hi - lo > 3.0 {
                wrong.push(format!("{size:?} {text}: the rows' first lines stand {offsets:?} from their keys"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The first minute on a new handheld, in every language: the welcome, Your games on a card with no games (a handheld with
/// Wi-Fi, one with a second slot, one without Wi-Fi, and Android's handheld view), Your 4 buttons and Home's empty shelf.
/// Each page speaks the player's language (no line the English page shows appears word for word in another language,
/// besides the language names themselves), reads without a dash or a placeholder path ("<system>"), and nothing is cut
/// or overlapping, at 640x480 and on the 720x720 square, in Normal and Large text.
#[test]
fn the_first_minute_speaks_the_players_language_plainly() {
    let card = Card::new();
    // A card with no games at all: an empty system list and nothing in the roms folders.
    let empty = Card::new();
    std::fs::write(empty.dir.path().join("es_systems.cfg"), "<?xml version=\"1.0\"?>\n<systemList>\n</systemList>\n").unwrap();
    // (card, state, Android's handheld view)
    let states: [(&Card, &str, bool); 9] = [
        (&card, "setup:first:device=rg35xx-plus", false),
        (&empty, "setup:first-games:device=rg35xx-plus", false),
        (&empty, "setup:first-games:device=rg35xx-sp", false),
        (&empty, "setup:first-games:device=rg28xx", false),
        (&empty, "setup:first-games", true),
        (&card, "setup:first-buttons:device=rg35xx-plus", false),
        (&card, "setup:first-buttons", true),
        (&card, "starter-home:device=rg35xx-plus", false),
        (&card, "starter-home", true),
    ];
    let render = |c: &Card, state: &str, android: bool, lang: &str, size: &str, text: &str| -> (String, String) {
        let tmp = c.dir.path();
        let i = SHOTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (png, words, boxes) = (tmp.join(format!("m{i}.png")), tmp.join(format!("m{i}.words")), tmp.join(format!("m{i}.boxes")));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        if tmp.join("wl").exists() {
            cmd.env("WAYLAND_DISPLAY", tmp.join("wl"));
        }
        if android {
            cmd.env("POCKETUI_ANDROID_PROFILE", "1");
        }
        let out = cmd
            .args(["--snapshot", state, png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_LANG", lang).env("POCKETUI_TEXT_SIZE", text).env("POCKETUI_SNAPSHOT_SIZE", size)
            .env("POCKETUI_FONTS_DIR", format!("{ROOT}/assets/fonts"))
            .env("POCKETUI_VISIBLE_TEXT", &words).env("POCKETUI_TEXT_BOXES", &boxes)
            .env("POCKETUI_DATA", tmp.join("data"))
            .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
            .output()
            .unwrap();
        assert!(out.status.success() && png.exists(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
        let shown = (std::fs::read_to_string(&words).unwrap_or_default(), std::fs::read_to_string(&boxes).unwrap_or_default());
        for f in [png, words, boxes] {
            let _ = std::fs::remove_file(f);
        }
        shown
    };
    let mut jobs = Vec::new();
    for (si, _) in states.iter().enumerate() {
        for size in ["640x480", "720x720"] {
            for text in ["normal", "large"] {
                for lang in all_langs() {
                    jobs.push((si, size, text, lang));
                }
            }
        }
    }
    // English first: the lines each page shows there are what no other language may show.
    jobs.sort_by_key(|(_, _, _, lang)| lang != "en");
    let english: std::sync::Mutex<std::collections::HashMap<(usize, &str, &str), Vec<String>>> = Default::default();
    let (en_jobs, other_jobs): (Vec<_>, Vec<_>) = jobs.into_iter().partition(|(_, _, _, lang)| lang == "en");
    let names: Vec<&str> = ["English", "Deutsch", "Español", "Português (Brasil)", "Français", "Italiano", "한국어", "简体中文", "Tiếng Việt", "日本語"].to_vec();
    let failed = std::sync::Mutex::new(Vec::<String>::new());
    let placeholder = |l: &str| l.split('<').skip(1).any(|rest| rest.split_once('>').is_some_and(|(inner, _)| !inner.is_empty() && inner.chars().all(|c| c.is_alphanumeric() || c == '_')));
    for (pass, jobs) in [en_jobs, other_jobs].into_iter().enumerate() {
        let jobs = std::sync::Mutex::new(jobs);
        std::thread::scope(|s| {
            for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get().min(6)) {
                s.spawn(|| loop {
                    let Some((si, size, text, lang)) = jobs.lock().unwrap().pop() else { break };
                    let (c, state, android) = states[si];
                    let (words, faults) = render(c, state, android, &lang, size, text);
                    let name = format!("{state}{} {lang} {size} {text}", if android { " (Android)" } else { "" });
                    let lines: Vec<String> = words.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
                    let mut bad = Vec::new();
                    if lines.is_empty() {
                        bad.push("nothing painted".to_string());
                    }
                    if !faults.trim().is_empty() {
                        bad.push(format!("text cut or overlapping: {}", faults.trim()));
                    }
                    for l in &lines {
                        if l.contains('—') || l.contains('–') {
                            bad.push(format!("a dash in '{l}'"));
                        }
                        if placeholder(l) {
                            bad.push(format!("a placeholder in '{l}'"));
                        }
                    }
                    if pass == 0 {
                        english.lock().unwrap().insert((si, size, text), lines);
                    } else if let Some(en) = english.lock().unwrap().get(&(si, size, text)) {
                        // A sentence or a heading, not a key, a number or a name every language writes the same.
                        for l in lines.iter().filter(|l| l.chars().filter(|c| c.is_alphabetic()).count() >= 12 && l.contains(' ') && !names.contains(&l.as_str())) {
                            if en.contains(l) {
                                bad.push(format!("English line '{l}'"));
                            }
                        }
                    }
                    if !bad.is_empty() {
                        failed.lock().unwrap().push(format!("{name}: {}", bad.join("; ")));
                    }
                });
            }
        });
    }
    let mut failed = failed.into_inner().unwrap();
    failed.sort();
    assert!(failed.is_empty(), "{} first-minute page(s) read wrong:\n{}", failed.len(), failed.join("\n"));
}
