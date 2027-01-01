//! A list that scrolls uses the screen down to its explanation (the TrimUI Brick's hand test, 17.11.2026): the pause menu's Options showed
//! five rows over a third of an empty screen, Settings → Look five rows over the room of two lines kept for a line that
//! stood beside the hint bar. The Options page kept five lines for every explanation, Settings two for any that did not
//! fit beside the hints.
//!
//! The real program paints the pages of the pause menu and every category of Settings, on every screen, in every language,
//! Barlow and Retro, Normal and Large text, with the selection on each row in turn. Where the list scrolls (`kit::scrollbar`
//! marks its window, `nav_probe::LIST`), nothing under the window (the explanation, the hint bar) reaches into it, and on
//! the row whose explanation is the tallest the space between the window and that explanation's first line is less than a
//! row (and `MARGIN`): the room kept under a list is never more than its tallest explanation takes.
//!
//! One pocket-ui paints page after page (`common/batch.rs`), one for the screens and one for Android's handheld view;
//! `POCKETUI_BATCH_CHECK=1` paints each page by its own too and fails where they differ.

use std::path::{Path, PathBuf};
use std::process::Command;

include!("common/root.rs");
#[path = "common/batch.rs"]
mod batch;

struct Stub(std::process::Child);

impl Drop for Stub {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

const SCREENS: [&str; 7] = ["640x480", "720x720", "960x544", "1024x768", "1240x1080", "1280x720", "1920x1080"];
/// Every state of a page in every language is a lot of pictures: the longest languages everywhere, all six on the Brick.
const LONG_LANGS: [&str; 3] = ["en", "de", "fr"];
const LANGS: [&str; 6] = ["en", "de", "fr", "es", "it", "pt"];
/// Barlow, and Retro (its pixel font).
const STYLES: [(&str, &str); 2] = [("off", "barlow"), ("on", "retro")];
const SIZES: [&str; 2] = ["normal", "large"];

/// How many categories `SETTINGS_GROUPS` in main.rs has (as tests/settings_tabbar_stable.rs reads it).
fn groups() -> usize {
    let main = std::fs::read_to_string(format!("{ROOT}/src/main.rs")).unwrap();
    let decl = main.split("const SETTINGS_GROUPS: [(&str, &[SettingsRow]); ").nth(1).expect("SETTINGS_GROUPS in main.rs");
    decl.split(']').next().unwrap().trim().parse().expect("SETTINGS_GROUPS' length")
}

/// One painted string or mark: its box and the string.
type Placed = ((i32, i32, i32, i32), String);

/// One page: a combination of screen, language, style and text size, and the state.
#[derive(Clone)]
struct Page {
    what: String,
    /// None: Android's handheld view.
    screen: Option<String>,
    lang: String,
    retro: &'static str,
    font: &'static str,
    size: String,
    state: String,
}

impl Page {
    /// The combination's pages have its environment; `screen` None: Android's handheld view.
    fn of(screen: Option<&str>, lang: &str, (retro, font): (&'static str, &'static str), size: &str) -> Page {
        Page {
            what: format!("{} {lang} {font} {size}", screen.unwrap_or("android")),
            screen: screen.map(str::to_string),
            lang: lang.to_string(),
            retro,
            font,
            size: size.to_string(),
            state: String::new(),
        }
    }

    /// `:device=…` of Android's handheld view, as the state says it.
    fn suffix(&self) -> &'static str {
        if self.screen.is_some() { "" } else { ":device=odin2mini" }
    }

    fn at(&self, state: &str) -> Page {
        Page { state: state.to_string(), ..self.clone() }
    }

    fn name(&self) -> String {
        format!("{} {}", self.what, self.state)
    }

