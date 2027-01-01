//! One hint bar on every page (docs/DESIGN.md "Hint bar"): the shelf's pages, the game card,
//! the console pages, search, Curator, the first start, Settings, the quick settings and the pause menus all show their
//! keys in the same dark pill at the bottom right, the same height, the same distance from the screen's edges (flat since
//! 18.11.2026: `kit::HINT_GAP` over the bottom edge, `kit::HINT_H` high at Normal text), in every
//! look, in the plain and the Retro style, in English, German and Spanish, from 640x480 to 1920x1080.
//!
//! What a player sees is read from the frame's record (`POCKETUI_NAV_PROBE`: the bar's box `‹hints›` and one mark per
//! hint, key and word): where the bar is and how big, that no hint is a key without its word, and that no text runs into it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

include!("common/root.rs");

/// The pages that change with the look (the shelf and what hangs off it), and the pages that don't.
const BY_LOOK: &[&str] = &["home", "home:-2", "shelf:gba:shelf", "shelf:psx:split", "cabinet:dd", "big-shelf", "info:split:snes:chrono", "console:gba",
    "search:results:mario", "curator:home:shelf:shelf", "starter-home"];
const SAME: &[&str] = &["setup:first", "setup:first-games", "settings", "settings:advanced:2", "sys:quick", "menu:pocket-core", "big-pause", "buttons:1",
    "about:device=flip2", "gallery:delete", "console:gb:credits:8"];
/// The panels pocket-ui runs on: the small ones (painted at 1280x960), the Brick's, the Mini V2's and the Pocket 5's.
const SIZES: &[(u32, u32)] = &[(640, 480), (1024, 768), (1240, 1080), (1920, 1080)];

/// The right edges the bar may end 30 px short of, and the bottom edge, on a panel (`scaled_layout::logical_size`): a
/// small panel is painted at 1280x960. On a 16:9 screen the Shelf look and the search are painted in a column in the
/// middle (`app_column::column_width`, 1440 wide on 1920x1080), Settings and the first start's steps in a wider one
/// (`app_column::page_column_width`, 1800), the other looks, the game card, the console
/// page and the pause menu across the whole screen: their bar sits in the corner of their own page, in the same place on
/// every page of a kind and the same distance from the edge everywhere.
fn page_edges((w, h): (u32, u32)) -> (Vec<i32>, i32) {
    let (w, h) = pocket_ui::scaled_layout::logical_size((w, h));
    let (w, h) = (w as i32, h as i32);
    let column = if w >= 1600 { (w * 3 / 4).max(1440).min(w) } else { w };
    let page = if w >= 1600 { (w * 15 / 16).min(2 * h).min(w) } else { w };
    let mut rights = vec![w, (w - column) / 2 + column, (w - page) / 2 + page];
    rights.sort();
    rights.dedup();
    (rights, h)
}

struct Job {
    state: String,
    text: &'static str,
    look: &'static str,
    retro: bool,
    lang: &'static str,
    size: (u32, u32),
    /// The bar must show "SELECT Search" (and X where the page has it).
    search: bool,
    /// Hints the bar must show, key and word.
    want: &'static [(&'static str, &'static str)],
}

impl Job {
    fn name(&self) -> String {
        format!("{} / {} / {} / {} / {} / {}x{}", self.state, self.text, self.look, if self.retro { "retro" } else { "plain" }, self.lang, self.size.0, self.size.1)
    }
}

struct Seen {
    bar: (i32, i32, i32, i32),
    hints: Vec<((i32, i32, i32, i32), String, String)>,
    strings: Vec<((i32, i32, i32, i32), String)>,
    faults: String,
}

