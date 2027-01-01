//! The box's back with a line from the game's save (`case_knows`, `game_box::paint_back_body`): turned over, the line
//! ("6 badges · Charizard Lv. 45 · 31:12 h") stands right under the title, above the pictures and the description, seen
//! without scrolling, and only there (not again under "Your game"). Down still reaches the description and the player's
//! own rows. A game without a line keeps its back as before. Every panel size, Large text, Retro and Barlow, dark and
//! light. 14.11.: like a sticker with your save on the back. Needs python3 for the made-up library and, on
//! Linux without a compositor, scripts/wayland-stub.py.

#[path = "common/executable.rs"]
mod fixture_executable;

use std::path::{Path, PathBuf};
use std::process::Command;

include!("common/root.rs");

struct Stub {
    path: PathBuf,
    child: std::process::Child,
}

impl Drop for Stub {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wayland(tmp: &Path) -> Option<Stub> {
    if !cfg!(target_os = "linux") || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|w| !w.is_empty()) {
        return None;
    }
    let path = tmp.join("wayland-stub");
    let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), path.to_str().unwrap()]).spawn().expect("python3");
    let mut stub = Stub { path, child };
    let until = std::time::Instant::now() + test_clock::timeout(std::time::Duration::from_secs(120));
    while std::time::Instant::now() < until {
        if stub.path.exists() {
            return Some(stub);
        }
        assert!(stub.child.try_wait().unwrap().is_none(), "scripts/wayland-stub.py exited at start-up");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("scripts/wayland-stub.py didn't start");
}

fn library(dir: &Path, appearance: &str) {
    let status = Command::new("python3")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), dir.to_str().unwrap(), appearance])
        .stdout(std::process::Stdio::null())
        .status()
        .expect("python3 for scripts/curator-fake-library.py");
    assert!(status.success());
    // No network: the description is the same on every run (as tests/info_page.rs). Publish once per fixture.
    let bin = dir.join("offline-bin");
    std::fs::create_dir_all(&bin).unwrap();
    fixture_executable::publish(&bin.join("curl"), "#!/bin/sh\nexit 7\n").unwrap();
}

/// One painted string or mark: its box and the string.
type Placed = ((i32, i32, i32, i32), String);

#[derive(Clone, Copy)]
struct Look<'a> {
    size: &'a str,
    text_size: &'a str,
    retro: &'a str,
}

fn copy_data(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.is_file() {
            std::fs::copy(&path, dst.join(entry.file_name())).unwrap();
        }
    }
}

/// One page: a state in a look, with the progress a game's save gives; `name` begins its message.
#[derive(Clone)]
struct Page {
    name: String,
    state: String,
    look: Look<'static>,
    progress: &'static str,
}