    /// The page's navigation record, from a process of its own. `picture`: where its PNG goes; None: painted and recorded
    /// the same, no PNG.
    fn paint(&self, card: &Card, picture: Option<&Path>) -> Result<Vec<Placed>, String> {
        let (png, probe) = files(card);
        let png = picture.map_or(png, Path::to_path_buf);
        let mut cmd = command(card, self.screen.is_none(), &card.dir.path().join("data"));
        cmd.args(["--snapshot", &format!("{}{}", self.state, self.suffix()), png.to_str().unwrap()])
            .env("POCKETUI_NAV_PROBE", &probe)
            .env("POCKETUI_SNAPSHOT_PNG", if picture.is_some() { "1" } else { "0" })
            .envs([("POCKETUI_LANG", &self.lang[..]), ("POCKETUI_RETRO", self.retro), ("POCKETUI_FONT", self.font), ("POCKETUI_TEXT_SIZE", &self.size)]);
        if let Some(screen) = &self.screen {
            cmd.env("POCKETUI_SNAPSHOT_SIZE", screen);
        }
        painted(&cmd.output().unwrap(), &png, picture.is_some())?;
        record(&probe)
    }
}

/// A picture and a navigation record of their own for one render.
fn files(card: &Card) -> (PathBuf, PathBuf) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let (dir, n) = (card.dir.path(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    (dir.join(format!("page-{n}.png")), dir.join(format!("page-{n}.tsv")))
}

/// pocket-ui with what every page of the screens, or of Android's handheld view, shares.
fn command(card: &Card, android: bool, data: &Path) -> Command {
    let mut cmd = Command::new(std::env::var_os("POCKETUI_NAV_BINARY").unwrap_or_else(|| env!("CARGO_BIN_EXE_pocket-ui").into()));
    cmd.env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("POCKETUI_SOUND_QUANTUM", "0")
        .env("POCKETUI_DATA", data).env("POCKETUI_ES_SYSTEMS", card.dir.path().join("es_systems.cfg"));
    if android {
        cmd.env("POCKETUI_ANDROID_PROFILE", "1");
    }
    if let Some(wl) = card.wl() {
        cmd.env("WAYLAND_DISPLAY", wl);
    }
    cmd
}

/// The navigation record of a render, which goes.
fn record(probe: &Path) -> Result<Vec<Placed>, String> {
    let placed = nav_record(probe)?;
    let _ = std::fs::remove_file(probe);
    Ok(placed)
}

fn copy(from: &Path, to: &Path) {
    assert!(Command::new("cp").arg("-r").args([from, to]).status().unwrap().success(), "copy {}", from.display());
}

/// A pocket-ui that paints page after page, restarted where the view changes between the screens and Android.
#[derive(Default)]
struct Painter(Option<(bool, batch::Batch)>);

impl Painter {
    /// `page`'s navigation record.
    fn paint(&mut self, card: &Card, page: &Page) -> Result<Vec<Placed>, String> {
        match self.batched(card, page) {
            Ok(placed) => {
                if batch::check() {
                    let alone = page.paint(card, None);
                    if alone.as_ref() != Ok(&placed) {
                        return Err(format!("a run of its own differs: batch {placed:?}, own {alone:?}"));
                    }
                }
                Ok(placed)
            }
            Err(why) => {
                self.0 = None;
                page.paint(card, None)?;
                Err(format!("the batch could not paint it, a run of its own could: {why}"))
            }
        }
    }

    fn batched(&mut self, card: &Card, page: &Page) -> Result<Vec<Placed>, String> {
        let android = page.screen.is_none();
        if self.0.as_ref().is_none_or(|p| p.0 != android) {
            drop(self.0.take());
            // Its own copy of the data folder.
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let data = card.dir.path().join(format!("data-batch-{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
            copy(&card.dir.path().join("data-made"), &data);
            let mut cmd = command(card, android, &data);
            cmd.env("POCKETUI_NAV_PROBE", card.dir.path().join("batch.tsv"));
            if android {
                // What `:device=…` says, for the whole process.
                cmd.env("POCKETUI_DEVICE", "odin2mini");
            }
            for per_page in ["POCKETUI_SNAPSHOT_SIZE", "POCKETUI_LANG", "POCKETUI_TEXT_SIZE", "POCKETUI_FONT", "POCKETUI_RETRO"] {
                cmd.env_remove(per_page);
            }
            self.0 = Some((android, batch::Batch::start(cmd, false)));
        }
        let (png, probe) = files(card);
        self.0.as_mut().unwrap().1.paint(&batch::Line {
            state: &format!("{}{}", page.state, page.suffix()),
            resolution: page.screen.as_deref().unwrap_or(""),
            lang: &page.lang,
            font: page.font,
            retro: page.retro,
            letters: "departure",
            text_size: &page.size,
            png: &png,
            probe: Some(&probe),
            ..batch::Line::default()
        })?;
        record(&probe)
    }
}

/// One thing wrong: the page, what its message begins with, the words.
struct Fault {
    page: Page,
    begins: String,
    words: String,
}

impl Fault {
    fn on(page: &Page, words: String) -> Fault {
        Fault { begins: page.name(), page: page.clone(), words }
    }

    fn message(&self) -> String {
        format!("{}: {}", self.begins, self.words)
    }
}

/// Whether the snapshot painted its page: it says exactly once where the picture went (`wrote <png>`), or that it left it
/// out (`no png <png>`), and the file is there or not accordingly.
fn painted(out: &std::process::Output, png: &Path, with_png: bool) -> Result<(), String> {
    if !out.status.success() {
        return Err(format!("didn't render: {}", String::from_utf8_lossy(&out.stderr)));
    }
    let want = format!("{} {}", if with_png { "wrote" } else { "no png" }, png.display());
    let said = String::from_utf8_lossy(&out.stdout).lines().filter(|l| *l == want).count();
    if said != 1 || png.exists() != with_png {
        return Err(format!("said {want:?} {said} times, its file is {}", if png.exists() { "there" } else { "not there" }));
    }
    Ok(())
}

/// Every string and mark of the navigation record (`POCKETUI_NAV_PROBE`) with its place: left, top, right, bottom. A
/// missing, empty or torn one is a fault: it would pass as a page with nothing on it.
fn nav_record(probe: &Path) -> Result<Vec<Placed>, String> {
    let text = std::fs::read_to_string(probe).map_err(|e| format!("no navigation record: {e}"))?;
    if text.trim().is_empty() || !text.ends_with('\n') {
        return Err(format!("the navigation record is {}", if text.trim().is_empty() { "empty" } else { "torn" }));
    }
    text.lines().map(|l| {
        // Five fields: a hint's own text has a tab too.
        let mut p = l.splitn(5, '\t');
        let mut n = || p.next()?.parse::<i32>().ok();
        let r = (|| Some((n()?, n()?, n()?, n()?)))();
        r.zip(p.next()).map(|(r, s)| (r, s.to_string())).ok_or_else(|| format!("a torn line in the navigation record: {l:?}"))
    }).collect()
}

/// The faults (the case, the message) as the red run says them. The checks read only the painter's records, so a snapshot
/// encodes no picture (`POCKETUI_SNAPSHOT_PNG=0`); each case with a fault is painted exactly once more with it (`take`
/// renders it into the path it gets), into a folder that outlives the test, and the message names it. The fault stays,
/// whatever the second take shows.
fn with_pictures(faults: Vec<(&Page, String)>, name: impl Fn(&Page) -> String, take: impl Fn(&Page, &Path) -> Result<(), String> + Sync) -> Vec<String> {
    if faults.is_empty() {
        return Vec::new();
    }
    // Said before the pictures are taken: a run stopped at its time limit has them.
    for (_, message) in &faults {
        eprintln!("{message}");
    }
    let dir = tempfile::Builder::new().prefix("pui-listspace-red-").tempdir().unwrap().keep(); // test-tmp-ok: a red run's pictures
    let mut cases: Vec<(String, &Page, PathBuf)> = Vec::new();
    for (case, _) in &faults {
        let name = name(case);
        if !cases.iter().any(|c| c.0 == name) {
            let file: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
            let png = dir.join(format!("{:02}-{file}.png", cases.len()));
            cases.push((name, case, png));
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let words = std::sync::Mutex::new(std::collections::BTreeMap::new());
    std::thread::scope(|s| {
        for _ in 0..4.min(cases.len()) {
            s.spawn(|| {
                while let Some((name, case, png)) = cases.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let taken = take(case, png);
                    let said = match (pocket_ui::image::load_image(png), taken) {
                        (Some(_), Ok(())) => format!("[picture: {}]", png.display()),
                        (Some(_), Err(e)) => format!("[picture: {}; again: {e}]", png.display()),
                        (None, taken) => format!("[no picture: {}]", taken.err().unwrap_or_else(|| "it can't be read".into())),
                    };
                    words.lock().unwrap().insert(name.clone(), said);
                }
            });
        }
    });
    let words = words.into_inner().unwrap();
    faults.iter().map(|(case, message)| format!("{message} {}", words[&name(case)])).collect()
}

/// The gap a page leaves under its rows may be this much more than a row: the space kept clear above the explanation.
const MARGIN: i32 = 24;

/// Under a list that scrolls: the window of its rows (`‹nav:list›`), a row's height (the focus mark's), and the first thing
/// under the window (the explanation's first line or the hint bar: strings and the bar that don't lie inside the
/// window): the window's bottom, the row, that thing's top and name. `Err` when something under it reaches into the rows.
fn under_list(placed: &[Placed]) -> Option<Result<(i32, i32, i32, String), String>> {
    let window = placed.iter().find(|(_, s)| s == "‹nav:list›").map(|(r, _)| *r)?;
    let row = placed.iter().filter(|(_, s)| s == "‹nav:focus›").map(|(r, _)| r.3 - r.1).max()?;
    let (top, bottom) = (window.1, window.3);
    let under = placed
        .iter()
        .filter(|(r, s)| {
            let text = !s.starts_with('‹') && !s.trim().is_empty() && r.3 > r.1;
            (s.starts_with("‹hints") || text) && r.3 > bottom && r.1 >= top
        })
        .min_by_key(|(r, _)| r.1)?;
    if under.0 .1 < bottom {
        return Some(Err(format!("\"{}\" at {}..{} reaches into the rows, which end at {bottom}", under.1, under.0 .1, under.0 .3)));
    }
    Some(Ok((bottom, row, under.0 .1, under.1.clone())))
}

struct Card {
    dir: tempfile::TempDir,
    _stub: Option<Stub>,
}

impl Card {
    fn new() -> Card {
        let dir = tempfile::Builder::new().prefix("pui-listspace-").tempdir().unwrap();
        let ok = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), dir.path().to_str().unwrap(), "dark"]).stdout(std::process::Stdio::null()).status().unwrap();
        assert!(ok.success());
        // The library as made, for the batches to copy: the runs of their own write into `data` while others start.
        copy(&dir.path().join("data"), &dir.path().join("data-made"));
        let stub = (cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_none_or(|w| w.is_empty())).then(|| {
            let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), dir.path().join("wl").to_str().unwrap()]).spawn().unwrap();
            test_clock::wait_for(|| dir.path().join("wl").exists(), std::time::Duration::from_secs(4), "Wayland stub listening");
            Stub(child)
        });
        Card { dir, _stub: stub }
    }

    fn wl(&self) -> Option<PathBuf> {
        let wl = self.dir.path().join("wl");
        wl.exists().then_some(wl)
    }
}