/// The frame's records. A missing, empty or torn navigation record is a fault: it would pass as a page without a bar, which some
/// pages are. The record of the text faults has to be there too; it is empty when there are none.
fn read_record(nav: &Path, boxes: &Path) -> Result<Seen, String> {
    let mut bar = None;
    let mut hints = Vec::new();
    let mut strings = Vec::new();
    let text = std::fs::read_to_string(nav).map_err(|e| format!("no navigation record: {e}"))?;
    if text.trim().is_empty() {
        return Err("the navigation record is empty".into());
    }
    for line in text.lines() {
        let f: Vec<&str> = line.splitn(5, '\t').collect();
        let at: Vec<i32> = f.iter().take(4).filter_map(|n| n.parse().ok()).collect();
        let (&[x0, y0, x1, y1], Some(s)) = (&at[..], f.get(4)) else {
            return Err(format!("a torn line in the navigation record: {line:?}"));
        };
        let r = (x0, y0, x1, y1);
        if *s == "‹hints›" {
            bar = Some(r);
        } else if let Some(h) = s.strip_prefix("‹nav:hint›") {
            let (k, l) = h.split_once('\t').unwrap_or((h, ""));
            hints.push((r, k.to_string(), l.to_string()));
        } else if !s.starts_with("‹") {
            strings.push((r, s.to_string()));
        }
    }
    let faults = std::fs::read_to_string(boxes).map_err(|e| format!("no record of the text's faults: {e}"))?;
    Ok(Seen { bar: bar.unwrap_or((0, 0, 0, 0)), hints, strings, faults })
}

/// The pictures of a red run. The checks read only the painter's records, so a snapshot encodes no picture
/// (`POCKETUI_SNAPSHOT_PNG=0`); each one with a fault is taken exactly once more with it, into a folder that outlives the
/// test. The fault stays, whatever the second take shows.
struct Pictures {
    dir: std::sync::OnceLock<std::path::PathBuf>,
    taken: std::sync::atomic::AtomicUsize,
}

static PICTURES: Pictures = Pictures { dir: std::sync::OnceLock::new(), taken: std::sync::atomic::AtomicUsize::new(0) };

impl Pictures {
    /// `take` renders the faulty page again into the path it gets; the words for the fault's message.
    fn of(&self, name: &str, take: impl FnOnce(&Path) -> Result<(), String>) -> String {
        let n = self.taken.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = self.dir.get_or_init(|| {
            tempfile::Builder::new().prefix("pui-hint-bar-red-").tempdir().unwrap().keep() // test-tmp-ok: a red run's pictures
        });
        let name: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let png = dir.join(format!("{n:02}-{name}.png"));
        let taken = take(&png);
        match (pocket_ui::image::load_image(&png), taken) {
            (Some(_), Ok(())) => format!(" [picture: {}]", png.display()),
            (Some(_), Err(e)) => format!(" [picture: {}; again: {e}]", png.display()),
            (None, taken) => format!(" [no picture: {}]", taken.err().unwrap_or_else(|| "none was written".into())),
        }
    }
}

/// Where `run` renders its jobs.
struct Desk {
    tmp: PathBuf,
    bin: PathBuf,
    socket: PathBuf,
}

