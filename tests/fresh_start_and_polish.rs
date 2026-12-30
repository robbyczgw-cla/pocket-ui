//! What a new player meets first, and the pages around it, as they are painted: the first start ends on the shelf,
//! and on small panels, the 720x720 square and 1920x1080 nothing on the details page, the
//! save card, the Split look, the Cabinet, the play styles and the Lens is cut short, tiny beside its neighbours in Large text
//! or under a toast. Everything is read from the painted frame's record (`POCKETUI_NAV_PROBE`, `POCKETUI_META_LINES`,
//! `POCKETUI_TEXT_BOXES`). Needs python3 for the made-up library.

use std::path::{Path, PathBuf};
use std::process::Command;

include!("common/root.rs");

type Rect = (i32, i32, i32, i32);

struct Stub(std::process::Child);

impl Drop for Stub {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The letters a page is painted with: Barlow, and Retro's two.
const LETTERS: [(&str, &str); 3] = [("barlow", "departure"), ("retro", "departure"), ("retro", "pixelify")];

struct Library {
    dir: tempfile::TempDir,
    _stub: Option<Stub>,
    shots: std::cell::Cell<usize>,
    /// Super Metroid has a scanned back, so its save has a card of its own.
    save_card: bool,
}

#[derive(Clone, Copy)]
struct Look<'a> {
    theme: &'a str,
    size: &'a str,
    large: bool,
    letters: (&'a str, &'a str),
    lang: &'a str,
    env: &'a [(&'a str, &'a str)],
}

const PLAIN: Look = Look { theme: "cabinet", size: "640x480", large: false, letters: LETTERS[0], lang: "en", env: &[] };

struct Page {
    name: String,
    strings: Vec<(Rect, String)>,
    hints: Vec<(Rect, String, String)>,
    bar: Rect,
    /// The selected row.
    focus: Rect,
    /// Each meta line under a game's name: the whole of it, and the lines painted.
    metas: Vec<(String, Vec<String>)>,
    faults: String,
}

impl Page {
    fn at(&self, what: &str) -> Rect {
        self.strings.iter().find(|(_, s)| s.contains(what)).unwrap_or_else(|| panic!("{}: no {what:?} in {:?}", self.name, self.words())).0
    }

    fn has(&self, what: &str) -> bool {
        self.strings.iter().any(|(_, s)| s.contains(what))
    }

    fn words(&self) -> Vec<&str> {
        self.strings.iter().map(|(_, s)| s.as_str()).collect()
    }

    fn keys(&self) -> Vec<(&str, &str)> {
        self.hints.iter().map(|(_, k, l)| (k.as_str(), l.as_str())).collect()
    }

    fn whole(&self) {
        assert!(self.faults.trim().is_empty(), "{}: {}", self.name, self.faults);
    }
}

fn wide(r: Rect) -> i32 {
    r.2 - r.0
}

fn high(r: Rect) -> i32 {
    r.3 - r.1
}

