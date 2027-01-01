//! "How cozy should it be?" (19.11.2026), the first start's page after the look (`src/cozy_level.rs`): painted by the real
//! program on the screens pocket-ui OS runs on (640x480 H700, 1024x768 Brick, 1280x720 Smart Pro, 1920x1080, the Mini V2's
//! 1240x1080) in every language at Normal and Large text, each level selected: no word cut short, no text off its room or
//! into other text, and the page names its three levels. `FIRST_START_SHOTS=<dir>` keeps the pictures.
//!
//! Needs python3 for the made-up library and, on Linux without a compositor, for scripts/wayland-stub.py.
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

#[test]
fn the_cozy_page_fits_every_screen_language_and_text_size() {
    let tmp_guard = tempfile::Builder::new().prefix("pui-cozy-").tempdir().unwrap();
    let tmp = tmp_guard.path().to_path_buf();
    let status = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), tmp.to_str().unwrap(), "dark"])
        .stdout(std::process::Stdio::null()).status().expect("python3 for scripts/curator-fake-library.py");
    assert!(status.success());
    let socket = tmp.join("wl");
    let _stub = (cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_none_or(|w| w.is_empty())).then(|| {
        let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), socket.to_str().unwrap()]).spawn().expect("python3");
        test_clock::wait_for(|| socket.exists(), std::time::Duration::from_secs(2), "Wayland stub listening");
        Stub(child)
    });
    let bin: PathBuf = std::env::var_os("POCKETUI_NAV_BINARY").map(PathBuf::from).unwrap_or_else(|| env!("CARGO_BIN_EXE_pocket-ui").into());
    let shots = std::env::var_os("FIRST_START_SHOTS").map(PathBuf::from);
    let quick = std::env::var_os("POCKETUI_TEST_QUICK").is_some();
    // The merge gate's sample (a slow suite, `scripts/gate-parts.py` HEAVY): German, the longest, on the Brick, the Smart
    // Pro (four rows and the Seasons row in Large text) and the Mini V2; the nightly run has every screen and language.
    let sizes: &[&str] = if quick { &["1024x768", "1280x720", "1240x1080"] } else { &["640x480", "1024x768", "1280x720", "1920x1080", "1240x1080"] };
    let langs: &[&str] = if quick { &["de"] } else { &["en", "de", "es", "pt", "fr", "it"] };
    let mut failed = Vec::new();
    // What each level brings as each page showed it, per language and level: the same whole text wherever it is shown.
    let mut brings: std::collections::BTreeMap<(String, String), Vec<(String, String)>> = Default::default();
    let mut i = 0;
    for size in sizes {
        for &lang in langs {
            for large in [false, true] {
                // Each level selected: the page opens on Cozy, Up is Plain, Down Everything. A mix of the player's own
                // (the lived-in shelf on, no level has it) adds "As now" and opens there; Up is Everything, Plain is three
                // rows up. Down from Everything is the Seasons row under the levels, with no level lit.
                for (keys, level) in [("", "Cozy"), ("u", "Plain"), ("d", "Everything"), ("dd", "Seasons row"), ("", "As now"), ("u", "mix Everything"), ("uuu", "mix Plain")] {
                    let mix = level == "As now" || level.starts_with("mix");
                    i += 1;
                    let data = tmp.join(format!("data-{i}"));
                    std::fs::create_dir_all(&data).unwrap();
                    for e in std::fs::read_dir(tmp.join("data")).unwrap().flatten() {
                        if e.path().is_file() {
                            std::fs::copy(e.path(), data.join(e.file_name())).unwrap();
                        }
                    }
                    let settings = if mix { r#"{"theme": "shelf", "onboarded": false, "motion": "off", "lived_in": true}"# } else { r#"{"theme": "shelf", "onboarded": false, "motion": "off"}"# };
                    std::fs::write(data.join("settings.json"), settings).unwrap();
                    let (png, boxes, seen) = (tmp.join(format!("{i}.png")), tmp.join(format!("{i}.boxes")), tmp.join(format!("{i}.txt")));
                    let probe = tmp.join(format!("{i}.probe"));
                    let state = if keys.is_empty() { "setup:first-cozy".to_string() } else { format!("setup:first-cozy:{keys}") };
                    let mut cmd = Command::new(&bin);
                    if socket.exists() {
                        cmd.env("WAYLAND_DISPLAY", &socket).env_remove("SWAYSOCK");
                    }
                    let out = cmd.args(["--snapshot", &state, png.to_str().unwrap()])
                        .env("POCKETUI_SNAPSHOT_SIZE", size).env("POCKETUI_SNAPSHOT_FROZEN", "1")
                        .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("POCKETUI_LANG", lang)
                        .env("POCKETUI_TEXT_SIZE", if large { "large" } else { "normal" })
                        .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg")).env("POCKETUI_DATA", &data)
                        .env("POCKETUI_TEXT_BOXES", &boxes).env("POCKETUI_VISIBLE_TEXT", &seen)
                        .env("POCKETUI_NAV_PROBE", &probe).envs(device(size))
                        .output().expect("run pocket-ui");
                    let name = format!("{size} {lang} {} {level}", if large { "large" } else { "normal" });
                    if !out.status.success() {
                        failed.push(format!("{name}: did not render: {}", String::from_utf8_lossy(&out.stderr)));
                        continue;
                    }
                    if let Some(dir) = &shots {
                        std::fs::create_dir_all(dir).unwrap();
                        std::fs::copy(&png, dir.join(format!("cozy-{}.png", name.replace(' ', "-")))).unwrap();
                    }
                    let bad: Vec<String> = std::fs::read_to_string(&boxes).unwrap_or_default().lines()
                        .filter(|l| l.starts_with(['E', 'O', 'V', 'W', 'T'])).map(str::to_string).collect();
                    if !bad.is_empty() {
                        failed.push(format!("{name}: {bad:?}"));
                    }
                    let said = std::fs::read_to_string(&seen).unwrap_or_default();
                    // Nothing cut short with "…" (the French title was, at 1024x768, 19.11.).
                    if let Some(cut) = said.lines().find(|l| l.contains('…')) {
                        failed.push(format!("{name}: cut short: {cut:?}"));
                    }
                    // What a player reads on the page, checked by where it stands: the rows a finger and the pad operate
                    // (`@hit`: the levels and the row under them), the hint bar's keys, and the prose between the rows and
                    // the bar, which is what the selected level brings.
                    let page = Page::read(&probe);
                    // Nothing but the hint bar's own keys and labels in the hint bar: a line that ran under it is cut off
                    // for the player (the German one broken off at "alter" in Large text on the Brick).
                    for (r, s) in page.texts() {
                        if page.bar.is_some_and(|bar| meets(r, &bar)) && !page.in_hint(r) {
                            failed.push(format!("{name}: {s:?} at {r:?} runs into the hint bar {:?}", page.bar.unwrap()));
                        }
                    }
                    if page.bar.is_none() {
                        failed.push(format!("{name}: no hint bar"));
                    }
                    // The lines outside every row, under the first one: what the level brings (and "As now"'s own line),
                    // in reading order. Where they are shown they are whole (compared across all pages below).
                    let mut prose = page.prose();
                    prose.sort_by_key(|(r, _)| (r[1], r[0]));
                    let text = prose.iter().map(|(_, s)| s.trim()).collect::<Vec<_>>().join(" ");
                    // Last on the page, whole and with this device's key: how a game is left (`first_game::LAST_PAGE_LINE`).
                    let pause = pause_line(lang, if *size == "1024x768" && cfg!(feature = "brick") { "MENU" } else { "HOME" });
                    let text = match text.strip_suffix(pause.as_str()) {
                        Some(rest) => rest.trim_end().to_string(),
                        None => {
                            failed.push(format!("{name}: the page doesn't end on {pause:?}: {text:?}"));
                            text
                        }
                    };
                    brings.entry((lang.to_string(), level.to_string())).or_default().push((name.clone(), text.clone()));
                    // On the tall screens in Normal text there is room for it: a selected level says what it brings.
                    if !large && !mix && level != "Seasons row" && size.ends_with("x1080") && text.is_empty() {
                        failed.push(format!("{name}: the selected level doesn't say what it brings"));
                    }
                    page.rows_hold_their_text(&name, &mut failed);
                    // Down from the last level selects the row under the levels: the focus is there, on no level.
                    if level == "Seasons row" && (page.rows.len() < 4 || page.focus.is_some_and(|f| page.rows.iter().map(|r| r[1]).max() != Some(f[1]))) {
                        failed.push(format!("{name}: Down from the last level left the focus at {:?}, not on the row under the levels", page.focus));
                    }
                    if lang == "en" {
                        let words: &[&str] = if mix { &["How cozy should it be?", "Plain", "Cozy", "Everything", "As now"] } else { &["How cozy should it be?", "Plain", "Cozy", "Everything"] };
                        if !mix && said.contains("As now") {
                            failed.push(format!("{name}: As now on a page with no mix of one's own"));
                        }
                        for &w in words {
                            if !said.lines().any(|l| l.contains(w)) {
                                failed.push(format!("{name}: {w:?} not on the page: {said}"));
                            }
                        }
                    }
                }
            }
        }
    }
    // What a level brings is whole wherever it is shown: the text under the rows is one whole line of the program's
    // own texts (the English text, or its translation in the language's table), or, with "As now", the selected row's
    // own line followed by what the level brings. A line left out with no sign of it reads as no such text, also where
    // the shorter one ends on a full stop ("Nothing extra." without the sentence after it).
    for ((lang, level), pages) in &brings {
        let texts = whole_texts(lang);
        assert!(!texts.is_empty(), "no translation table for {lang}");
        let whole = |t: &str| texts.contains(t);
        // Two only with "As now" (the selected row's own line first): on a page of three levels a second text under the
        // rows is something that slipped out of its row.
        let mix = level.starts_with("mix") || level == "As now";
        let two_wholes = |t: &str| mix && texts.iter().any(|a| t.strip_prefix(a.as_str()).is_some_and(|rest| rest.starts_with(' ') && whole(rest.trim_start())));
        for (name, text) in pages {
            if !text.is_empty() && !whole(text) && !two_wholes(text) {
                failed.push(format!("{name} ({lang} {level}): under its rows the page reads {text:?}, which is not a whole text of the program"));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The device a snapshot size stands for: the Brick's 1024x768 with its own type (`type_scale::brick_base` in a
/// `--features brick` build), the others as they are.
fn device(size: &str) -> Vec<(&'static str, &'static str)> {
    if size == "1024x768" { vec![("POCKETUI_DEVICE", "brick")] } else { Vec::new() }
}

/// A frame's record (`POCKETUI_NAV_PROBE`: "x0 y0 x1 y1 <tab> text" ink rectangles and marks, "@hit" the operable rows).
struct Page {
    strings: Vec<([i32; 4], String)>,
    rows: Vec<[i32; 4]>,
    hints: Vec<[i32; 4]>,
    /// The hint bar's own box (`‹hints›`; L2 Aa at the top right is a key too, but not the bar).
    bar: Option<[i32; 4]>,
    /// The selected row's focus mark.
    focus: Option<[i32; 4]>,
}

impl Page {
    fn read(probe: &std::path::Path) -> Self {
        let mut strings = Vec::new();
        let mut rows = Vec::new();
        for l in std::fs::read_to_string(probe).unwrap_or_default().lines() {
            let v: Vec<&str> = l.split('\t').collect();
            let n = |i: usize| v.get(i).and_then(|n| n.parse::<i32>().ok());
            if v[0] == "@hit" {
                if let (Some(a), Some(b), Some(c), Some(d)) = (n(1), n(2), n(3), n(4)) {
                    rows.push([a, b, c, d]);
                }
                continue;
            }
            let v: Vec<&str> = l.splitn(5, '\t').collect();
            let n = |i: usize| v.get(i).and_then(|n| n.parse::<i32>().ok());
            if let (Some(a), Some(b), Some(c), Some(d), Some(s)) = (n(0), n(1), n(2), n(3), v.get(4)) {
                strings.push(([a, b, c, d], s.to_string()));
            }
        }
        let mark = |name: &str| strings.iter().filter(|(_, s)| s == name).map(|(r, _)| *r).collect::<Vec<_>>();
        let focus = mark("‹nav:focus›").into_iter().next();
        // The operable rows; a page that marks only its selection: that row.
        if rows.is_empty() {
            rows = mark("‹nav:row›");
        }
        if rows.is_empty() {
            rows.extend(focus);
        }
        let hints: Vec<[i32; 4]> = strings.iter().filter(|(_, s)| s.starts_with("‹nav:hint›")).map(|(r, _)| *r).collect();
        let bar = mark("‹hints›").into_iter().max_by_key(|r| r[1]);
        Page { strings, rows, hints, bar, focus }
    }

    /// What the player reads: the strings, not the marks.
    fn texts(&self) -> impl Iterator<Item = &([i32; 4], String)> {
        self.strings.iter().filter(|(_, s)| !s.starts_with('‹') && !s.trim().is_empty())
    }

    fn in_hint(&self, r: &[i32; 4]) -> bool {
        self.hints.iter().any(|h| inside(r, h))
    }

    /// The text outside every row and the hint bar, from the first row down: what the selected level brings.
    fn prose(&self) -> Vec<([i32; 4], String)> {
        let top = self.rows.iter().map(|r| r[1]).min().unwrap_or(i32::MAX);
        self.texts().filter(|(r, _)| r[1] >= top && !self.in_hint(r) && !self.rows.iter().any(|row| inside(r, row))).cloned().collect()
    }

    /// The selection shows, and every row holds its name and the text painted in it: no string whose middle is in it
    /// reaches out of it on any side, and no row is left without its name (German names in Large stood 6 px above the
    /// Brick's 86-px rows of "How do you like to play?").
    fn rows_hold_their_text(&self, name: &str, failed: &mut Vec<String>) {
        if self.rows.is_empty() {
            failed.push(format!("{name}: no rows to choose from"));
        }
        if self.focus.is_none() {
            failed.push(format!("{name}: no selected row marked"));
        }
        for row in &self.rows {
            let mut held = 0;
            // Text that touches a row stands inside it: none across its edge (a name that slipped half out of its row,
            // a line under it running in).
            for (r, s) in self.texts().filter(|(r, _)| meets(r, row)) {
                held += 1;
                if r[0] < row[0] || r[1] < row[1] || r[2] > row[2] || r[3] > row[3] {
                    failed.push(format!("{name}: {s:?} at {r:?} reaches out of its row {row:?}"));
                }
            }
            if held == 0 {
                failed.push(format!("{name}: the row at {row:?} shows no name"));
            }
        }
    }
}

/// The line about leaving a game in `lang`, with the pause key's name.
fn pause_line(lang: &str, key: &str) -> String {
    let line = pocket_ui::first_game::LAST_PAGE_LINE;
    let table = std::fs::read_to_string(format!("{ROOT}/assets/i18n/{lang}.tsv")).unwrap_or_default();
    let said = table.lines().filter_map(|l| l.split_once('\t')).find(|(en, _)| *en == line).map_or(line, |(_, tr)| tr);
    said.replace("HOME", key)
}

/// The program's whole texts in `lang` (`assets/i18n/<lang>.tsv`: the English text, a tab, its translation): each
/// side of every line, so English pages compare with the left and translated ones with the right.
fn whole_texts(lang: &str) -> std::collections::HashSet<String> {
    let table = std::fs::read_to_string(format!("{ROOT}/assets/i18n/{}.tsv", if lang == "en" { "de" } else { lang })).unwrap_or_default();
    table.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once('\t'))
        .map(|(en, tr)| if lang == "en" { en } else { tr }).map(|t| t.trim().to_string()).collect()
}

/// `r` and `area` share some pixels.
fn meets(r: &[i32; 4], area: &[i32; 4]) -> bool {
    r[0] < area[2] && area[0] < r[2] && r[1] < area[3] && area[1] < r[3]
}

/// The middle of `r` is in `area`.
fn inside(r: &[i32; 4], area: &[i32; 4]) -> bool {
    let (x, y) = ((r[0] + r[2]) / 2, (r[1] + r[3]) / 2);
    x >= area[0] && x < area[2] && y >= area[1] && y < area[3]
}

/// "How do you like to play?" (`features::paint_profiles`), the first start's page before the look: each row selected in
/// turn, on the screens and in the languages and sizes of the cozy page; the name and the line under it stay in their row,
/// no text into other text or cut by an edge.
#[test]
fn the_play_page_keeps_each_name_in_its_row() {
    let tmp_guard = tempfile::Builder::new().prefix("pui-play-").tempdir().unwrap();
    let tmp = tmp_guard.path().to_path_buf();
    let status = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), tmp.to_str().unwrap(), "dark"])
        .stdout(std::process::Stdio::null()).status().expect("python3 for scripts/curator-fake-library.py");
    assert!(status.success());
    let socket = tmp.join("wl");
    let _stub = (cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_none_or(|w| w.is_empty())).then(|| {
        let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), socket.to_str().unwrap()]).spawn().expect("python3");
        test_clock::wait_for(|| socket.exists(), std::time::Duration::from_secs(2), "Wayland stub listening");
        Stub(child)
    });
    let bin: PathBuf = std::env::var_os("POCKETUI_NAV_BINARY").map(PathBuf::from).unwrap_or_else(|| env!("CARGO_BIN_EXE_pocket-ui").into());
    let shots = std::env::var_os("FIRST_START_SHOTS").map(PathBuf::from);
    let quick = std::env::var_os("POCKETUI_TEST_QUICK").is_some();
    let sizes: &[&str] = if quick { &["1024x768"] } else { &["640x480", "1024x768", "1280x720", "1920x1080"] };
    std::fs::write(tmp.join("data").join("settings.json"), r#"{"theme": "shelf", "onboarded": false, "motion": "off"}"#).unwrap();
    let mut failed = Vec::new();
    for size in sizes {
        for lang in ["en", "de", "fr"] {
            for large in [false, true] {
                for row in 0..5 {
                    let keys = "d".repeat(row);
                    let state = if keys.is_empty() { "setup:play".to_string() } else { format!("setup:play:{keys}") };
                    let (png, boxes, probe) = (tmp.join("play.png"), tmp.join("play.boxes"), tmp.join("play.probe"));
                    let mut cmd = Command::new(&bin);
                    if socket.exists() {
                        cmd.env("WAYLAND_DISPLAY", &socket).env_remove("SWAYSOCK");
                    }
                    let out = cmd.args(["--snapshot", &state, png.to_str().unwrap()])
                        .env("POCKETUI_SNAPSHOT_SIZE", size).env("POCKETUI_SNAPSHOT_FROZEN", "1")
                        .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("POCKETUI_LANG", lang)
                        .env("POCKETUI_TEXT_SIZE", if large { "large" } else { "normal" }).envs(device(size))
                        .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg")).env("POCKETUI_DATA", tmp.join("data"))
                        .env("POCKETUI_TEXT_BOXES", &boxes).env("POCKETUI_NAV_PROBE", &probe)
                        .output().expect("run pocket-ui");
                    let name = format!("{size} {lang} {} row {row}", if large { "large" } else { "normal" });
                    if !out.status.success() {
                        failed.push(format!("{name}: did not render: {}", String::from_utf8_lossy(&out.stderr)));
                        continue;
                    }
                    if let Some(dir) = &shots {
                        std::fs::create_dir_all(dir).unwrap();
                        std::fs::copy(&png, dir.join(format!("play-{}.png", name.replace(' ', "-")))).unwrap();
                    }
                    let bad: Vec<String> = std::fs::read_to_string(&boxes).unwrap_or_default().lines()
                        .filter(|l| l.starts_with(['E', 'O', 'V', 'W', 'T'])).map(str::to_string).collect();
                    if !bad.is_empty() {
                        failed.push(format!("{name}: {bad:?}"));
                    }
                    Page::read(&probe).rows_hold_their_text(&name, &mut failed);
                }
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