impl Page {
    /// Every string painted with its place, and the text painter's problems, from a data folder of its own made afresh.
    /// `picture`: where its PNG goes; None: painted and recorded the same, no PNG.
    fn shot(&self, lib: &Path, stub: Option<&Stub>, picture: Option<&Path>) -> Result<(Vec<Placed>, Vec<String>), String> {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let data = lib.join(format!("data-{id}"));
        copy_data(&lib.join("data"), &data);
        let png = picture.map_or_else(|| lib.join(format!("shot-{id}.png")), Path::to_path_buf);
        let (boxes, nav) = (lib.join(format!("text-{id}.box")), lib.join(format!("shot-{id}.nav")));
        let path = format!("{}:{}", lib.join("offline-bin").display(), std::env::var("PATH").unwrap_or_default());
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        cmd.args(["--snapshot", &self.state, png.to_str().unwrap()])
            .env("PATH", path)
            .env("POCKETUI_MOCK", "1")
            .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_LANG", "en")
            .env("POCKETUI_TEXT_SIZE", self.look.text_size)
            .env("POCKETUI_SNAPSHOT_SIZE", self.look.size)
            .env("POCKETUI_RETRO", self.look.retro)
            .env("POCKETUI_SNAPSHOT_PROGRESS", self.progress)
            .env("POCKETUI_SNAPSHOT_PNG", if picture.is_some() { "1" } else { "0" })
            .env("POCKETUI_TEXT_BOXES", &boxes)
            .env("POCKETUI_NAV_PROBE", &nav)
            .env("POCKETUI_ES_SYSTEMS", lib.join("es_systems.cfg"))
            .env("POCKETUI_DATA", &data);
        if let Some(s) = stub {
            cmd.env("WAYLAND_DISPLAY", &s.path);
        }
        let out = cmd.output().unwrap();
        let _ = std::fs::remove_dir_all(&data);
        painted(&out, &png, picture.is_some())?;
        let mut placed = nav_record(&nav)?;
        placed.retain(|(_, s)| !s.starts_with('‹'));
        let problems = text_faults(&boxes)?;
        for done in [&boxes, &nav] {
            let _ = std::fs::remove_file(done);
        }
        Ok((placed, problems))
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

/// The record of the text's faults (`POCKETUI_TEXT_BOXES`): none is an empty file. A missing or torn one is a fault itself:
/// it would pass as a page without any.
fn text_faults(boxes: &Path) -> Result<Vec<String>, String> {
    let text = std::fs::read_to_string(boxes).map_err(|e| format!("no record of the text's faults: {e}"))?;
    let whole = |l: &str| matches!(l.split_once('\t'), Some(("O" | "T", two)) if two.contains('\t')) || matches!(l.split_once('\t'), Some(("E" | "V" | "W", _)));
    if !(text.is_empty() || text.ends_with('\n')) || !text.lines().all(whole) {
        return Err(format!("a torn record of the text's faults: {text:?}"));
    }
    Ok(text.lines().map(str::to_string).collect())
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
    let dir = tempfile::Builder::new().prefix("pui-box-back-red-").tempdir().unwrap().keep(); // test-tmp-ok: a red run's pictures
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

fn top_of(placed: &[Placed], what: &str) -> Option<i32> {
    placed.iter().filter(|(_, s)| s.contains(what)).map(|(r, _)| r.1).min()
}

fn looks() -> Vec<Look<'static>> {
    let mut v = Vec::new();
    for retro in ["cocoa", "off"] {
        for size in ["640x480", "720x720", "1024x768", "1280x720", "1920x1080"] {
            v.push(Look { size, text_size: "normal", retro });
        }
        v.push(Look { size: "640x480", text_size: "large", retro });
    }
    v
}

#[test]
fn the_saves_line_stands_under_the_title_once_and_the_rest_stays_reachable() {
    let all_looks = looks();
    let mut wrong = Vec::new();
    for appearance in ["dark", "light"] {
        let tmp = tempfile::tempdir().unwrap();
        library(tmp.path(), appearance);
        let stub = wayland(tmp.path());
        let mut jobs = Vec::new();
        for look in all_looks.iter().filter(|l| appearance == "dark" || l.size == "640x480" || l.size == "1920x1080") {
            for game in [("gba:emerald", "pokemon", "badges"), ("snes:link to the past", "zelda", "pendants")] {
                jobs.push((look, game));
            }
        }
        let next = std::sync::atomic::AtomicUsize::new(0);
        let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).clamp(1, 4).min(jobs.len().max(1));
        let faults: std::sync::Mutex<Vec<(Page, String)>> = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..workers {
                let (tmp, stub, jobs, next, faults) = (tmp.path(), stub.as_ref(), &jobs, &next, &faults);
                scope.spawn(move || loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(&(look, (game, progress, says))) = jobs.get(i) else { break };
                    let fault = |page: &Page, words: String| faults.lock().unwrap().push((page.clone(), words));
                    let name = format!("{appearance} {} {} {} {game}", look.size, look.text_size, look.retro);
                    let turned = Page { name: name.clone(), state: format!("box:{game}:r"), look: *look, progress };
                    let (back, problems) = match turned.shot(tmp, stub, None) {
                        Ok(shot) => shot,
                        Err(e) => {
                            fault(&turned, e);
                            continue;
                        }
                    };
                    let seen = back.iter().map(|p| p.1.as_str()).collect::<Vec<_>>().join("\n");
                    if !problems.is_empty() {
                        fault(&turned, problems.join("\n"));
                    }
                    // Turned over, without a press more: the line is there, under the band's title and above everything
                    // else on the back (the pictures' captions or the hint for them, the description, the facts).
                    if let Some(line) = top_of(&back, says) {
                        let below = ["In the game", "Title screen", "description", "About the game", "Your game", "Status"];
                        for b in below {
                            if let Some(t) = top_of(&back, b).filter(|t| line >= *t) {
                                fault(&turned, format!("\"{b}\" ({t}) stands above the save's line ({line})\n{seen}"));
                            }
                        }
                        let year_or_title = top_of(&back, "1991").or(top_of(&back, "2004")).or(top_of(&back, "Emerald")).or(top_of(&back, "Zelda"));
                        if year_or_title.is_none_or(|t| t >= line) {
                            fault(&turned, format!("the line isn't under the title\n{seen}"));
                        }
                    } else {
                        fault(&turned, format!("the save's line isn't on the turned back\n{seen}"));
                    }
                    // Down to the end: the description and the player's rows come, and the line is never painted twice
                    // (the small backs, where most has to scroll, and one 4:3 back; once per game is enough for the rest).
                    if appearance != "dark" || !(look.size == "640x480" || look.size == "1024x768") {
                        continue;
                    }
                    let mut all = seen;
                    let (mut last, mut unread) = (turned, false);
                    for n in 1..=24 {
                        last = Page { name: format!("{name} Down × {n}"), state: format!("box:{game}:r{}", "d".repeat(n)), ..last };
                        let (page, problems) = match last.shot(tmp, stub, None) {
                            Ok(shot) => shot,
                            Err(e) => {
                                fault(&last, e);
                                unread = true;
                                continue;
                            }
                        };
                        if !problems.is_empty() {
                            fault(&last, problems.join("\n"));
                        }
                        let shown: Vec<_> = page.iter().filter(|p| p.1.contains(says)).collect();
                        if shown.len() > 1 {
                            fault(&last, format!("the line twice {shown:?}"));
                        }
                        all += "\n";
                        all += &page.iter().map(|p| p.1.as_str()).collect::<Vec<_>>().join("\n");
                        if all.contains("Rating") && all.to_lowercase().contains("description") {
                            break;
                        }
                    }
                    // What a page that can't be read showed is not known; that page is a fault already.
                    if unread {
                        continue;
                    }
                    if !all.to_lowercase().contains("description") {
                        fault(&last, format!("Down never reached the description\n{all}"));
                    }
                    for row in ["Status", "Played", "Rating"] {
                        if !all.contains(row) {
                            fault(&last, format!("Down never reached \"{row}\"\n{all}"));
                        }
                    }
                });
            }
        });
        wrong.extend(report(&faults.into_inner().unwrap(), tmp.path(), stub.as_ref()));
    }
    assert!(wrong.is_empty(), "{} faults:\n{}", wrong.len(), wrong.join("\n"));
}