impl Desk {
    /// Job `i`'s records, from a data folder of its own made afresh each time, so a second take has the same page.
    /// `picture`: where its PNG goes, None: painted and recorded the same, no PNG.
    fn render(&self, i: usize, job: &Job, picture: Option<&Path>) -> Result<Seen, String> {
        let tmp = &self.tmp;
        let data = tmp.join(format!("data-{i}"));
        copy_dir(&tmp.join("data"), &data);
        let mut settings = serde_json::json!({"theme": job.look, "onboarded": true, "motion": "off"});
        if job.retro {
            settings["font"] = "retro".into();
            settings["retro_letters"] = "departure".into();
        }
        std::fs::write(data.join("settings.json"), settings.to_string()).unwrap();
        let (nav, boxes) = (tmp.join(format!("{i}.nav")), tmp.join(format!("{i}.boxes")));
        for old in [&nav, &boxes] {
            let _ = std::fs::remove_file(old);
        }
        let png = picture.map_or_else(|| tmp.join(format!("{i}.png")), Path::to_path_buf);
        let mut cmd = Command::new(&self.bin);
        if self.socket.exists() {
            cmd.env("WAYLAND_DISPLAY", &self.socket);
        }
        let out = cmd.args(["--snapshot", &job.state, png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("POCKETUI_LANG", job.lang)
            .env("POCKETUI_TEXT_SIZE", job.text).env("POCKETUI_SNAPSHOT_SIZE", format!("{}x{}", job.size.0, job.size.1))
            .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg")).env("POCKETUI_DATA", &data)
            .env("POCKETUI_NAV_PROBE", &nav).env("POCKETUI_TEXT_BOXES", &boxes)
            .env("POCKETUI_SNAPSHOT_PNG", if picture.is_some() { "1" } else { "0" })
            .output().expect("run pocket-ui");
        let _ = std::fs::remove_dir_all(&data);
        if !out.status.success() {
            return Err(format!("did not render: {}", String::from_utf8_lossy(&out.stderr)));
        }
        if picture.is_none() && png.exists() {
            return Err("wrote a picture nobody reads".into());
        }
        read_record(&nav, &boxes)
    }

    /// Job `i` once more, with its picture for the red run.
    fn picture(&self, i: usize, job: &Job) -> String {
        PICTURES.of(&job.name(), |png| self.render(i, job, Some(png)).map(|_| ()))
    }
}

fn jobs() -> Vec<Job> {
    let mut jobs = Vec::new();
    for &size in SIZES {
        for look in ["shelf", "split", "cabinet", "big"] {
            for &state in BY_LOOK {
                jobs.push(Job { state: state.to_string(), text: "normal", look, retro: false, lang: "en", size, search: false, want: &[] });
            }
        }
        for &state in SAME {
            jobs.push(Job { state: state.to_string(), text: "normal", look: "shelf", retro: false, lang: "en", size, search: false, want: &[] });
        }
        // Retro (Departure Mono) and the longer languages: the lengths that squeeze a bar most.
        for look in ["shelf", "cabinet"] {
            for &state in BY_LOOK.iter().chain(SAME) {
                jobs.push(Job { state: state.to_string(), text: "normal", look, retro: true, lang: "en", size, search: false, want: &[] });
                for lang in ["de", "es", "pt", "fr", "it"] {
                    jobs.push(Job { state: state.to_string(), text: "normal", look, retro: false, lang, size, search: false, want: &[] });
                }
            }
        }
    }
    jobs
}

struct Stub {
    child: std::process::Child,
}

impl Drop for Stub {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(e.file_name());
        if e.path().is_dir() {
            copy_dir(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), target).unwrap();
        }
    }
}

#[test]
fn every_page_has_the_same_hint_bar_in_every_look_style_language_and_size() {
    run(jobs(), true);
}

/// The pages the layout matrices are made for (`tests/layout-risk-states.txt`: narrow columns, long metadata, keyboards,
/// bottom rows) in the longest languages with Large text, on the three panels where the bar leaves least room: no text
/// runs into the bar, and the bar is the one form.
#[test]
fn the_pages_with_most_at_the_bottom_keep_clear_of_the_bar_in_large_german_and_spanish() {
    let states: Vec<String> = std::fs::read_to_string(Path::new(&ROOT).join("tests/layout-risk-states.txt")).unwrap()
        .lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_string)
        // And the other pages of the Settings family found running into the bar there (13.11.2026).
        .chain(["sync:on", "sync:open", "battery:3:samples", "battery:3:reset:samples", "battery:reset-ask", "report:es"].map(str::to_string)).collect();
    let mut jobs = Vec::new();
    for &size in &[(640, 480), (1024, 768), (1240, 1080)] {
        for state in &states {
            for lang in ["de", "es", "pt", "fr", "it"] {
                jobs.push(Job { state: state.clone(), text: "large", look: "shelf", retro: false, lang, size, search: false, want: &[] });
            }
        }
    }
    run(jobs, false);
}