/// The pages of one screen, language, style and text size. `screen` None: Android's handheld view.
fn check(card: &Card, painter: &mut Painter, screen: Option<&str>, lang: &str, style: (&'static str, &'static str), size: &str) -> Vec<Fault> {
    let combo = Page::of(screen, lang, style, size);
    // Each page with the selection on every row in turn (the room under the rows is the tallest explanation's, kept for
    // every row so the list doesn't move): the pause menu's Options, Speed, rumble, fan (Earlier states' three lines), a
    // core's options, every category of Settings. A state past the last row shows the last row again.
    let mut pages: Vec<(String, Vec<String>)> = vec![
        ("options".into(), (0..10).map(|r| format!("options:{r}")).collect()),
        ("extras".into(), (0..10).map(|r| format!("extras:{r}")).collect()),
        ("emulator".into(), (0..12).map(|r| format!("emulator:{r}")).collect()),
    ];
    for g in 0..groups() {
        pages.push((format!("settings:{g}"), (0..14).map(|r| format!("settings:{g}:{r}")).collect()));
    }
    let mut failures = Vec::new();
    for (page, states) in pages {
        let mut tightest: Option<(i32, Page, String)> = None;
        let mut before: Option<Vec<Placed>> = None;
        for state in states {
            let shown = combo.at(&state);
            // A page that can't be read says nothing about the list's end: the next row is looked at.
            let placed = match painter.paint(card, &shown) {
                Ok(placed) => placed,
                Err(e) => {
                    failures.push(Fault::on(&shown, e));
                    continue;
                }
            };
            // Past the last row (the same picture again, or no selection): the page is done.
            if before.as_ref() == Some(&placed) || !placed.iter().any(|(_, s)| s == "‹nav:focus›") {
                break;
            }
            match under_list(&placed) {
                Some(Err(bad)) => failures.push(Fault::on(&shown, bad)),
                Some(Ok((bottom, row, next, name))) => {
                    let gap = next - bottom - row;
                    if tightest.as_ref().is_none_or(|t| gap < t.0) {
                        tightest = Some((gap, shown, format!("{state}: {} px between the last row (ends at {bottom}) and \"{name}\" at {next}, a row is {row}", next - bottom)));
                    }
                }
                None => {}
            }
            before = Some(placed);
        }
        if let Some((gap, shown, how)) = tightest {
            if gap >= MARGIN {
                failures.push(Fault { begins: format!("{} {page}", combo.what), page: shown, words: format!("room for another row under the list on every row; at its closest {how}") });
            }
        }
    }
    failures
}