impl Library {
    fn new() -> Library {
        let dir = tempfile::Builder::new().prefix("pui-fresh-").tempdir().unwrap();
        let ok = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), dir.path().to_str().unwrap(), "dark"])
            .stdout(std::process::Stdio::null()).status().expect("python3 for scripts/curator-fake-library.py");
        assert!(ok.success());
        let stub = (cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_none_or(|w| w.is_empty())).then(|| {
            let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), dir.path().join("wl").to_str().unwrap()]).spawn().unwrap();
            test_clock::wait_for(|| dir.path().join("wl").exists(), std::time::Duration::from_secs(2), "Wayland stub listening");
            Stub(child)
        });
        Library { dir, _stub: stub, shots: Default::default(), save_card: false }
    }

    fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    /// `state` as `look` paints it.
    fn page(&self, state: &str, look: Look) -> Page {
        let id = self.shots.replace(self.shots.get() + 1);
        let tmp = self.dir.path();
        let mut settings = serde_json::json!({"theme": look.theme, "onboarded": true, "motion": "off", "appearance": "dark"});
        if self.save_card {
            settings["screenscraper_backs"] = true.into();
            settings["extras"] = serde_json::json!({"progress_from_saves": true});
        }
        std::fs::write(self.data().join("settings.json"), settings.to_string()).unwrap();
        let file = |kind: &str| tmp.join(format!("{id}.{kind}"));
        let (png, nav, metas, boxes) = (file("png"), file("nav"), file("metas"), file("boxes"));
        let bin = std::env::var_os("POCKETUI_NAV_BINARY").map_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui")), PathBuf::from);
        let mut cmd = Command::new(bin);
        if tmp.join("wl").exists() {
            cmd.env("WAYLAND_DISPLAY", tmp.join("wl")).env_remove("SWAYSOCK");
        }
        let out = cmd.args(["--snapshot", state, png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_LANG", look.lang).env("POCKETUI_TEXT_SIZE", if look.large { "large" } else { "normal" })
            .env("POCKETUI_FONT", look.letters.0).env("POCKETUI_RETRO_LETTERS", look.letters.1)
            .env("POCKETUI_SNAPSHOT_SIZE", look.size)
            .env("POCKETUI_NAV_PROBE", &nav).env("POCKETUI_META_LINES", &metas).env("POCKETUI_TEXT_BOXES", &boxes)
            .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg")).env("POCKETUI_DATA", self.data())
            .envs(look.env.iter().copied())
            .output().expect("run pocket-ui");
        let name = format!("{state} {} {} {} {:?} {}", look.theme, look.size, if look.large { "large" } else { "normal" }, look.letters, look.lang);
        assert!(out.status.success() && png.exists(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        if let Some(keep) = std::env::var_os("FRESH_START_SHOTS") {
            std::fs::create_dir_all(&keep).unwrap();
            let file: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
            std::fs::copy(&png, Path::new(&keep).join(format!("{file}.png"))).unwrap();
        }
        let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
        let mut page = Page { name, strings: Vec::new(), hints: Vec::new(), bar: (0, 0, 0, 0), focus: (0, 0, 0, 0), metas: Vec::new(), faults: read(&boxes) };
        for line in read(&nav).lines() {
            let f: Vec<&str> = line.splitn(5, '\t').collect();
            let [a, b, c, d, what] = f[..] else { continue };
            let r = (a.parse().unwrap(), b.parse().unwrap(), c.parse().unwrap(), d.parse().unwrap());
            if what == "‹hints›" {
                page.bar = r;
            } else if what.starts_with("‹nav:focus›") {
                page.focus = r;
            } else if let Some(h) = what.strip_prefix("‹nav:hint›") {
                let (key, word) = h.split_once('\t').unwrap_or((h, ""));
                page.hints.push((r, key.to_string(), word.to_string()));
            } else if !what.starts_with('‹') {
                page.strings.push((r, what.to_string()));
            }
        }
        for line in read(&metas).lines().filter(|l| !l.is_empty()) {
            let mut parts = line.split('\t').map(str::to_string);
            page.metas.push((parts.next().unwrap_or_default(), parts.collect()));
        }
        let _ = std::fs::remove_file(&png);
        page
    }
}

const SQUARE: [(&str, &str); 1] = [("POCKETUI_DEVICE", "rgcubexx")];

/// The two small panels the pages were too narrow on: 640x480, and the 720x720 square.
fn small() -> [(&'static str, &'static [(&'static str, &'static str)]); 2] {
    [("640x480", &[]), ("720x720", &SQUARE)]
}

fn cut(page: &Page) -> Vec<&str> {
    page.words().into_iter().filter(|s| s.trim_end().ends_with('…')).collect()
}

/// The first start's last page is "How cozy should it be?": its A finishes and its dot is the last one. No page with the four
/// buttons comes after it, and Up and Down are named on the Cabinet's own description.
#[test]
fn the_first_start_ends_on_the_shelf_without_a_page_of_buttons() {
    let lib = Library::new();
    for (lang, buttons) in [("en", "Your 4 buttons"), ("de", "Deine 4 Tasten")] {
        for large in [false, true] {
            let look = Look { lang, large, ..PLAIN };
            let page = lib.page("setup:first-cozy", look);
            page.whole();
            assert!(page.keys().contains(&("A", "Finish")), "{}: {:?}", page.name, page.keys());
            // What A does there paints no further page of the first start.
            assert!(!lib.page("setup:first-cozy:a", look).has(buttons), "{}: a page of buttons after the last one", page.name);
        }
    }
    let looks = lib.page("setup:first-look", PLAIN);
    looks.whole();
    let said = looks.words().join(" ");
    assert!(said.contains("Up and Down switch consoles."), "the Cabinet's line says how to reach the consoles: {said}");
}

/// A picture `w` x `h` of one colour at `path`.
fn picture(path: &Path, w: u32, h: u32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut enc = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&vec![90; (w * h * 3) as usize]).unwrap();
}

/// The save slots of a cartridge game have their numbers at every width of the column: under a wide cover on 1920x1080 the
/// boxes were 16 pixels wide, too small for them.
#[test]
fn empty_save_slots_have_their_numbers_on_a_wide_screen_too() {
    let lib = Library::new();
    picture(&lib.data().join("covers/snes/Chrono Trigger (USA).png"), 620, 440);
    for letters in LETTERS {
        for (size, env) in [("640x480", &[][..]), ("1920x1080", &[("POCKETUI_ANDROID_PROFILE", "1")][..])] {
            let page = lib.page("info:split:snes:chrono", Look { size, env, letters, theme: "split", ..PLAIN });
            page.whole();
            for n in 1..=8 {
                assert!(page.strings.iter().any(|(_, s)| *s == n.to_string()), "{}: no number on save slot {n}: {:?}", page.name, page.words());
            }
        }
    }
}

/// The details page in Large text on the small panels: no value ends in dots, and all keys grow alike. One of them alone in
/// a smaller size stood out beside its neighbours.
#[test]
fn the_details_page_keeps_one_size_and_every_value_in_large_text() {
    let lib = Library::new();
    for (size, env) in small() {
        for letters in LETTERS {
            for game in ["gba:advance wars", "ps2:revenge"] {
                let look = Look { size, env, letters, theme: "split", ..PLAIN };
                let (normal, large) = (lib.page(&format!("info:split:{game}"), look), lib.page(&format!("info:split:{game}"), Look { large: true, ..look }));
                large.whole();
                let keys: Vec<&str> = ["Played", "Last", "Status", "Rating", "Save slots", "Saves", "Save"].into_iter()
                    .filter(|k| large.strings.iter().any(|(_, s)| s == k) && normal.strings.iter().any(|(_, s)| s == k)).collect();
                assert!(keys.len() >= 3, "{}: which keys? {:?}", large.name, large.words());
                let exact = |p: &Page, k: &str| wide(p.strings.iter().find(|(_, s)| s == k).unwrap().0) as f32;
                let grown: Vec<f32> = keys.iter().map(|k| exact(&large, k) / exact(&normal, k)).collect();
                let (least, most) = (grown.iter().copied().fold(f32::MAX, f32::min), grown.iter().copied().fold(0.0, f32::max));
                assert!(most / least < 1.08, "{}: some keys stay smaller than others: {keys:?} grew {grown:?}", large.name);
                for (r, s) in &large.strings {
                    // The description may still be on its way.
                    assert!(!s.ends_with('…') || s.contains("Wikipedia") || r.1 < 100, "{}: a value is cut: {s:?}", large.name);
                }
            }
        }
    }
}

/// A developer's name that takes two lines keeps its words: the second line alone ("Systems") is no text of the interface.
#[test]
fn a_name_on_two_lines_of_the_details_page_is_not_translated_in_pieces() {
    let lib = Library::new();
    let page = lib.page("info:split:gba:advance wars", Look { theme: "split", large: true, letters: LETTERS[1], lang: "de", ..PLAIN });
    page.whole();
    assert!(page.has("Entwickler"), "{}: {:?}", page.name, page.words());
    let name = page.words().iter().position(|s| *s == "Intelligent").unwrap_or_else(|| panic!("{}: not on two lines: {:?}", page.name, page.words()));
    assert_eq!(page.words()[name + 1], "Systems", "{}", page.name);
}

/// The save card alone on the screen: its rows grow with Large text as its headline does, and the card is no low strip on the
/// 720x720 square.
#[test]
fn the_save_cards_rows_grow_with_large_text() {
    let mut lib = Library::new();
    lib.save_card = true;
    picture(&lib.data().join("boxbacks/snes/Super Metroid (Japan, USA) (En,Ja).png"), 60, 44);
    for letters in LETTERS {
        for (size, env) in small() {
            let mut env = env.to_vec();
            env.push(("POCKETUI_SNAPSHOT_PROGRESS", "metroid"));
            let look = Look { size, env: &env, letters, ..PLAIN };
            let (normal, large) = (lib.page("spin:snes:super metroid:a,l2", look), lib.page("spin:snes:super metroid:a,l2", Look { large: true, ..look }));
            for page in [&normal, &large] {
                page.whole();
                assert_eq!(cut(page), Vec::<&str>::new(), "{}", page.name);
            }
            // Pixelify's 28 is on one pixel step in both sizes on the square: as large as in Normal, never smaller.
            let one_step = size == "720x720" && letters.1 == "pixelify";
            for row in ["Items", "Gear", "E-Tanks"] {
                let (was, now) = (high(normal.at(row)), high(large.at(row)));
                assert!(now > was || one_step && now == was, "{}: {row} is {now} high, in Normal {was}", large.name);
            }
            // From its first row to its last: a fifth of the page and more.
            let rows = large.at("E-Tanks").3 - large.at("Items").1;
            assert!(size != "720x720" || rows * 7 > large.bar.3, "{}: the rows take {rows} of {}", large.name, large.bar.3);
        }
    }
}

/// Split in Large text on the small panels: a console's headline and a game's line under its name are whole, over the hints.
#[test]
fn split_keeps_the_headline_and_the_line_under_a_name_whole() {
    let lib = Library::new();
    for (size, env) in small() {
        for letters in LETTERS {
            let look = Look { theme: "split", size, env, letters, large: true, ..PLAIN };
            for state in ["shelf:psx:split", "shelf:n64:split", "shelf:gba:split", "home:3"] {
                let page = lib.page(state, look);
                page.whole();
                let (x, top) = (page.bar.2, page.bar.1);
                assert!(x > 0, "{}: no hint bar", page.name);
                // The panel is the page's right part; the rows of the list on the left may end in dots.
                let lines: Vec<&(Rect, String)> = page.strings.iter().filter(|(r, _)| r.0 > x * 2 / 5 && r.1 < top).collect();
                let said = if state == "home:3" { "played" } else { "generation" };
                assert!(lines.iter().any(|(_, s)| s.contains(said)), "{}: no line under the name: {lines:?}", page.name);
                // Down to the first of the facts, whose values have a size and an end of their own (`console_page::fact_value`).
                let facts = lines.iter().filter(|(_, s)| ["Released", "Ended", "Your games"].contains(&s.as_str())).map(|(r, _)| r.1).min().unwrap_or(top);
                for (r, s) in lines {
                    assert!(r.1 >= facts || !s.trim_end().ends_with('…'), "{}: cut: {s:?}", page.name);
                    assert!(r.3 <= top, "{}: {s:?} runs into the hints", page.name);
                }
            }
        }
    }
}

/// The Cabinet's line under the name in Large text on the small panels: whole, and in its own size. It went two sizes down
/// before it took the free line under it, and stayed as small as Normal's.
#[test]
fn the_cabinets_line_under_the_name_grows_with_large_text() {
    let lib = Library::new();
    for (size, env) in small() {
        for letters in LETTERS {
            for state in ["cabinet:", "cabinet:d", "cabinet:dr"] {
                let look = Look { size, env, letters, ..PLAIN };
                let tall = |large: bool| {
                    let page = lib.page(state, Look { large, ..look });
                    page.whole();
                    let (whole, lines) = page.metas.last().cloned().unwrap_or_else(|| panic!("{}: no line under the name", page.name));
                    assert!(!lines.is_empty() && !lines.iter().any(|l| l.ends_with('…')), "{}: {lines:?} of {whole:?}", page.name);
                    lines.iter().map(|l| high(page.at(l))).max().unwrap()
                };
                let (normal, large) = (tall(false), tall(true));
                // Where Retro has one pixel step for both sizes the line is as large as in Normal, never smaller: Pixelify on the
                // square, and a line too long for Departure Mono's next step on 640x480.
                let one_step = [("720x720", "pixelify"), ("640x480", "departure")].contains(&(size, letters.1)) && letters.0 == "retro";
                assert!(large > normal || one_step && large == normal, "{state} {size} {letters:?}: the line is {large} high in Large and {normal} in Normal");
            }
        }
    }
}

/// How you like to play: on a small panel in Large text the rows' lines and the words under them grow with the page and
/// nothing is broken off; on 1920x1080 every name stands clear of its row's top edge.
#[test]
fn the_play_styles_grow_with_the_text_and_say_everything() {
    let lib = Library::new();
    for letters in LETTERS {
        for (size, env) in [("640x480", &[][..]), ("720x720", &SQUARE[..]), ("1920x1080", &[("POCKETUI_ANDROID_PROFILE", "1")][..])] {
            for lang in ["en", "de", "fr"] {
                let look = Look { size, env, letters, lang, ..PLAIN };
                let (normal, large) = (lib.page("setup:play-later:d", look), lib.page("setup:play-later:d", Look { large: true, ..look }));
                for page in [&normal, &large] {
                    page.whole();
                    assert_eq!(cut(page), Vec::<&str>::new(), "{}", page.name);
                    // What choosing it later sets back, to its last word, over the hints.
                    let last = page.strings.iter().filter(|(r, _)| r.3 < page.bar.1).max_by_key(|(r, _)| r.3).unwrap();
                    assert!(last.1.ends_with('.') && last.1.contains("pocket-ui"), "{}: the page ends with {:?}", page.name, last.1);
                }
                let (row, name) = (large.focus, large.strings.iter().filter(|(r, _)| r.1 >= large.focus.1 && r.3 <= large.focus.3).map(|(r, _)| r.1).min());
                let over = name.unwrap_or_else(|| panic!("{}: no name inside its row {row:?}: {:?}", large.name, large.strings)) - row.1;
                assert!(size != "1920x1080" || over >= 10, "{}: the name stands {over} under its row's top edge", large.name);
                if lang == "en" {
                    let line = "Clean shelf, ready out of the box.";
                    // Retro's next pixel step can be too wide for these rows on a small panel: then it keeps Normal's.
                    let one_step = size != "1920x1080" && letters.0 == "retro";
                    let (was, now) = (high(normal.at(line)), high(large.at(line)));
                    assert!(now > was || one_step && now == was, "{}: the rows' lines are {now} high, in Normal {was}", large.name);
                }
            }
        }
    }
}

/// Chinese, Japanese and Korean letters are as tall as their line: the page's heading, the line under it and the first row
/// stay clear of each other with them too, the heading is whole and a row's name and line stay in their row.
#[test]
fn the_play_styles_heading_and_the_line_under_it_stay_apart_in_tall_letters() {
    let lib = Library::new();
    let fonts = format!("{ROOT}/assets/fonts");
    for letters in LETTERS {
        for (size, device) in [("640x480", ""), ("720x720", "rgcubexx"), ("1024x768", "brick")] {
            for lang in ["zh", "ja", "ko"] {
                for large in [false, true] {
                    let env = [("POCKETUI_FONTS_DIR", fonts.as_str()), ("POCKETUI_DEVICE", device)];
                    let env = if device.is_empty() { &env[..1] } else { &env[..] };
                    let page = lib.page("setup:play-later:d", Look { size, env, letters, lang, large, ..PLAIN });
                    page.whole();
                    assert_eq!(cut(&page), Vec::<&str>::new(), "{}", page.name);
                    let mut over: Vec<&(Rect, String)> = page.strings.iter().filter(|(r, _)| r.3 <= page.focus.1).collect();
                    over.sort_by_key(|(r, _)| r.1);
                    let [(head, _), (line, words)] = over[..] else { panic!("{}: over the rows {over:?}", page.name) };
                    assert!(!words.is_ascii(), "{}: painted in English: {words:?}", page.name);
                    assert!(line.1 - head.3 >= 6, "{}: {} between the heading {head:?} and its line {line:?}", page.name, line.1 - head.3);
                    assert!(page.focus.1 - line.3 >= 6, "{}: {} between the line {line:?} and the rows {:?}", page.name, page.focus.1 - line.3, page.focus);
                    let row = page.focus;
                    let inside: Vec<_> = page.strings.iter().filter(|(r, _)| r.0 >= row.0 && r.2 <= row.2 && r.1 < row.3 && r.3 > row.1).collect();
                    assert_eq!(inside.len(), 2, "{}: a name and its line in the row {row:?}: {inside:?}", page.name);
                    assert!(inside.iter().all(|(r, _)| r.1 >= row.1 && r.3 <= row.3), "{}: out of the row {row:?}: {inside:?}", page.name);
                    // What the way turns on, under the last row: clear of that row's line.
                    let mut under: Vec<_> = page.strings.iter().filter(|(r, _)| r.1 >= row.3 && r.3 < page.bar.1).collect();
                    under.sort_by_key(|(r, _)| r.1);
                    let words = under.iter().position(|(r, _)| r.0 < row.0 + 20).unwrap_or_else(|| panic!("{}: no words under the rows: {under:?}", page.name));
                    assert!(words > 0 && under[words].0.1 - under[words - 1].0.3 >= 6, "{}: the words touch the last row: {under:?}", page.name);
                }
            }
        }
    }
}

/// A toast in the Lens stands over the hints as on Home, never on the page's name and the clock; and Home's own
/// explanations stay on Home.
#[test]
fn a_toast_in_the_lens_leaves_its_name_and_the_clock_free() {
    let lib = Library::new();
    for (size, env) in [("640x480", &[][..]), ("1920x1080", &[("POCKETUI_ANDROID_PROFILE", "1")][..])] {
        for letters in [LETTERS[0], LETTERS[2]] {
            let look = Look { size, env, letters, large: true, ..PLAIN };
            let plain = lib.page("curator:lens", look);
            let mut tv = env.to_vec();
            tv.push(("POCKETUI_SNAPSHOT_TV", "1"));
            let said = lib.page("curator:lens:toasted", Look { env: &tv, ..look });
            said.whole();
            let toast = said.at("Showing on the TV");
            assert!(plain.bar.1 > 0 && toast.1 > plain.bar.1 - 80, "{}: the toast stands at {toast:?}, the hints at {:?}", said.name, plain.bar);
            let home = lib.page("curator:lens:toasted", look);
            assert!(!home.has("Open means your moment is waiting"), "{}: Home's note went along: {:?}", home.name, home.words());
        }
    }
}

/// The Lens on 640x480 in Large text: Save shelf is on the filters bar, Exclude on the values bar, and Clear beside either after a pick.
#[test]
fn the_lens_shows_its_own_keys_in_large_text() {
    let lib = Library::new();
    for (size, env) in small() {
        for letters in LETTERS {
            let look = Look { size, env, letters, large: true, ..PLAIN };
            let nothing = lib.page("curator:lens", look);
            nothing.whole();
            assert!(nothing.keys().contains(&("X", "Save shelf")), "{}: {:?}", nothing.name, nothing.keys());
            let picked = lib.page("curator:lens:aa", look);
            picked.whole();
            for key in [("X", "Exclude"), ("Y", "Clear")] {
                assert!(picked.keys().contains(&key), "{}: no {key:?}: {:?}", picked.name, picked.keys());
            }
            let back = lib.page("curator:lens:aal", look);
            back.whole();
            for key in [("X", "Save shelf"), ("Y", "Clear")] {
                assert!(back.keys().contains(&key), "{}: no {key:?}: {:?}", back.name, back.keys());
            }
        }
    }
}