/// SELECT opens the search from every shelf, and its bar says so: "SELECT Search" stays among the four hints a small
/// bar keeps (after X Details, which a game's box needs), in every look, on the Brick's and the small panels, in Normal
/// and Large text. Only English: the record names the words as painted.
#[test]
fn every_shelf_bar_names_select_search() {
    let mut jobs = Vec::new();
    for &size in &[(640, 480), (1024, 768), (1240, 1080)] {
        for text in ["normal", "large"] {
            for look in ["shelf", "split", "cabinet", "big"] {
                for state in ["home", "home:-2", "shelf:gba:shelf", "cabinet:dd"] {
                    jobs.push(Job { state: state.to_string(), text, look, retro: false, lang: "en", size, search: true, want: &[] });
                }
            }
        }
    }
    run(jobs, true);
}

/// The search names its ways on: "SELECT Close" in both halves, and "R2" with the other scope only where a paired RomM
/// has games off the shelf. Small panels in Large text keep the keys the page needs most, nothing cut or run into.
#[test]
fn the_search_bar_names_select_close_and_the_romm_scope() {
    // Each letter style on its own: in Large text Retro's bar is a little taller than the plain one, on every page.
    for retro in [false, true] {
        let mut jobs = Vec::new();
        for &size in &[(640, 480), (720, 720), (1024, 768), (1240, 1080)] {
            for text in ["normal", "large"] {
                for (state, want) in [
                    ("search:typing:mario", &[("SELECT", "Close"), ("B", "Delete"), ("START", "Results")][..]),
                    ("search:romm-typing:mario", &[("R2", "Downloaded"), ("B", "Delete"), ("START", "Results")]),
                    ("search:results:mario", &[("A", "Play"), ("B", "Keyboard")]),
                    ("search:romm:mario", &[("A", "Play"), ("B", "Keyboard")]),
                ] {
                    jobs.push(Job { state: state.to_string(), text, look: "shelf", retro, lang: "en", size, search: false, want });
                }
            }
        }
        run(jobs, true);
    }
}

