//! Settings' row of category symbols stays put (the hand test of 0.5.0 on the RG28XX, 16.11.): on "Look" the
//! selected tab named itself beside its symbol, on "Controls & sound" the name didn't fit there and became a title over
//! the row, so the row and every setting under it slid down while L1/R1 paged through the categories. Now a screen,
//! language, style and text size have one layout for every category (`App::paint_settings_header`).
//!
//! The real program paints each category's list and, separately, the same with the focus on the symbols; the navigation
//! record (`POCKETUI_NAV_PROBE`, every string and mark with its place) says where L1's key and the first row are. They
//! must be the same on every category. The same record checks that a row's value stands on its name's baseline.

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

const SCREENS: [&str; 6] = ["640x480", "720x720", "1024x768", "1280x720", "1240x1080", "1920x1080"];
const LANGS: [&str; 6] = ["en", "de", "fr", "es", "it", "pt"];
/// Barlow, and Retro (its pixel font).
const STYLES: [(&str, &str); 2] = [("off", "barlow"), ("on", "retro")];
const SIZES: [&str; 2] = ["normal", "large"];
/// The categories opened, `settings:0` to `settings:7`. `ring_fault` finds one that is missing here.
const GROUPS: usize = 8;

/// One painted string or mark: its box and the string.
type Placed = ((i32, i32, i32, i32), String);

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
            tempfile::Builder::new().prefix("pui-tabbar-red-").tempdir().unwrap().keep() // test-tmp-ok: a red run's pictures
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

/// One snapshot: its page, folder and environment.
struct Shot<'a> {
    dir: &'a Path,
    wl: Option<&'a Path>,
    state: String,
    env: Vec<(&'a str, &'a str)>,
}