/// The faults with their pictures, taken while the made-up library is still there.
fn report(faults: &[(Page, String)], lib: &Path, stub: Option<&Stub>) -> Vec<String> {
    with_pictures(faults.iter().map(|(page, words)| (page, format!("{}: {words}", page.name))).collect(), |page| page.name.clone(), |page, png| {
        page.shot(lib, stub, Some(png)).map(|_| ())
    })
}

#[test]
fn a_game_without_a_line_keeps_its_back() {
    let tmp = tempfile::tempdir().unwrap();
    library(tmp.path(), "dark");
    let stub = wayland(tmp.path());
    let all_looks = looks();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).clamp(1, 4).min(all_looks.len().max(1));
    let faults: std::sync::Mutex<Vec<(Page, String)>> = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let (tmp, stub, all_looks, next, faults) = (tmp.path(), stub.as_ref(), &all_looks, &next, &faults);
            scope.spawn(move || loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(look) = all_looks.get(i) else { break };
                // Metroid Fusion: no line from its save (the made-up one is a Pokémon game's), its description from the list.
                let page = Page { name: format!("{} {} {}", look.size, look.text_size, look.retro), state: "box:gba:fusion:r".into(), look: *look, progress: "pokemon" };
                let fault = |words: String| faults.lock().unwrap().push((page.clone(), words));
                let (back, problems) = match page.shot(tmp, stub, None) {
                    Ok(shot) => shot,
                    Err(e) => {
                        fault(e);
                        continue;
                    }
                };
                let seen = back.iter().map(|p| p.1.as_str()).collect::<Vec<_>>().join("\n");
                if !problems.is_empty() {
                    fault(problems.join("\n"));
                }
                if seen.contains("badges") {
                    fault(format!("a line on a game that has none\n{seen}"));
                }
                // The description before the player's rows, as before (both where both are in view).
                if let (Some(about), Some(your)) = (top_of(&back, "Samus"), top_of(&back, "Your game")) {
                    if about >= your {
                        fault(format!("the back's order changed\n{seen}"));
                    }
                }
                if top_of(&back, "Fusion").is_none() {
                    fault(format!("no title\n{seen}"));
                }
            });
        }
    });
    let wrong = report(&faults.into_inner().unwrap(), tmp.path(), stub.as_ref());
    assert!(wrong.is_empty(), "{} faults:\n{}", wrong.len(), wrong.join("\n"));
}