/// `bar_everywhere`: a page without a bar fails (some of the layout matrix's pages, a message card, have none).
fn run(jobs: Vec<Job>, bar_everywhere: bool) {
    let tmp_guard = tempfile::tempdir().unwrap();
    let tmp = tmp_guard.path().to_path_buf();
    let status = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), tmp.to_str().unwrap(), "dark"])
        .stdout(std::process::Stdio::null()).status().expect("python3 for scripts/curator-fake-library.py");
    assert!(status.success());
    let socket = tmp.join("wayland-stub");
    let _stub = (cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_none_or(|w| w.is_empty())).then(|| {
        let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), socket.to_str().unwrap()]).spawn().expect("python3");
        test_clock::wait_for(|| socket.exists(), std::time::Duration::from_secs(2), "Wayland stub listening");
        Stub { child }
    });
    let desk = Arc::new(Desk { tmp, bin: PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui")), socket });
    let jobs = Arc::new(jobs);
    let next = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let failed = Arc::new(Mutex::new(Vec::<String>::new()));
    // The jobs taken again for their picture: a page with a fault of its own can also be the one that shows an odd height.
    let pictures = Arc::new(Mutex::new(std::collections::BTreeMap::<usize, String>::new()));
    // The bar's heights seen on each text size and panel, each with the first job that had it: one, whatever the page, look,
    // style or language.
    let heights = Arc::new(Mutex::new(std::collections::BTreeMap::<String, std::collections::BTreeMap<i32, usize>>::new()));
    let threads: Vec<_> = (0..std::thread::available_parallelism().map_or(4, |n| n.get().min(6)))
        .map(|_| {
            let (desk, jobs, next, failed, pictures, heights) = (desk.clone(), jobs.clone(), next.clone(), failed.clone(), pictures.clone(), heights.clone());
            std::thread::spawn(move || loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(job) = jobs.get(i) else { break };
                let name = job.name();
                let seen = match desk.render(i, job, None) {
                    Ok(seen) => seen,
                    Err(e) => {
                        let picture = desk.picture(i, job);
                        failed.lock().unwrap().push(format!("{name}: {e}{picture}"));
                        pictures.lock().unwrap().insert(i, picture);
                        continue;
                    }
                };
                let (rights, lh) = page_edges(job.size);
                // Flat since 18.11.2026 (flatter hints): `HINT_GAP` over the bottom edge, at least `HINT_H` high
                // and flatter than the old bar (`PILL`); the one height of a panel and text size is checked after the run.
                // Under 960 lines (1024x768) gap and height keep 960's share of the page (`kit::chrome`, 0.6.1).
                let (pad, gap, least, old) = (pocket_ui::kit::PAD, pocket_ui::kit::chrome(pocket_ui::kit::HINT_GAP, lh), pocket_ui::kit::chrome(pocket_ui::kit::HINT_H, lh), pocket_ui::kit::PILL);
                let (x0, y0, x1, y1) = seen.bar;
                let mut bad = Vec::new();
                if seen.hints.is_empty() {
                    if bar_everywhere {
                        bad.push("no hint bar".to_string());
                    }
                } else if seen.bar == (0, 0, 0, 0) {
                    // A snapshot taken in the middle of the hints' cross-fade (`cabinet:ddrra`) has painted-over marks: not a page.
                } else {
                    if !rights.iter().any(|r| x1 == r - pad) || y1 != lh - gap || y1 - y0 < least || y1 - y0 >= old {
                        bad.push(format!("the bar is at {x0},{y0}..{x1},{y1}; the one form ends {pad} from the right edge of its page ({rights:?}), {gap} over the bottom edge ({lh}), and is {least} high or a little more with larger letters, under {old}"));
                    }
                    // Per handheld too: a state that names one (`about:device=flip2`) paints its type at that handheld's millimetres
                    // (`type_scale::density_for`), a taller bar than no handheld's design.
                    let device = job.state.split_once(":device=").map_or("", |(_, d)| d);
                    heights.lock().unwrap().entry(format!("{} {}x{} {device}", job.text, job.size.0, job.size.1)).or_default().entry(y1 - y0).or_insert(i);
                    // (A chip elsewhere on the page, like the first start's "L2 Aa" at the top, is not a key of the bar.)
                    for ((hx0, hy0, hx1, hy1), key, label) in seen.hints.iter().filter(|((_, hy0, _, hy1), ..)| *hy1 > y0 && *hy0 < y1) {
                        if label.trim().is_empty() || key.trim().is_empty() {
                            bad.push(format!("a hint without its key or its word: '{key}' '{label}'"));
                        }
                        if *hx0 < x0 || *hx1 > x1 || *hy0 < y0 || *hy1 > y1 {
                            bad.push(format!("hint {key} {label} sticks out of the bar"));
                        }
                    }
                    // Every key is a chip of the one size: its box is as high as the bar.
                    // And what is written next to the bar stays out of it.
                    for ((sx0, sy0, sx1, sy1), s) in &seen.strings {
                        let inside_hint = seen.hints.iter().any(|((hx0, hy0, hx1, hy1), ..)| sx0 >= hx0 && sx1 <= hx1 && sy0 >= hy0 && sy1 <= hy1);
                        let touches = *sx0 < x1 && *sx1 > x0 && *sy0 < y1 && *sy1 > y0;
                        if touches && !inside_hint {
                            bad.push(format!("'{s}' runs into the bar"));
                        }
                    }
                }
                for want in job.want {
                    if !seen.hints.iter().any(|(_, k, l)| (k.as_str(), l.as_str()) == *want) {
                        bad.push(format!("the bar doesn't name {want:?}: {:?}", seen.hints.iter().map(|(_, k, l)| (k, l)).collect::<Vec<_>>()));
                    }
                }
                if job.search {
                    let shown: Vec<(&str, &str)> = seen.hints.iter().map(|(_, k, l)| (k.as_str(), l.as_str())).collect();
                    if !shown.contains(&("SELECT", "Search")) {
                        bad.push(format!("the bar doesn't name SELECT Search: {shown:?}"));
                    }
                    if shown.iter().any(|(_, l)| *l == "Recent games") {
                        bad.push(format!("SELECT opens the search here, not Recent games: {shown:?}"));
                    }
                }
                if seen.faults.lines().any(|l| l.contains("‹hints›")) {
                    bad.push(format!("text runs into the hints:\n{}", seen.faults));
                }
                if !bad.is_empty() {
                    let picture = desk.picture(i, job);
                    failed.lock().unwrap().push(format!("{name}: {}{picture}", bad.join("; ")));
                    pictures.lock().unwrap().insert(i, picture);
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let mut failed = failed.lock().unwrap().clone();
    let mut pictures = pictures.lock().unwrap();
    for (key, seen) in heights.lock().unwrap().iter().filter(|(_, h)| h.len() > 1) {
        let each: Vec<String> = seen.iter().map(|(h, &i)| format!("{h} on {}{}", jobs[i].name(), pictures.entry(i).or_insert_with(|| desk.picture(i, &jobs[i])))).collect();
        failed.push(format!("{key}: the bar has more than one height: {}", each.join(", ")));
    }
    failed.sort();
    assert!(failed.is_empty(), "{} page(s) with a different or a broken hint bar:\n{}", failed.len(), failed.join("\n"));
}

/// The shelf's toast stands over the hint bar for its moment (`App::paint`'s toast at the bottom): its pill cut keys in
/// half ("Open means your moment is waiting" over HOME on Android's Shelf and Curator pages, the crate's "… is on the
/// shelf now", 19.11.2026). Nothing caught it: the pill marks what is under it as covered (`boxes::covered_since`), so the
/// record lost the cut keys and the text check let them pass. Here the page is taken twice, without and with the toast:
/// a key of the bar the pill comes over must not still stand beside it, unchanged. Every look, the crate, English and
/// German, a small panel, the Mini V2's and a 20:9 phone's.
#[test]
fn the_shelf_s_toast_never_cuts_a_hint_key_in_half() {
    let tmp_guard = tempfile::tempdir().unwrap();
    let tmp = tmp_guard.path().to_path_buf();
    let status = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), tmp.to_str().unwrap(), "dark"])
        .stdout(std::process::Stdio::null()).status().expect("python3 for scripts/curator-fake-library.py");
    assert!(status.success());
    let socket = tmp.join("wayland-stub");
    let _stub = (cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_none_or(|w| w.is_empty())).then(|| {
        let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), socket.to_str().unwrap()]).spawn().expect("python3");
        test_clock::wait_for(|| socket.exists(), std::time::Duration::from_secs(2), "Wayland stub listening");
        Stub { child }
    });
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let mut i = 0;
    let mut shot = |state: &str, look: &str, lang: &str, size: (u32, u32)| -> Result<(Seen, pocket_ui::image::Image), String> {
        i += 1;
        let data = tmp.join(format!("data-{i}"));
        copy_dir(&tmp.join("data"), &data);
        std::fs::write(data.join("settings.json"), serde_json::json!({"theme": look, "onboarded": true, "motion": "off"}).to_string()).unwrap();
        let (png, nav, boxes) = (tmp.join(format!("{i}.png")), tmp.join(format!("{i}.nav")), tmp.join(format!("{i}.boxes")));
        let mut cmd = Command::new(&bin);
        if socket.exists() {
            cmd.env("WAYLAND_DISPLAY", &socket);
        }
        let out = cmd.args(["--snapshot", state, png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("POCKETUI_LANG", lang)
            .env("POCKETUI_TEXT_SIZE", "normal").env("POCKETUI_SNAPSHOT_SIZE", format!("{}x{}", size.0, size.1))
            .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg")).env("POCKETUI_DATA", &data)
            .env("POCKETUI_NAV_PROBE", &nav).env("POCKETUI_TEXT_BOXES", &boxes)
            .output().expect("run pocket-ui");
        let _ = std::fs::remove_dir_all(&data);
        if !out.status.success() {
            return Err(format!("did not render: {}", String::from_utf8_lossy(&out.stderr)));
        }
        let picture = pocket_ui::image::load_image(&png).ok_or("no picture")?;
        Ok((read_record(&nav, &boxes)?, picture))
    };
    let mut failed = Vec::new();
    let mut cut_before = 0;
    for size in [(640u32, 480u32), (1240, 1080), (2400, 1080)] {
        for (look, state) in [("shelf", "home"), ("split", "home"), ("cabinet", "home"), ("big", "home"), ("shelf", "shelf:gba:shelf"), ("shelf", "crate:0")] {
            for (lang, said) in [("en", "Open means your moment is waiting"), ("de", "Offen heißt: Dein Moment wartet")] {
                let name = format!("{state} / {look} / {lang} / {}x{}", size.0, size.1);
                let (plain, toasted) = match (shot(state, look, lang, size), shot(&format!("{state}:toasted"), look, lang, size)) {
                    (Ok(a), Ok(b)) => (a, b),
                    (Err(e), _) | (_, Err(e)) => {
                        failed.push(format!("{name}: {e}"));
                        continue;
                    }
                };
                // The pill: the line's box and 24 px of pill on each side, 52 high (`App::paint`), and a few pixels round it.
                let Some(((tx0, ty0, tx1, ty1), _)) = toasted.0.strings.iter().find(|(_, s)| s.contains(said)) else {
                    failed.push(format!("{name}: no toast on the page"));
                    continue;
                };
                let mid = (ty0 + ty1) / 2;
                let pill = (tx0 - 28, mid - 30, tx1 + 28, mid + 30);
                let (a, b) = (&plain.1, &toasted.1);
                for ((hx0, hy0, hx1, hy1), key, label) in &plain.0.hints {
                    if !(*hx0 < pill.2 && *hx1 > pill.0 && *hy0 < pill.3 && *hy1 > pill.1) {
                        continue;
                    }
                    cut_before += 1;
                    // The part of the key beside the pill: still the same pixels as without the toast = half a key stands there.
                    let (mut beside, mut same) = (0, 0);
                    for y in (*hy0).max(0)..(*hy1).min(a.h as i32) {
                        for x in (*hx0).max(0)..(*hx1).min(a.w as i32) {
                            if x >= pill.0 && x < pill.2 && y >= pill.1 && y < pill.3 {
                                continue;
                            }
                            beside += 1;
                            let at = (y as u32 * a.w + x as u32) as usize;
                            same += usize::from(a.px.get(at) == b.px.get(at));
                        }
                    }
                    if beside >= 40 && same * 10 >= beside * 6 {
                        failed.push(format!("{name}: the hint {key} {label} ({hx0},{hy0}..{hx1},{hy1}) stands half under the toast's pill {pill:?}: {same} of {beside} pixels beside it unchanged"));
                    }
                }
            }
        }
    }
    assert!(cut_before > 0, "the toast's pill came over no key of the bar on any page: the check would see nothing");
    assert!(failed.is_empty(), "{} page(s) where the toast cuts the hint bar:\n{}", failed.len(), failed.join("\n"));
}

/// A toast while a notice is up (UX audit 05.12.2026, `notice:bios:toast`): the notice paints its own bar (A where it
/// leads, SELECT More about this, B Close) and the toast's pill stood straight over it, hiding SELECT and half of B.
/// The bar the notice paints never gave way (the page's does, `toast_over_hints`), and the pill marks what is under it
/// as covered, so the text checks stayed silent. Here: no key of the notice's bar under the toast's pill, on every
/// panel, Normal and Large text, English and German.
#[test]
fn a_toast_over_a_notice_never_covers_the_notice_s_keys() {
    let tmp_guard = tempfile::tempdir().unwrap();
    let tmp = tmp_guard.path().to_path_buf();
    let status = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), tmp.to_str().unwrap(), "dark"])
        .stdout(std::process::Stdio::null()).status().expect("python3 for scripts/curator-fake-library.py");
    assert!(status.success());
    let socket = tmp.join("wayland-stub");
    let _stub = (cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_none_or(|w| w.is_empty())).then(|| {
        let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), socket.to_str().unwrap()]).spawn().expect("python3");
        test_clock::wait_for(|| socket.exists(), std::time::Duration::from_secs(2), "Wayland stub listening");
        Stub { child }
    });
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let mut failed = Vec::new();
    let mut i = 0;
    for size in [(640u32, 480u32), (720, 720), (1024, 768), (1240, 1080), (1280, 720)] {
        for text in ["normal", "large"] {
            for (lang, said) in [("en", "Added to Favourites"), ("de", "Zu Favoriten hinzugefügt")] {
                let name = format!("notice:bios:toast / {lang} / {text} / {}x{}", size.0, size.1);
                // The notice alone, then with the toast: the bar's keys as painted without it (a key under the pill
                // loses its mark in the toast's frame, `covered_since`), the pill from the toast's frame.
                let mut seen_pair = Vec::new();
                for state in ["notice:bios", "notice:bios:toast"] {
                    i += 1;
                    let data = tmp.join(format!("data-{i}"));
                    copy_dir(&tmp.join("data"), &data);
                    std::fs::write(data.join("settings.json"), serde_json::json!({"theme": "shelf", "onboarded": true, "motion": "off"}).to_string()).unwrap();
                    let (png, nav, boxes) = (tmp.join(format!("{i}.png")), tmp.join(format!("{i}.nav")), tmp.join(format!("{i}.boxes")));
                    let mut cmd = Command::new(&bin);
                    if socket.exists() {
                        cmd.env("WAYLAND_DISPLAY", &socket);
                    }
                    let out = cmd.args(["--snapshot", state, png.to_str().unwrap()])
                        .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("POCKETUI_LANG", lang)
                        .env("POCKETUI_TEXT_SIZE", text).env("POCKETUI_SNAPSHOT_SIZE", format!("{}x{}", size.0, size.1))
                        .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg")).env("POCKETUI_DATA", &data)
                        .env("POCKETUI_NAV_PROBE", &nav).env("POCKETUI_TEXT_BOXES", &boxes)
                        .output().expect("run pocket-ui");
                    let _ = std::fs::remove_dir_all(&data);
                    if !out.status.success() {
                        failed.push(format!("{name}: {state} did not render: {}", String::from_utf8_lossy(&out.stderr)));
                        continue;
                    }
                    match read_record(&nav, &boxes) {
                        Ok(seen) => seen_pair.push(seen),
                        Err(e) => failed.push(format!("{name}: {state}: {e}")),
                    }
                }
                let [plain, toasted] = &seen_pair[..] else { continue };
                let Some(((tx0, ty0, tx1, ty1), _)) = toasted.strings.iter().find(|(_, s)| s.contains(said)) else {
                    failed.push(format!("{name}: no toast on the page"));
                    continue;
                };
                let seen = plain;
                if !seen.hints.iter().any(|(_, k, _)| k == "SELECT") || !seen.hints.iter().any(|(_, k, _)| k == "B") {
                    failed.push(format!("{name}: the notice's bar lacks SELECT or B: {:?}", seen.hints));
                }
                let keys = |s: &Seen| s.hints.iter().map(|(_, k, l)| format!("{k} {l}")).collect::<Vec<_>>();
                if keys(plain) != keys(toasted) {
                    failed.push(format!("{name}: the toast took keys off the bar: {:?} became {:?}", keys(plain), keys(toasted)));
                }
                // The pill: the line's box and 24 px of pill on each side, 52 high (`App::paint_home_inner`).
                let mid = (ty0 + ty1) / 2;
                let pill = (tx0 - 24, mid - 26, tx1 + 24, mid + 26);
                for ((hx0, hy0, hx1, hy1), key, label) in &seen.hints {
                    if *hx0 < pill.2 && *hx1 > pill.0 && *hy0 < pill.3 && *hy1 > pill.1 {
                        failed.push(format!("{name}: the notice's hint {key} {label} ({hx0},{hy0}..{hx1},{hy1}) lies under the toast's pill {pill:?}"));
                    }
                }
            }
        }
    }
    assert!(failed.is_empty(), "{} page(s) where the toast covers the notice's keys:\n{}", failed.len(), failed.join("\n"));
}