impl Shot<'_> {
    /// The page's record. `picture`: where its PNG goes, None: painted and recorded the same, no PNG.
    fn paint(&self, picture: Option<&Path>) -> Result<Vec<Placed>, String> {
        let (png, probe) = (picture.map_or_else(|| self.dir.join("shot.png"), Path::to_path_buf), self.dir.join("probe.tsv"));
        let _ = std::fs::remove_file(&probe);
        let bin = std::env::var_os("POCKETUI_NAV_BINARY").unwrap_or_else(|| env!("CARGO_BIN_EXE_pocket-ui").into());
        let mut cmd = Command::new(bin);
        cmd.args(["--snapshot", &self.state, png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1").env("POCKETUI_SOUND_QUANTUM", "0")
            .env("POCKETUI_DATA", self.dir.join("data")).env("POCKETUI_ES_SYSTEMS", self.dir.join("es_systems.cfg"))
            .env("POCKETUI_NAV_PROBE", &probe)
            .env("POCKETUI_SNAPSHOT_PNG", if picture.is_some() { "1" } else { "0" });
        cmd.envs(self.env.iter().copied());
        if let Some(wl) = self.wl {
            cmd.env("WAYLAND_DISPLAY", wl);
        }
        let out = cmd.output().unwrap();
        if !out.status.success() {
            return Err(format!("did not render: {}", String::from_utf8_lossy(&out.stderr)));
        }
        if picture.is_none() && png.exists() {
            return Err("wrote a picture nobody reads".into());
        }
        read_record(&probe)
    }

    /// The page once more, with its picture for the red run.
    fn picture(&self, what: &str) -> String {
        PICTURES.of(what, |png| self.paint(Some(png)).map(|_| ()))
    }
}

/// Every string and mark of the record. A missing, empty or torn one is a fault: it would pass as a page with nothing on it.
fn read_record(probe: &Path) -> Result<Vec<Placed>, String> {
    let text = std::fs::read_to_string(probe).map_err(|e| format!("no navigation record: {e}"))?;
    if text.trim().is_empty() {
        return Err("the navigation record is empty".into());
    }
    text.lines().map(|l| {
        let mut p = l.splitn(5, '\t');
        let mut n = || p.next()?.parse::<i32>().ok();
        let r = (|| Some((n()?, n()?, n()?, n()?)))();
        r.zip(p.next()).map(|(r, s)| (r, s.to_string())).ok_or_else(|| format!("a torn line in the navigation record: {l:?}"))
    }).collect()
}

/// The categories L1 and R1 lead to, as their keys name them.
fn neighbours(placed: &[Placed]) -> Option<(String, String)> {
    let named = |key: &str| placed.iter().find_map(|(_, s)| s.strip_prefix("‹nav:hint›")?.strip_prefix(key)?.strip_prefix('\t')).filter(|n| !n.is_empty()).map(str::to_string);
    Some((named("L1")?, named("R1")?))
}

/// Whether the categories opened are all there are: R1 leads from each to the next and from the last to the first, and L1
/// back, so one this test doesn't open breaks the ring. A category a device has no row in opens Look instead (Android's
/// Connections, index 0): Look is then seen twice and counts once.
fn ring_fault(opened: &[(String, String)]) -> Option<String> {
    let mut ring: Vec<&(String, String)> = Vec::new();
    for seen in opened {
        if !ring.contains(&seen) {
            ring.push(seen);
        }
    }
    let n = ring.len();
    if n < 3 {
        return Some(format!("only {n} different categories: {opened:?}"));
    }
    // Each category's name, once from the one before it and once from the one after it.
    let names: Vec<(&str, &str)> = (0..n).map(|i| (ring[(i + n - 1) % n].1.as_str(), ring[(i + 1) % n].0.as_str())).collect();
    let distinct = names.iter().map(|(a, _)| a).collect::<std::collections::BTreeSet<_>>().len();
    (distinct != n || names.iter().any(|(a, b)| a != b)).then(|| format!("L1 and R1 lead to a category that was not opened: {names:?}"))
}

/// Where L1's key is and where the focus mark is (the selected first row in a list, the selected symbol on the tabs):
/// their tops.
fn header_and_focus(placed: &[Placed]) -> (i32, i32) {
    let l1 = placed.iter().find(|(_, s)| s.starts_with("‹nav:hint›L1\t")).map(|(r, _)| r.1).unwrap_or(-1);
    let focus = placed.iter().filter(|(_, s)| s == "‹nav:focus›").map(|(r, _)| r.1).min().unwrap_or(-1);
    (l1, focus)
}

/// Rows whose value stands lower or higher than its name: the value's ink ends on another line than the name's (only
/// strings without descenders, whose ink ends on the baseline).
fn misaligned(placed: &[Placed], w: i32) -> Vec<String> {
    // Words whose ink ends on the baseline: letters and figures without a descender (Barlow's Q has a tail), no
    // drawn angles or arrows (they sit on the middle of the line, not on it).
    let plain = |s: &str| s.chars().any(char::is_alphanumeric)
        && s.chars().all(|c| (c.is_alphanumeric() || " %·'-".contains(c)) && !"gjpqyQçÇąęŞş".contains(c));
    // The rows only: from the selected first row down to the hints' pill.
    let top = placed.iter().filter(|(_, s)| s == "‹nav:focus›").map(|(r, _)| r.1).min().unwrap_or(0);
    let bottom = placed.iter().filter(|(_, s)| s.starts_with("‹hints")).map(|(r, _)| r.1).min().unwrap_or(i32::MAX);
    let words: Vec<&Placed> = placed.iter().filter(|(r, s)| !s.starts_with('‹') && r.3 > r.1 && !s.trim().is_empty() && r.1 >= top && r.3 <= bottom).collect();
    let mut bad = Vec::new();
    for (v, vs) in words.iter().filter(|(r, _)| r.0 > w / 2).map(|p| (&p.0, &p.1)) {
        // The row's name: on the left, overlapping the value's height the most.
        let label = words.iter().filter(|(r, _)| r.2 < w / 2).map(|p| (&p.0, &p.1))
            .max_by_key(|(r, _)| v.3.min(r.3) - v.1.max(r.1));
        let Some((l, ls)) = label else { continue };
        if v.3.min(l.3) - v.1.max(l.1) <= 0 || !plain(vs) || !plain(ls) {
            continue;
        }
        if (v.3 - l.3).abs() > 1 {
            bad.push(format!("\"{ls}\" ends at {} but its value \"{vs}\" at {}", l.3, v.3));
        }
    }
    bad
}

struct Card {
    dir: tempfile::TempDir,
    _stub: Option<Stub>,
}

impl Card {
    fn new() -> Card {
        let dir = tempfile::Builder::new().prefix("pui-tabbar-").tempdir().unwrap();
        let ok = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), dir.path().to_str().unwrap(), "dark"]).stdout(std::process::Stdio::null()).status().unwrap();
        assert!(ok.success());
        // The status pill's battery, as the RG28XX had it; and a folder with none.
        std::fs::create_dir_all(dir.path().join("battery")).unwrap();
        std::fs::create_dir_all(dir.path().join("no-battery")).unwrap();
        std::fs::write(dir.path().join("battery/capacity"), "24\n").unwrap();
        std::fs::write(dir.path().join("battery/status"), "Charging\n").unwrap();
        let stub = (cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_none_or(|w| w.is_empty())).then(|| {
            let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), dir.path().join("wl").to_str().unwrap()]).spawn().unwrap();
            test_clock::wait_for(|| dir.path().join("wl").exists(), std::time::Duration::from_secs(4), "Wayland stub listening");
            Stub(child)
        });
        Card { dir, _stub: stub }
    }

    fn wl(&self) -> Option<std::path::PathBuf> {
        let wl = self.dir.path().join("wl");
        wl.exists().then_some(wl)
    }
}