/// The hint bar of every page sits `kit::HINT_GAP` over the screen's bottom edge, as tall as `kit::hint_h` at the text size
/// at least, flatter than the old bar (since 18.11.2026: 62 px, keys of 44, 10 over the edge, where it was 90, 60 and 30), and nothing runs into it: no
/// row, no focus mark, no string but its own keys and words. `screen` None: Android's handheld view (no canvas size to
/// check the gap against there, only the overlaps).
fn check_hint_bar(card: &Card, painter: &mut Painter, screen: Option<&str>, lang: &str, style: (&'static str, &'static str), size: &str) -> Vec<Fault> {
    let combo = Page::of(screen, lang, style, size);
    // The canvas the page is laid out on (640x480 and 720x720 at their double, `scaled_layout`).
    let canvas_h = screen.map(|s| {
        let (w, h) = s.split_once('x').map(|(w, h)| (w.parse().unwrap(), h.parse().unwrap())).unwrap();
        pocket_ui::scaled_layout::logical_size((w, h)).1 as i32
    });
    let text_size = match size {
        "large" | "medium" => pocket_ui::type_scale::TextSize::Large,
        _ => pocket_ui::type_scale::TextSize::Normal,
    };
    pocket_ui::type_scale::set(text_size);
    // On the page's canvas: under 960 lines (the Brick's 768) the bar keeps 960's share (`kit::chrome`).
    let bar_h = pocket_ui::kit::hint_h(canvas_h.unwrap_or(1080));
    pocket_ui::type_scale::set(pocket_ui::type_scale::TextSize::Normal);
    let mut states: Vec<String> = ["home", "shelf:snes:shelf:games:0", "shelf:snes:cabinet:games:0", "info:split:gb:link", "options:0", "extras:2", "emulator"].iter().map(|s| s.to_string()).collect();
    states.extend((0..groups()).map(|g| format!("settings:{g}:0")));
    let mut failures = Vec::new();
    for state in states {
        let shown = combo.at(&state);
        let placed = match painter.paint(card, &shown) {
            Ok(placed) => placed,
            Err(e) => {
                failures.push(Fault::on(&shown, e));
                continue;
            }
        };
        let Some(bar) = placed.iter().find(|(_, s)| s.starts_with("‹hints")).map(|(r, _)| *r) else {
            failures.push(Fault::on(&shown, "no hint bar".into()));
            continue;
        };
        if let Some(ch) = canvas_h {
            let gap = pocket_ui::kit::chrome(pocket_ui::kit::HINT_GAP, ch);
            if ch - bar.3 != gap {
                failures.push(Fault::on(&shown, format!("the hint bar ends {} px over the bottom edge, not {gap}", ch - bar.3)));
            }
        }
        // At least `hint_h` at the text size, and flatter than the old bar (`kit::PILL`) on every panel; wide panels scale
        // the page and its bar with it (`type_scale::wide_page`), so no exact height.
        if bar.3 - bar.1 < bar_h || bar.3 - bar.1 >= pocket_ui::kit::PILL {
            failures.push(Fault::on(&shown, format!("the hint bar is {} px high: under {bar_h} or not flatter than {}", bar.3 - bar.1, pocket_ui::kit::PILL)));
        }
        let inside = |r: &(i32, i32, i32, i32)| r.0 >= bar.0 && r.2 <= bar.2 && r.1 >= bar.1 && r.3 <= bar.3;
        let meets = |r: &(i32, i32, i32, i32)| r.0 < bar.2 && r.2 > bar.0 && r.1 < bar.3 && r.3 > bar.1;
        for (r, s) in &placed {
            let mark = s.starts_with('‹');
            let counts = s == "‹nav:row›" || s == "‹nav:focus›" || (!mark && !s.trim().is_empty() && r.3 > r.1);
            if counts && meets(r) && !inside(r) {
                failures.push(Fault::on(&shown, format!("\"{s}\" at {r:?} runs into the hint bar at {bar:?}")));
            }
        }
    }
    failures
}