/// Every category of one screen, language, style and size, with and without the battery in the status pill ("24%,
/// charging" made the RG28XX's line too narrow for "Controls & sound"): L1 and the first row at one place, the tabs' L1
/// and focus at one place, and every value on its name's baseline. `screen` None: Android's handheld view (Odin 2 Mini).
fn check(card: &Card, screen: Option<&str>, lang: &str, (retro, font): (&str, &str), size: &str) -> Vec<String> {
    let mut shots: Vec<Shot> = Vec::new();
    // The faults, each with the snapshot it was seen on.
    let mut faults: Vec<(usize, String)> = Vec::new();
    let mut opened = Vec::new();
    let battery = card.dir.path().join("battery");
    let nobattery = card.dir.path().join("no-battery");
    let mut env = vec![("POCKETUI_LANG", lang), ("POCKETUI_RETRO", retro), ("POCKETUI_FONT", font), ("POCKETUI_TEXT_SIZE", size), ("POCKETUI_MOCK_NOW", FIXTURE_NOW)];
    let suffix = match screen {
        Some(s) => {
            env.push(("POCKETUI_SNAPSHOT_SIZE", s));
            ""
        }
        None => {
            env.push(("POCKETUI_ANDROID_PROFILE", "1"));
            ":device=odin2mini"
        }
    };
    let what = format!("{} {lang} {font} {size}", screen.unwrap_or("android"));
    let wl = card.wl();
    let dir = tempfile::Builder::new().prefix("run-").tempdir_in(card.dir.path()).unwrap();
    for name in ["data", "es_systems.cfg"] {
        std::os::unix::fs::symlink(card.dir.path().join(name), dir.path().join(name)).unwrap();
    }
    type Seen = Vec<(usize, String, (i32, i32))>;
    let (mut lists, mut tabs): (Seen, Seen) = (Vec::new(), Vec::new());
    for g in 0..GROUPS {
        let mut first_name: Option<(String, i32)> = None;
        // Without the battery once: the narrower pill must not change the layout either.
        let runs: &[(&str, &std::path::PathBuf)] = if g == 0 { &[("settings", &nobattery), ("settings", &battery), ("settings-tabs", &battery)] } else { &[("settings", &battery), ("settings-tabs", &battery)] };
        for &(page, bat) in runs {
            let mut env = env.clone();
            env.push(("POCKETUI_BATTERY", bat.to_str().unwrap()));
            let state = format!("{page}:{g}");
            let said = format!("{state} {}", if bat == &battery { "charging" } else { "no battery" });
            shots.push(Shot { dir: dir.path(), wl: wl.as_deref(), state: format!("{state}{suffix}"), env });
            let shot = shots.len() - 1;
            let placed = match shots[shot].paint(None) {
                Ok(placed) => placed,
                Err(e) => {
                    faults.push((shot, format!("{what} {said}: {e}")));
                    continue;
                }
            };
            let mut at = header_and_focus(&placed);
            // With the focus on the tabs no row is selected: the first row's name in the list says where the rows are.
            if page == "settings-tabs" {
                let bottom = placed.iter().filter(|(_, s)| s.starts_with("‹hints")).map(|(r, _)| r.1).min().unwrap_or(i32::MAX);
                at.1 = first_name.as_ref().and_then(|(n, _)| {
                    placed.iter().filter(|(r, s)| s == n && r.0 < 200 && r.3 <= bottom).min_by_key(|(r, _)| r.1)
                }).map_or(-1, |(r, _)| r.1);
            }
            let state = said;
            match neighbours(&placed) {
                Some(names) => if page == "settings" { opened.push(names) },
                None => faults.push((shot, format!("{what} {state}: L1 and R1 don't name their categories"))),
            }
            if at.0 < 0 || at.1 < 0 {
                faults.push((shot, format!("{what} {state}: no L1 key or no focus in the record")));
                continue;
            }
            if page == "settings" {
                lists.push((shot, state.clone(), at));
                // The first row's name and its top, here in the list (the band's first name under the focus' top).
                let name = placed.iter().filter(|(r, s)| !s.starts_with('‹') && r.1 >= at.1 && r.0 < 200).min_by_key(|(r, _)| r.1);
                first_name = name.map(|(r, s)| (s.clone(), r.1));
                let w = placed.iter().map(|(r, _)| r.2).max().unwrap_or(0);
                for bad in misaligned(&placed, w) {
                    faults.push((shot, format!("{what} {state}: {bad}")));
                }
            } else {
                // The same name at the same height as in the list (the same category: the same glyphs).
                let y = first_name.as_ref().map_or(-1, |n| n.1);
                if at.1 != y {
                    faults.push((shot, format!("{what} {state}: the first row's name at {} with the focus on the tabs, at {y} in the list", at.1)));
                }
                tabs.push((shot, state, (at.0, 0)));
            }
        }
    }
    for seen in [&lists, &tabs] {
        if let Some((_, first, at)) = seen.first() {
            for (shot, state, other) in &seen[1..] {
                if other != at {
                    faults.push((*shot, format!("{what}: L1 and the focus at {other:?} on {state}, at {at:?} on {first}")));
                }
            }
        }
    }
    if let (Some((_, _, list)), Some((shot, _, tab))) = (lists.first(), tabs.first()) {
        if list.0 != tab.0 {
            faults.push((*shot, format!("{what}: L1 at {} in the list, at {} with the focus on the tabs", list.0, tab.0)));
        }
    }
    // A page that failed above has no names here: the ring is judged only when every page was read.
    if faults.is_empty() {
        faults.extend(ring_fault(&opened).map(|fault| (shots.len() - 1, format!("{what}: {fault}"))));
    }
    // Each page with a fault once more with its picture, from the same folder; the picture's place ends its first fault.
    let mut shown = std::collections::BTreeSet::new();
    faults.into_iter().map(|(shot, fault)| {
        let picture = if shown.insert(shot) { shots[shot].picture(&format!("{what} {}", shots[shot].state)) } else { String::new() };
        fault + &picture
    }).collect()
}

/// `check` for every combination, four at a time.
fn check_all(card: &Card, combos: Vec<(Option<&'static str>, &'static str, (&'static str, &'static str), &'static str)>) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failures = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(&(screen, lang, style, size)) = combos.get(i) else { break };
                let found = check(card, screen, lang, style, size);
                failures.lock().unwrap().extend(found);
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    assert!(failures.is_empty(), "{} faults:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn the_category_row_and_the_first_row_stay_put_on_every_category() {
    let card = Card::new();
    let mut combos = Vec::new();
    for screen in SCREENS {
        for lang in LANGS {
            for style in STYLES {
                for size in SIZES {
                    combos.push((Some(screen), lang, style, size));
                }
            }
        }
    }
    check_all(&card, combos);
}

#[test]
fn the_category_row_stays_put_in_androids_handheld_view() {
    let card = Card::new();
    let mut combos = Vec::new();
    for lang in LANGS {
        for style in STYLES {
            for size in SIZES {
                combos.push((None, lang, style, size));
            }
        }
    }
    check_all(&card, combos);
}

#[test]
fn rg556_without_a_backlight_has_no_brightness_slider() {
    let card = Card::new();
    let wl = card.wl();
    let mut failures = Vec::new();
    for (board, android, expected) in [("rg556", "0", false), ("miniv2", "0", true), ("rg556", "1", true)] {
        for page in ["settings:2", "sys:quick"] {
            let state = format!("{page}:device={board}");
            let shot = Shot { dir: card.dir.path(), wl: wl.as_deref(), state, env: vec![("POCKETUI_LANG", "en"), ("POCKETUI_ANDROID_PROFILE", android)] };
            let fault = match shot.paint(None) {
                Err(e) => Some(e),
                Ok(placed) if !placed.iter().any(|(_, s)| s == "Volume") => Some("expected the level controls".into()),
                Ok(placed) if placed.iter().any(|(_, s)| s == "Brightness") != expected => Some(format!("the Brightness slider: expected {expected}")),
                Ok(_) => None,
            };
            if let Some(fault) = fault {
                failures.push(format!("{}, android={android}: {fault}{}", shot.state, shot.picture(&format!("{} android {android}", shot.state))));
            }
        }
    }
    assert!(failures.is_empty(), "{} faults:\n{}", failures.len(), failures.join("\n"));
}