/// The merge gate's sample (`POCKETUI_TEST_QUICK`, scripts/gate-parts.py): the tightest combination, German in Retro at
/// Large text, on 640x480, 1024x768 and Android's handheld view; the nightly run and a change to the pages' painters run the
/// whole matrix (221 to 346 s in a merge gate, the test audit of 18.11.2026).
fn sampled(combos: &mut Vec<(Option<&'static str>, &'static str, (&'static str, &'static str), &'static str)>) {
    if std::env::var_os("POCKETUI_TEST_QUICK").is_some() {
        combos.retain(|(screen, lang, style, size)| matches!(screen, None | Some("640x480") | Some("1024x768")) && *lang == "de" && *style == STYLES[1] && *size == "large");
        assert!(!combos.is_empty(), "the sample keeps a combination");
    }
}

/// `check` for every combination, four at a time.
fn check_all(card: &Card, combos: Vec<(Option<&'static str>, &'static str, (&'static str, &'static str), &'static str)>) {
    check_all_with(card, combos, check)
}

type Check = fn(&Card, &mut Painter, Option<&str>, &str, (&'static str, &'static str), &str) -> Vec<Fault>;

/// `check` (or another check of one combination) for every combination, four at a time.
fn check_all_with(card: &Card, mut combos: Vec<(Option<&'static str>, &'static str, (&'static str, &'static str), &'static str)>, check: Check) {
    sampled(&mut combos);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failures = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(&(screen, lang, style, size)) = combos.get(i) else { break };
                // A process for each combination: its pages come in the same order on every run.
                let found = check(card, &mut Painter::default(), screen, lang, style, size);
                failures.lock().unwrap().extend(found);
            });
        }
    });
    let failures: Vec<Fault> = failures.into_inner().unwrap();
    let failures = with_pictures(failures.iter().map(|f| (&f.page, f.message())).collect(), Page::name, |page, png| page.paint(card, Some(png)).map(|_| ()));
    assert!(failures.is_empty(), "{} faults:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn a_list_that_scrolls_reaches_down_to_its_explanation_on_every_screen() {
    let card = Card::new();
    let mut combos = Vec::new();
    for screen in SCREENS {
        for lang in if screen == "1024x768" { &LANGS[..] } else { &LONG_LANGS[..] } {
            for style in STYLES {
                for size in SIZES {
                    combos.push((Some(screen), *lang, style, size));
                }
            }
        }
    }
    check_all(&card, combos);
}

#[test]
fn a_list_that_scrolls_reaches_down_to_its_explanation_in_androids_handheld_view() {
    let card = Card::new();
    let mut combos = Vec::new();
    for lang in LONG_LANGS {
        for style in STYLES {
            for size in SIZES {
                combos.push((None, lang, style, size));
            }
        }
    }
    check_all(&card, combos);
}

#[test]
fn the_hint_bar_sits_at_the_bottom_edge_and_nothing_runs_into_it() {
    let card = Card::new();
    let mut combos = Vec::new();
    for screen in SCREENS {
        for style in STYLES {
            for size in SIZES {
                combos.push((Some(screen), "en", style, size));
            }
        }
        combos.push((Some(screen), "de", STYLES[1], "large"));
    }
    for style in STYLES {
        combos.push((None, "de", style, "large"));
    }
    check_all_with(&card, combos, check_hint_bar);
}
