//! The D-pad explorer (docs/dev/tests.md "The navigation explorer"): the real pocket-ui binary, driven over `--test-driver`
//! with the buttons a player has, through every page it can reach from Settings, the quick settings, the power menu and the
//! first start. After every press it reads what the frame offered (`pocket_ui::nav_probe`: the strings with their places,
//! where an operable row is drawn, where the focus mark is, which hints the bar shows, and where the App is), never pixels at
//! guessed places. A page fails when
//!
//! - a row it draws is never focused by Up/Down (or Left/Right where those move the focus),
//! - the list says a row is selected and no focus mark is on it, or the selection moves and the picture stays the same,
//! - B (or the key its hint names for going back) does not lead back to the page it came from, on the row it came from,
//! - the hint bar names a key that does nothing there, or A or B work there and the bar doesn't name them.
//!
//! Escaped bug (Brick, 07.11.2026): Settings › Look › Layout drew Appearance, Motion and Animations as rows Up/Down never
//! reached, and its hint bar left out B, which left the page; thousands of snapshot tests passed because they read a
//! picture, and the walkthroughs stopped a page where Down stopped changing it.
//!
//! Each profile (device, size, text size) is its own test, so they run side by side. Network programs and anything that could
//! switch the computer off are stand-ins on PATH; every process starts on a fresh copy of the same made-up card.
//!
//! Needs python3 for scripts/wayland-stub.py on Linux without a compositor (as tests/user_journeys.rs).
#![cfg(target_os = "linux")]

#[path = "common/executable.rs"]
mod fixture_executable;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::rc::Rc;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use pocket_ui::game_card::Section;

include!("common/root.rs");

// ---- the record of a frame -------------------------------------------------------------------------------------

type Rect = (i32, i32, i32, i32);

const FOCUS: &str = "‹nav:focus›";
const ROW: &str = "‹nav:row›";
const HINT: &str = "‹nav:hint›";

/// One operable row of a frame: where it is, its name (the first string in it) and whether the focus mark is on it.
#[derive(Clone, Debug)]
struct Control {
    rect: Rect,
    name: String,
    focused: bool,
}

/// What one frame offered (`nav_probe`, `app_nav_probe`).
#[derive(Clone, Debug, Default)]
struct Frame {
    at: String,
    busy: bool,
    strings: Vec<(Rect, String)>,
    rows: Vec<Rect>,
    focus: Vec<Rect>,
    /// The hints the bar shows: key and word.
    hints: Vec<(String, String)>,
    list: Option<(usize, usize)>,
    hits: Vec<(Rect, usize)>,
    /// What a finger can press beside the rows: hint keys and other areas that are a button ("East", "Down 2"), and the
    /// on-screen keyboard's keys ("1-0": row and column).
    presses: Vec<(Rect, String)>,
    keys: Vec<(Rect, String)>,
    /// Where each hint of the bar stands, in the order of `hints`.
    hint_rects: Vec<Rect>,
    /// How far apart the list's rows are along x and y for a swipe (0: not that way).
    pitch: (i32, i32),
    /// The size `hits` and the rest are measured in.
    screen: (i32, i32),
    hash: String,
    /// Which painter painted the frame, and the one `@where`'s page belongs to (`src/app_where.rs`); empty from a binary
    /// that doesn't say.
    painted: String,
    painter: String,
    /// What the keys before this frame asked for (`@feedback`: "tick", "sound:Nav"…); None from a binary that doesn't say.
    feedback: Option<String>,
}

fn centre(r: &Rect) -> (i32, i32) {
    ((r.0 + r.2) / 2, (r.1 + r.3) / 2)
}

fn inside(p: (i32, i32), r: &Rect) -> bool {
    p.0 >= r.0 && p.0 < r.2 && p.1 >= r.1 && p.1 < r.3
}

fn overlap(a: &Rect, b: &Rect) -> i64 {
    let (w, h) = (a.2.min(b.2) - a.0.max(b.0), a.3.min(b.3) - a.1.max(b.1));
    if w <= 0 || h <= 0 {
        0
    } else {
        i64::from(w) * i64::from(h)
    }
}

fn area(r: &Rect) -> i64 {
    i64::from((r.2 - r.0).max(0)) * i64::from((r.3 - r.1).max(0))
}

/// The status corner's clock ("09:41"), which changes by itself.
fn clock(s: &str) -> bool {
    let b = s.trim().as_bytes();
    (b.len() == 5 && b[2] == b':' || b.len() == 4 && b[1] == b':') && b.iter().filter(|c| c.is_ascii_digit()).count() == b.len() - 1
}

impl Frame {
    fn parse(record: &str) -> Frame {
        let mut f = Frame::default();
        for line in record.lines() {
            let mut parts = line.splitn(2, '\t');
            let head = parts.next().unwrap_or_default();
            let rest = parts.next().unwrap_or_default();
            if let Some(key) = head.strip_prefix('@') {
                let v: Vec<&str> = rest.split('\t').collect();
                let n = |i: usize| v.get(i).and_then(|s| s.parse::<i32>().ok()).unwrap_or(0);
                match key {
                    "where" => f.at = rest.to_string(),
                    "busy" => f.busy = true,
                    "list" => (f.list, f.pitch) = (Some((n(0) as usize, n(1) as usize)), (n(2), n(3))),
                    "hit" => f.hits.push(((n(0), n(1), n(2), n(3)), n(4) as usize)),
                    "press" => f.presses.push(((n(0), n(1), n(2), n(3)), v.get(4).unwrap_or(&"").to_string())),
                    "key" => f.keys.push(((n(0), n(1), n(2), n(3)), v.get(4).unwrap_or(&"").to_string())),
                    "screen" => f.screen = (n(0), n(1)),
                    "hash" => f.hash = rest.to_string(),
                    "painted" => f.painted = rest.to_string(),
                    "painter" => f.painter = rest.to_string(),
                    "feedback" => f.feedback = Some(rest.to_string()),
                    _ => {}
                }
                continue;
            }
            let v: Vec<&str> = line.splitn(5, '\t').collect();
            if v.len() < 5 {
                continue;
            }
            let p = |i: usize| v[i].parse::<i32>().unwrap_or(0);
            let r = (p(0), p(1), p(2), p(3));
            let s = v[4];
            if s == FOCUS {
                f.focus.push(r);
            } else if s == ROW {
                f.rows.push(r);
            } else if let Some(h) = s.strip_prefix(HINT) {
                let (k, l) = h.split_once('\t').unwrap_or((h, ""));
                f.hints.push((k.to_string(), l.to_string()));
                f.hint_rects.push(r);
            } else if !s.starts_with('‹') && s != ">" && s != "<" && !s.trim().is_empty() {
                f.strings.push((r, s.to_string()));
            }
        }
        f.busy |= f.waiting_for_rows();
        f
    }

    /// These pages can paint the same provisional rows twice before the
    /// worker replies. Their loading states have no explicit @busy record.
    fn waiting_for_rows(&self) -> bool {
        match self.at.as_str() {
            "setup:zone" | "settings:Updates" => self.focus.is_empty() && !self.names_hint("a"),
            "settings:Starter" => {
                // Before the scan, the list includes games for missing systems.
                // Its first row changes to a count or an availability message.
                static SCANNING: std::sync::OnceLock<BTreeSet<String>> = std::sync::OnceLock::new();
                let labels = SCANNING.get_or_init(|| {
                    use pocket_ui::i18n::{tr_in, Lang};
                    Lang::ALL.into_iter().map(|lang| tr_in(lang, "Get all games")).collect()
                });
                self.strings.iter().any(|(_, s)| labels.contains(s))
            }
            // Before the first hardware poll even absent radios have a row.
            at if at.ends_with(" / quick") || at.ends_with(" / time") => self.strings.iter().any(|(_, s)| s == "…"),
            // Search is painted immediately. The regions arrive separately.
            at if at.ends_with(" / time:regions") => self.rows.len() <= 1,
            _ => false,
        }
    }

    /// What the player reads, without the clock and with "Looking…"'s moving dots at rest.
    fn text(&self) -> String {
        self.strings.iter().filter(|(_, s)| !clock(s)).map(|(_, s)| s.trim_end_matches(['.', '…'])).collect::<Vec<_>>().join("\n")
    }

    /// Dots that move by themselves ("Looking at your games.." then "..."): the picture changes while nothing happens.
    fn moving_dots(&self) -> bool {
        self.strings.iter().any(|(_, s)| s.ends_with("..") || s.ends_with('.') && s.trim_end_matches('.').ends_with(|c: char| c.is_alphabetic()) && s.contains("Looking"))
    }

    fn clock_text(&self) -> String {
        self.strings.iter().filter(|(_, s)| clock(s)).map(|(_, s)| s.as_str()).collect()
    }

    /// The operable rows: the painters' marks and the rows the list registered for touch, each once, named by the first string
    /// in it; a focus mark with a name but no row is a row too (a page that marks its selection only).
    fn controls(&self) -> Vec<Control> {
        let mut rects: Vec<Rect> = Vec::new();
        for r in self.rows.iter().chain(self.hits.iter().map(|(r, _)| r)) {
            if !rects.iter().any(|o| overlap(o, r) * 2 > area(o).min(area(r))) {
                rects.push(*r);
            }
        }
        for r in &self.focus {
            if !rects.iter().any(|o| overlap(o, r) * 2 > area(o).min(area(r))) {
                rects.push(*r);
            }
        }
        let mut out = Vec::new();
        for r in rects {
            // The name: the leftmost string whose middle is in the row, the top one of a row of two lines. Two lines that
            // start at the same x differ by their first letters' ink by a few pixels ("Power off" over "Saves the game…"):
            // the left column is what starts within 8 px of the leftmost, not a fixed 8 px grid a line can fall across
            // (the Mini V2's power menu named its rows by their explanation lines, 14.11.).
            let inner: Vec<&(Rect, String)> = self.strings.iter().filter(|(s, _)| inside(centre(s), &r)).collect();
            let Some(left) = inner.iter().map(|(s, _)| s.0).min() else { continue };
            let Some((name_at, name)) = inner.iter().filter(|(s, _)| s.0 - left < 8).min_by_key(|(s, _)| (s.1, s.0)).copied() else { continue };
            // The mark across the row, or a pill round its name (the older lists: Sync, Home's Minimal).
            let focused = self.focus.iter().any(|f| inside(centre(&r), f) || overlap(f, &r) * 2 > area(&r) || (overlap(f, &r) > 0 && inside(centre(name_at), f)));
            out.push(Control { rect: r, name: name.clone(), focused });
        }
        out
    }

    fn focused(&self) -> Option<String> {
        self.controls().into_iter().find(|c| c.focused).map(|c| c.name)
    }

    /// The focused row is `other`'s focused row: the same name, or the same place (a tile whose words changed meanwhile:
    /// "Connect to Wi-Fi first" became "File sharing").
    fn same_row(&self, other: &Frame) -> bool {
        let at = |f: &Frame| f.controls().into_iter().find(|c| c.focused);
        match (at(self), at(other)) {
            (Some(a), Some(b)) => a.name == b.name || a.rect == b.rect,
            (a, b) => a.is_none() && b.is_none(),
        }
    }

    /// What a finger can't do on this page though a button can: a row without a touch area (or areas no list was named for,
    /// which do nothing), a hint key that is no button, an area outside the screen. Empty: everything can be touched.
    fn touch_gaps(&self) -> Vec<String> {
        let mut out = Vec::new();
        let touchable: Vec<&Rect> = self.hits.iter().map(|(r, _)| r).chain(self.presses.iter().map(|(r, _)| r)).chain(self.keys.iter().map(|(r, _)| r)).collect();
        for r in &touchable {
            if r.2 <= r.0 || r.3 <= r.1 || !inside(centre(r), &(0, 0, self.screen.0, self.screen.1)) {
                out.push(format!("an area to touch is empty or off the {:?} screen: {r:?}", self.screen));
            }
        }
        if !self.hits.is_empty() && self.list.is_none() {
            out.push("rows are registered for touch but no list, so a tap on them does nothing".into());
        }
        let side_by_side = self.hits.windows(2).any(|w| w[0].0 .0 != w[1].0 .0);
        if self.pitch.0 != 0 && self.hits.len() > 1 && !side_by_side {
            out.push(format!("the rows stand below each other, but a sideways swipe steps them every {} pixels", self.pitch.0));
        }
        for r in self.rows.iter().chain(&self.focus) {
            if !touchable.iter().any(|t| inside(centre(r), t)) {
                let name = self.controls().into_iter().find(|c| overlap(&c.rect, r) > 0).map_or_else(|| format!("{r:?}"), |c| format!("“{}”", c.name));
                out.push(format!("the row {name} can't be touched"));
            }
        }
        for ((key, label), r) in self.hints.iter().zip(&self.hint_rects) {
            if !keys_of(key).is_empty() && !self.presses.iter().any(|(p, _)| overlap(p, r) > 0) {
                out.push(format!("the hint “{key} {label}” can't be touched"));
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// The same as `other` to a player: the same page, words and focus (the picture is compared too while the clock stands).
    fn same(&self, other: &Frame) -> bool {
        self.at == other.at && self.text() == other.text() && self.focused() == other.focused() && self.hints == other.hints
            && (self.hash == other.hash || self.clock_text() != other.clock_text() || self.moving_dots() || other.moving_dots())
    }

    fn hint_keys(&self) -> Vec<String> {
        self.hints.iter().map(|(k, _)| k.clone()).collect()
    }

    fn names_hint(&self, key: &str) -> bool {
        self.hints.iter().any(|(k, _)| keys_of(k).contains(&key))
    }
}

/// The buttons a hint's key stands for: one of them must do something.
fn keys_of(hint: &str) -> Vec<&'static str> {
    match hint {
        "A" => vec!["a"],
        "B" => vec!["b"],
        "X" => vec!["x"],
        "Y" => vec!["y"],
        "L1" => vec!["l1"],
        "R1" => vec!["r1"],
        "L2" => vec!["l2"],
        "R2" => vec!["r2"],
        "SELECT" => vec!["select"],
        "START" => vec!["start"],
        "UP" => vec!["up"],
        "DOWN" => vec!["down"],
        "RIGHT" => vec!["right"],
        "LEFT" => vec!["left"],
        "Left/Right" | "< >" | "\u{2039} \u{203a}" | "LEFT/RIGHT" => vec!["left", "right"],
        "Up/Down" | "UP/DOWN" => vec!["up", "down"],
        "L1 R1" | "L1/R1" => vec!["l1", "r1"],
        "L2 R2" | "L2/R2" => vec!["l2", "r2"],
        _ => vec![],
    }
}

// ---- the driver ------------------------------------------------------------------------------------------------

/// Where and how pocket-ui runs: a device of `POCKETUI_DEVICE`, its screen, the text size.
#[derive(Clone, Copy, Debug)]
struct Profile {
    name: &'static str,
    device: &'static str,
    text_size: &'static str,
    extra_env: &'static [(&'static str, &'static str)],
}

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

/// The made-up card every process starts on: a few systems and games, the settings of a player past the first start.
struct Card {
    captures: Option<Captures>,
    dir: tempfile::TempDir,
    stub: Option<Stub>,
}

impl Card {
    fn new(profile: &Profile) -> Card {
        Self::with_games(profile, true)
    }

    /// The made-up card; `games`: false keeps its console folders and the system list but no game in them (an empty library).
    fn with_games(profile: &Profile, games: bool) -> Card {
        let dir = tempfile::Builder::new().prefix(&format!("pocketui-nav-{}-", profile.name)).tempdir().unwrap();
        let tmp = dir.path();
        let mut cfg = String::from("<?xml version=\"1.0\"?>\n<systemList>\n");
        for (id, name, exts, files) in [
            ("gb", "Game Boy", ".gb .zip", &["Tobu Tobu Girl (World).gb", "Deadeus (World).gb"][..]),
            ("gba", "Game Boy Advance", ".gba .zip", &["Goodboy Galaxy (World).gba"][..]),
            ("snes", "Super Nintendo", ".sfc .smc .zip", &["Super Boss Gaiden (World).sfc"][..]),
        ] {
            let folder = tmp.join("roms").join(id);
            std::fs::create_dir_all(&folder).unwrap();
            for f in files.iter().filter(|_| games) {
                // Each game its own bytes, as real games have: two files of one checksum are one game (Game check's
                // Same game twice).
                std::fs::write(folder.join(f), f.as_bytes()).unwrap();
            }
            cfg += &format!(
                "  <system><name>{id}</name><fullname>{name}</fullname><path>{}</path><extension>{exts}</extension><command>true</command></system>\n",
                folder.display()
            );
        }
        cfg += "</systemList>\n";
        std::fs::write(tmp.join("es_systems.cfg"), cfg).unwrap();
        // Programs that would reach the network or the computer's power: stand-ins that say no (network) or only write down
        // that they were asked.
        let bin = tmp.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for (name, body) in [
            ("curl", "exit 6"),
            ("wget", "exit 4"),
            ("systemctl", "echo \"$0 $*\" >> \"$(dirname \"$0\")/asked.log\"; exit 0"),
            ("reboot", "echo \"$0 $*\" >> \"$(dirname \"$0\")/asked.log\"; exit 0"),
            ("poweroff", "echo \"$0 $*\" >> \"$(dirname \"$0\")/asked.log\"; exit 0"),
            ("shutdown", "echo \"$0 $*\" >> \"$(dirname \"$0\")/asked.log\"; exit 0"),
            ("halt", "echo \"$0 $*\" >> \"$(dirname \"$0\")/asked.log\"; exit 0"),
            ("loginctl", "echo \"$0 $*\" >> \"$(dirname \"$0\")/asked.log\"; exit 0"),
            ("rtcwake", "echo \"$0 $*\" >> \"$(dirname \"$0\")/asked.log\"; exit 0"),
        ] {
            executable(&bin.join(name), &format!("#!/bin/sh\n{body}\n"));
        }
        // The stand-in for a game (`launch` under --test-driver): bounded, it never outlives its test.
        executable(&tmp.join("template-run-game"), "#!/bin/sh\nprintf 'started\\n' > \"$0.started.tmp\" && mv \"$0.started.tmp\" \"$0.started\"\ntrap 'exit 0' TERM INT\ni=0\nwhile [ \"$i\" -lt 2400 ]; do sleep 0.05; i=$((i+1)); done\n");
        let data = tmp.join("template-data");
        std::fs::create_dir_all(&data).unwrap();
        // The language as a player picked it (`POCKETUI_LANG` would pin it, and Settings › System › Language could not change it).
        // A Portuguese, French or Italian profile starts in its language the way a player's card does: the choice in settings.json (and the system's
        // `LANG` for the first start, where there is none yet).
        let language = ["pt", "fr", "it"].into_iter().find(|code| profile.extra_env.iter().any(|(k, v)| *k == "LANG" && v.starts_with(code))).unwrap_or("en");
        std::fs::write(data.join("settings.json"), format!(r#"{{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","language":"{language}"}}"#)).unwrap();
        let stub = if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|w| !w.is_empty()) {
            None
        } else {
            let path = tmp.join("wl");
            let child = Command::new("python3")
                .args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), path.to_str().unwrap()])
                .spawn()
                .expect("python3 for scripts/wayland-stub.py");
            let stub = Stub { path, child };
            test_clock::wait_for(|| stub.path.exists(), Duration::from_secs(2), "Wayland stub listening");
            Some(stub)
        };
        Card { dir, stub, captures: Captures::new() }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }
}

/// Writes an executable in a child, as tests/user_journeys.rs does: another test's fork must not inherit a descriptor that can
/// write it (ETXTBSY).
fn executable(path: &Path, body: &str) {
    fixture_executable::publish(path, body).unwrap();
}

/// Also lets a regression test be replayed against the saved pre-fix executable.
fn ui_binary() -> PathBuf {
    std::env::var_os("POCKETUI_NAV_BINARY").map_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui")), PathBuf::from)
}

/// One notification queue per card. Replays use separate directories on the same
/// thread. Events only wake the reader, which still checks its own complete record.
#[derive(Clone)]
struct Captures(Rc<std::fs::File>);

impl Captures {
    fn new() -> Option<Self> {
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        (fd >= 0).then(|| Self(Rc::new(unsafe { std::fs::File::from_raw_fd(fd) })))
    }

    fn watch(&self, run: &Path) -> Option<i32> {
        let path = std::ffi::CString::new(run.as_os_str().as_encoded_bytes()).unwrap();
        // nav_probe_done publishes nav.txt by renaming nav.txt.part.
        let wd = unsafe { libc::inotify_add_watch(self.0.as_raw_fd(), path.as_ptr(), libc::IN_MOVED_TO) };
        (wd >= 0).then_some(wd)
    }

    fn wait(&self) {
        let mut poll = libc::pollfd { fd: self.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // Recheck the child even if it exited without writing a record.
        if unsafe { libc::poll(&mut poll, 1, 20) } > 0 {
            let _ = self.0.as_ref().read(&mut [0; 4096]);
        }
    }
}

/// One running pocket-ui on a fresh copy of the card.
struct Ui {
    child: std::process::Child,
    notifications: Option<(Captures, i32)>,
    last_settled: Option<Frame>,
    run: PathBuf,
    /// Frames asked for, for the report.
    frames: usize,
    /// Slow capture scheduling, local to a fixture (no process-wide environment).
    capture_delay: Duration,
}

/// pocket-ui ended (a row that restarts it, a crash): the explorer starts it again. What it said last, for a failure.
#[derive(Debug)]
struct Exited(#[allow(dead_code)] String);

impl Ui {
    fn start(card: &Card, profile: &Profile, onboarded: bool, run: usize, env: &[(&str, &str)]) -> Ui {
        let run = card.path().join(format!("run-{run}"));
        let data = run.join("data");
        std::fs::create_dir_all(&data).unwrap();
        if onboarded {
            std::fs::copy(card.path().join("template-data/settings.json"), data.join("settings.json")).unwrap();
        }
        let saved_keys = card.path().join("template-data/brick-keys.json");
        if saved_keys.exists() { std::fs::copy(saved_keys, data.join("brick-keys.json")).unwrap(); }
        let saved_slider = card.path().join("template-data/brick-slider");
        if saved_slider.exists() { std::fs::copy(saved_slider, data.join("brick-slider")).unwrap(); }
        std::fs::copy(card.path().join("template-run-game"), run.join("run-game")).unwrap();
        std::fs::write(run.join("wakealarm"), "+3600").unwrap();
        let log = std::fs::File::create(run.join("ui.log")).unwrap();
        let path = format!("{}:{}", card.path().join("bin").display(), std::env::var("PATH").unwrap_or_default());
        let mut cmd = Command::new(ui_binary());
        cmd.args(["--test-driver", run.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1")
            .env_remove("POCKETUI_LANG")
            .env("LANG", "en_US.UTF-8")
            .env("POCKETUI_DEVICE", profile.device)
            .env("POCKETUI_TEXT_SIZE", profile.text_size)
            .env("POCKETUI_NAV_PROBE", run.join("nav.txt"))
            .env("POCKETUI_DATA", &data)
            // The page of screenshots makes the picture of the shelf on A: into this run's folder, never a real card's.
            .env("POCKETUI_SCREENSHOTS", run.join("screenshots"))
            .env("POCKETUI_ES_SYSTEMS", card.path().join("es_systems.cfg"))
            .env("POCKETUI_RTC_ALARM", run.join("wakealarm"))
            .env("POCKETUI_SUSPEND_CMD", "false")
            .env("POCKETUI_POWEROFF_CMD", "true")
            .env("POCKETUI_NO_AUTOSUSPEND", "1")
            .env("POCKETUI_NO_HISTORY", "1")
            .env("PATH", path)
            .env_remove("SWAYSOCK")
            .stdout(log.try_clone().unwrap())
            .stderr(log);
        for (k, v) in profile.extra_env.iter().chain(env) {
            cmd.env(k, v);
        }
        if let Some(stub) = &card.stub {
            cmd.env("WAYLAND_DISPLAY", &stub.path);
        }
        // A test that dies takes the UI with it, and the UI its stand-in game.
        unsafe {
            use std::os::unix::process::CommandExt;
            cmd.pre_exec(|| if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) });
        }
        let child = cmd.spawn().unwrap();
        let notifications = card.captures.as_ref().and_then(|c| Some((c.clone(), c.watch(&run)?)));
        let mut ui = Ui { child, notifications, last_settled: None, run, frames: 0, capture_delay: Duration::ZERO };
        let fifo = ui.run.join("ui.in");
        ui.wait(|| fifo.exists(), "the command FIFO").unwrap();
        ui
    }

    fn log(&self) -> String {
        let log = std::fs::read_to_string(self.run.join("ui.log")).unwrap_or_default();
        log.lines().rev().take(40).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n")
    }

    fn wait(&mut self, ready: impl FnMut() -> bool, what: &str) -> Result<(), Exited> {
        self.wait_for(ready, what, false)
    }

    fn wait_for(&mut self, mut ready: impl FnMut() -> bool, what: &str, capture: bool) -> Result<(), Exited> {
        if ready() {
            return Ok(());
        }
        let until = Instant::now() + test_clock::timeout(Duration::from_secs(600));
        while Instant::now() < until {
            if let Some(status) = self.child.try_wait().unwrap() {
                return Err(Exited(format!("pocket-ui exited ({status}) waiting for {what}:\n{}", self.log())));
            }
            if let Some((events, _)) = self.notifications.as_ref().filter(|_| capture) {
                events.wait();
            } else {
                std::thread::sleep(Duration::from_millis(2));
            }
            if ready() {
                return Ok(());
            }
        }
        panic!("no {what} within the time; UI log:\n{}", self.log());
    }

    fn send(&mut self, line: &str) -> Result<(), Exited> {
        let path = std::ffi::CString::new(self.run.join("ui.in").to_str().unwrap()).unwrap();
        let mut fd = -1;
        self.wait(
            || {
                // Nonblocking: a UI that ended never leaves the test waiting for a reader.
                fd = unsafe { libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
                fd >= 0
            },
            "the FIFO's reader",
        )?;
        let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
        writeln!(file, "{line}").map_err(|e| Exited(format!("FIFO: {e}")))
    }

    /// The buttons, in order, then the frame after them.
    fn press(&mut self, keys: &[&str]) -> Result<Frame, Exited> {
        self.last_settled = None;
        let nav = self.run.join("nav.txt");
        let _ = std::fs::remove_file(&nav);
        // Capture the final key's immediate result in its UI event, before a
        // same-result worker can overtake a separately queued nav request.
        let mut commands: Vec<String> = keys.iter().map(|k| (*k).to_string()).collect();
        match commands.last_mut() {
            Some(last) if matches!(last.as_str(), "up" | "down" | "left" | "right" | "a" | "b" | "x" | "y" | "l1" | "r1" | "l2" | "r2" | "home" | "select" | "start" | "f1" | "f2" | "power" | "volup" | "voldown") => *last = format!("nav-after {last}"),
            // Commands such as powermenu and leave are not pad presses.
            _ => commands.push("nav".into()),
        }
        self.send(&commands.join("\n"))?;
        if !self.capture_delay.is_zero() {
            std::thread::sleep(self.capture_delay);
        }
        let mut record = String::new();
        self.wait_for(
            || {
                record = std::fs::read_to_string(&nav).unwrap_or_default();
                record.ends_with("@end\n")
            },
            "the frame's record", true,
        )?;
        self.frames += 1;
        Ok(Frame::parse(&record))
    }

    /// The frame once it stands still: what a page reads on a thread has arrived (two frames alike, at most about a second).
    fn settled(&mut self, keys: &[&str]) -> Result<Frame, Exited> {
        // With no intervening input the last settled record is already the
        // first sample. Always paint again, and settle any change as usual.
        if keys.is_empty() {
            if let Some(last) = self.last_settled.take() {
                let fresh = self.press(keys)?;
                if !fresh.busy && fresh.same(&last) {
                    self.last_settled = Some(fresh.clone());
                    return Ok(fresh);
                }
                return self.watch_from(fresh).map(|(f, _)| f);
            }
        }
        self.watched(keys).map(|(f, _)| f)
    }

    /// `settled`, and every frame on the way: a key that only says "Looking…" for a moment did something.
    fn watched(&mut self, keys: &[&str]) -> Result<(Frame, Vec<Frame>), Exited> {
        let first = self.press(keys)?;
        self.watch_from(first)
    }

    fn watch_from(&mut self, first: Frame) -> Result<(Frame, Vec<Frame>), Exited> {
        let mut seen = vec![first];
        let until = Instant::now() + test_clock::timeout(Duration::from_secs(10));
        loop {
            let previous = seen.last().unwrap();
            // An outstanding worker needs time to make progress. Otherwise
            // the next completed paint itself is our second observation.
            if previous.busy {
                std::thread::sleep(Duration::from_millis(3));
            }
            let g = self.press(&[])?;
            if !g.busy && g.same(previous) {
                self.last_settled = Some(g.clone());
                seen.push(g.clone());
                // The keys' feedback is in the first record after them: the settled frame carries all of it.
                let feedback = seen.iter().filter_map(|s| s.feedback.clone()).reduce(|a, b| format!("{a} {b}"));
                return Ok((Frame { feedback, ..g }, seen));
            }
            assert!(Instant::now() < until, "page did not finish its asynchronous read: {}", g.at);
            seen.push(g);
        }
    }
}

impl Drop for Ui {
    fn drop(&mut self) {
        if let Some((events, wd)) = &self.notifications {
            unsafe { libc::inotify_rm_watch(events.0.as_raw_fd(), *wd); }
        }
        let _ = self.send("quit");
        // A replay tears down hundreds of children. Wake as soon as this
        // child exits, retaining the bounded fallback on older kernels.
        let until = Instant::now() + Duration::from_secs(2);
        let fd = if matches!(self.child.try_wait(), Ok(None)) {
            unsafe { libc::syscall(libc::SYS_pidfd_open, self.child.id(), 0) }
        } else { -1 };
        if fd >= 0 {
            let process = unsafe { std::fs::File::from_raw_fd(fd as i32) };
            let mut poll = libc::pollfd { fd: process.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            unsafe { libc::poll(&mut poll, 1, 2000); }
        }
        while Instant::now() < until && matches!(self.child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        // A stand-in game left running: its pid is in the log.
        for line in std::fs::read_to_string(self.run.join("ui.log")).unwrap_or_default().lines() {
            if let Some(pid) = line.strip_prefix("test game pid ").and_then(|s| s.parse::<i32>().ok()) {
                let cmd = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
                let marker = self.run.to_str().unwrap().as_bytes();
                if cmd.windows(marker.len()).any(|part| part == marker) {
                    unsafe {
                        libc::kill(-pid, libc::SIGKILL);
                    }
                }
            }
        }
    }
}

// ---- the explorer ----------------------------------------------------------------------------------------------

/// Rows of A that are not pressed: they end what is being explored for reasons that are no page's (the program restarts or
/// quits, a game starts, the card is written over). Their pages are still opened when they are pages.
// "Pick a folder…" (Android's handheld view): A hands over to Android's folder picker, which the host can't show. "Home app":
// A hands over to Android's own question (its role dialog), which the host can't show; the row reads Android's answer after. "Run in background" the same (its battery question).
const NOT_PRESSED: &[&str] = &["Restart pocket-ui", "Power off", "Switch off", "Restart", "Quit", "Save & quit", "Leave", "Start EmulationStation", "Reset", "Erase", "Delete", "Format", "Pick a folder…", "Home app", "Run in background",
    // The same rows in Brazilian Portuguese (the explorer's pt profiles).
    "Reiniciar pocket-ui", "Desligar", "Reiniciar", "Sair", "Salvar e sair", "Redefinir", "Excluir", "Apagar", "Formatar", "Iniciar o EmulationStation", "Escolher pasta…", "App de início", "Rodar em segundo plano",
    // And in French.
    "Redémarrer pocket-ui", "Éteindre", "Redémarrer", "Quitter", "Sauver, quitter", "Réinitialiser", "Supprimer", "Effacer", "Formater", "Lancer EmulationStation", "Choisir un dossier…", "Appli d'accueil", "Fonctionner en arrière-plan",
    // And in Italian.
    "Riavvia pocket-ui", "Spegni", "Riavvia", "Esci", "Salva ed esci", "Elimina", "Apri EmulationStation", "Vista", "App Home", "Esegui in background"];

/// Unhinted keys tried once per page: a key that works there is either named or doing something no player finds.
const OTHER_KEYS: &[&str] = &["x", "y", "l1", "r1"];
/// The same, for keys that do the same on every page of a family (START, SELECT): once per entry.
const ENTRY_KEYS: &[&str] = &["select", "start"];

/// How many pages deep A goes from an entry (Settings › a category › a page › its page › ...); the first start's steps
/// follow each other, one deeper each.
const MAX_DEPTH: usize = 4;
const FIRST_START_DEPTH: usize = 14;
/// Focus states a grid's walk visits at most.
const MAX_GRID: usize = 40;
/// What a B hint says when B goes back (a B with another word goes on: the first start's "Continue offline").
const BACK_WORDS: &[&str] = &["Back", "Close", "Cancel", "Stop", "Done", "Leave", "Stay"];
/// Presses of Down (and then Up) a page's walk takes at most.
const MAX_WALK: usize = 64;
/// Of a walk cut at `MAX_WALK`, the rows first drawn this many presses before the cut are not counted as missed: the list
/// showed them, the walk stopped before it got there.
const LAST_SCREENS: usize = 16;

/// Pages that take every button themselves: Test buttons lights up what is pressed and leaves on HOME held (its own journeys
/// in tests/user_journeys.rs); the explorer only checks they can be left.
const OWN_KEYS: &[&str] = &["settings:TestButtons"];

#[derive(Default)]
struct Report {
    failures: BTreeSet<String>,
    /// Keys that do something on a page whose bar doesn't name them (not A or B): for the report, not a failure.
    unnamed: BTreeSet<String>,
    pages: BTreeMap<String, usize>,
    notes: BTreeSet<String>,
    /// Replays that had to go one button at a time.
    slow_replays: usize,
    /// Per page: how often Up or Down moved the selection, and how often that move asked for the haptic tick and for a
    /// sound (`@feedback`). Every move gives both, on every page (2026-11-08: the switcher, quick settings, the power
    /// menu, the first start and more gave no tick).
    feedback: BTreeMap<String, Feedback>,
}

#[derive(Default, Clone, Copy, Debug)]
struct Feedback {
    moves: usize,
    ticks: usize,
    sounds: usize,
}

struct Explorer<'a> {
    card: &'a Card,
    profile: Profile,
    onboarded: bool,
    env: Vec<(&'static str, &'static str)>,
    ui: Option<Ui>,
    runs: usize,
    report: Report,
    /// Unique focused rows in the order actually observed by Down.
    walked_rows: BTreeMap<String, Vec<String>>,
    started: Instant,
    budget: Duration,
    max_depth: usize,
    /// Time spent starting pocket-ui and replaying the buttons to a page, for the report.
    replaying: Duration,
    /// The page the explorer was on when its time ran out: the test fails, as a timeout, never as a pass.
    timed_out: Option<String>,
    /// Every page must say something of its own besides the hint bar and the clock (an empty library: never a blank page).
    says_something: bool,
}

/// How a walk ended.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Walked {
    Round,
    Stopped,
    Left,
    Cut,
    Ended,
}

/// The shelf, a game, or full-screen idle stages (Pocket TV, Desk charge): where a page that is done goes (Finish,
/// Continue, Start now), not a menu page whose B returns to the opener.
fn leaves(at: &str) -> bool {
    at.starts_with("shelf:")
        || at == "game"
        || at.starts_with("game / ")
        || at == "pocket tv"
        || at.starts_with("pocket tv / ")
        || at == "desk charge"
        || at.starts_with("desk charge / ")
}

/// Pages side by side, turned with L1 and R1: Settings' categories (the symbols at the top) and a game's Game details
/// sections (docs/user/library.md). Neither is inside the other: they are walked at the same depth, the other key comes
/// back, and B leaves them all for the same place (Settings closes, a section goes back to the card's overview).
fn side_by_side(from: &str, to: &str) -> bool {
    let section = |at: &str| {
        let sections = [Section::Play, Section::Saves, Section::Info, Section::Media, Section::Extras];
        at.strip_prefix("card:").is_some_and(|name| sections.iter().any(|s| s.title() == name))
    };
    (from.starts_with("settings:List ") && to.starts_with("settings:List ")) || (section(from) && section(to))
}

/// Pages of text with rows in it: Down steps into the rows once they are in view, Up from the first row leaves them and
/// scrolls the text again (docs/user/library.md, the game card's D-pad Up / Down), so no row is selected then.
const SCROLLS_PAST_ROWS: &[&str] = &["card"];

/// The page without what covers it ("settings:Sync / notice" is "settings:Sync").
fn page_of(at: &str) -> &str {
    at.split(" / ").next().unwrap_or(at)
}

/// A frame's page and focused row, as a player would point at them.
fn spot(f: &Frame) -> String {
    match f.focused() {
        Some(n) => format!("{} › “{n}”", f.at),
        None => f.at.clone(),
    }
}

/// A list can reopen on a saved selection or gain new entries at the
/// front. Only plan moves here. The caller verifies the resulting page
/// and row against the original walk before using them.
fn row_moves(from: &Frame, want: &Frame, rows: Option<&[String]>) -> Option<Vec<&'static str>> {
    if from.at != want.at {
        return None;
    }
    let current = from.focused()?;
    let target = want.focused()?;
    let (a, b) = match (from.list, want.list) {
        (Some((a, n)), Some((b, m))) if n > m => (a, b + (n - m)),
        _ => {
            let rows = rows?;
            (rows.iter().position(|name| name == &current)?, rows.iter().position(|name| name == &target)?)
        }
    };
    (a.abs_diff(b) <= MAX_WALK).then(|| vec![if a < b { "down" } else { "up" }; a.abs_diff(b)])
}

impl<'a> Explorer<'a> {
    fn new(card: &'a Card, profile: Profile, onboarded: bool, env: Vec<(&'static str, &'static str)>) -> Self {
        let max_depth = if onboarded { MAX_DEPTH } else { FIRST_START_DEPTH };
        Explorer { card, profile, onboarded, env, ui: None, runs: 0, report: Report::default(), walked_rows: BTreeMap::new(), started: Instant::now(), budget: test_clock::timeout(Duration::from_secs(900)), max_depth, replaying: Duration::ZERO, timed_out: None, says_something: false }
    }

    fn fail(&mut self, msg: String) {
        self.report.failures.insert(format!("[{}] {msg}", self.profile.name));
    }

    /// A fresh pocket-ui, then `path`, a frame after each button. None: it ended on the way.
    fn replay(&mut self, path: &[String]) -> Option<Frame> {
        self.replay_to(path, None)
    }

    /// A fresh pocket-ui, then `path`: all buttons in one go and one settled frame, which is how the UI takes them; when
    /// that lands elsewhere than `want` (a page that reads its rows on a thread was not ready yet), again one button and one
    /// settled frame at a time, as the walk went.
    fn replay_to(&mut self, path: &[String], want: Option<&Frame>) -> Option<Frame> {
        let t = Instant::now();
        // Only on a replay with a known destination: START and the
        // consecutive category switches are synchronous. Send them together
        // like directions. The original walk checks each tab separately.
        let tabs = if want.is_some() && self.onboarded && path.first().is_some_and(|k| k == "start") {
            1 + path[1..].iter().take_while(|k| matches!(k.as_str(), "l1" | "r1")).count()
        } else {
            0
        };
        let rows = want.and_then(|w| self.walked_rows.get(&w.at)).cloned();
        let regions = want.and_then(|w| w.at.strip_suffix(":zones"))
            .and_then(|time| self.walked_rows.get(&format!("{time}:regions"))).cloned();
        let quick = self.start_ui().and_then(|ui| {
            // Paint the destination category before moving through its rows.
            let prefix: Vec<&str> = path[..tabs].iter().map(String::as_str).collect();
            let mut f = ui.settled(&prefix).ok()?;
            let mut run: Vec<&str> = Vec::new();
            for k in &path[tabs..] {
                run.push(k.as_str());
                if !["up", "down", "left", "right"].contains(&k.as_str()) {
                    f = ui.settled(&run).ok()?;
                    run.clear();
                    // The zone list and the current zone arrive independently.
                    // If the picker opened on a different continent, return
                    // to the entry of the original walk before following it.
                    if let Some(order) = regions.as_ref().filter(|_| f.at.ends_with(" / time:regions")) {
                        let current = f.focused()?;
                        let distance = order.iter().position(|row| row == &current)?;
                        if distance > 0 {
                            f = ui.settled(&vec!["up"; distance]).ok()?;
                            if f.focused().as_ref() != order.first() {
                                return None;
                            }
                        }
                    }
                }
            }
            // A picker can remember its last choice across starts. The
            // original walk checked every step from the old entry. On a
            // replay use the distance from the newly selected row, and
            // still require the exact destination or retry the full path.
            if let Some(w) = want.filter(|_| run.iter().all(|k| *k == "down")) {
                if let Some(moves) = row_moves(&f, w, rows.as_deref()) {
                    run = moves;
                }
            }
            if !run.is_empty() {
                f = ui.settled(&run).ok()?;
            }
            Some(f)
        });
        let landed = |f: &Frame| want.is_none_or(|w| f.at == w.at && f.focused() == w.focused());
        let f = match quick {
            Some(f) if landed(&f) => Some(f),
            _ if path.is_empty() => quick,
            _ => {
                self.report.slow_replays += 1;
                self.start_ui().and_then(|ui| {
                    let mut f = ui.settled(&[]).ok();
                    for k in path {
                        f = f.and_then(|_| ui.settled(&[k.as_str()]).ok());
                    }
                    f
                })
            }
        };
        self.replaying += t.elapsed();
        f
    }

    /// A new pocket-ui on a fresh copy of the card, in place of the one running.
    fn start_ui(&mut self) -> Option<&mut Ui> {
        self.ui = None;
        self.runs += 1;
        self.ui = Some(Ui::start(self.card, &self.profile, self.onboarded, self.runs, &self.env));
        self.ui.as_mut()
    }

    fn press(&mut self, keys: &[&str]) -> Result<Frame, Exited> {
        let ui = self.ui.as_mut().expect("a running UI");
        let f = ui.settled(keys)?;
        self.check_where(&f);
        Ok(f)
    }

    /// `keys` did something: a frame on the way, or the one it settled on, is not `before`.
    fn changes(&mut self, keys: &[&str], before: &Frame) -> Result<(Frame, bool), Exited> {
        let ui = self.ui.as_mut().expect("a running UI");
        let (f, seen) = ui.watched(keys)?;
        let changed = seen.iter().any(|g| !g.same(before));
        for g in &seen {
            self.check_where(g);
        }
        Ok((f, changed))
    }

    /// `@where` names the page that was painted: a page the record names wrongly is one the walk would take for another
    /// (the Date and time page was "settings:List System" and never explored, 2026-11-08).
    fn check_where(&mut self, f: &Frame) {
        if !f.painted.is_empty() && !f.painter.is_empty() && f.painted != f.painter {
            self.fail(format!("{}: the {} painter painted it, but @where names a page of the {} painter", f.at, f.painted, f.painter));
        }
        // A handheld without a Wi-Fi chip (tests/no_wifi_walk.rs): no page it reaches tells the player to
        // use Wi-Fi. Updates is its own (update-from-card).
        // The Manual is docs/user for every handheld; its pages say per feature what needs Wi-Fi.
        if NO_WIFI_DEVICES.contains(&self.profile.device) && !f.at.contains("Updates") && !f.at.starts_with("settings:Manual") {
            let text = f.strings.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>().join(" ");
            for advice in WIFI_ADVICE {
                if text.contains(advice) {
                    self.fail(format!("{}: tells a handheld without Wi-Fi “{advice}”", spot(f)));
                }
            }
        }
    }

    /// Back where `want` was (its page and focused row, and its words): B while the page differs, the same key again while
    /// the words do (a switch going round), the opposite direction, and else a fresh start along `path`.
    fn restore(&mut self, want: &Frame, path: &[String], key: &str) -> Option<Frame> {
        self.restore_from(want, path, key, None)
    }

    fn restore_from(&mut self, want: &Frame, path: &[String], key: &str, opener: Option<&Frame>) -> Option<Frame> {
        let mut f = self.press(&[]).ok()?;
        if f.same(want) {
            return Some(f);
        }
        // Choosing a value can close its picker and leave the parent
        // focused on the same row. Reopen from that exact control before
        // trying B or restarting. A saved choice can move the initial focus,
        // so replaying the old number of Down presses would overshoot.
        if let Some(parent) = opener {
            // Picking a city goes back two levels to Time. Opening its
            // region again selects the chosen city without another boot.
            if want.at.ends_with(" / time:zones") && parent.at.ends_with(" / time:regions")
                && f.at.ends_with(" / time") && f.names_hint("a")
            {
                if let Ok(regions) = self.press(&["a"]) {
                    f = regions;
                }
            }
            if f.at == parent.at && f.at != want.at && f.names_hint("a")
                && want.focused().is_some() && parent.focused().is_some() && f.focused() == parent.focused()
            {
                if let Ok(reopened) = self.press(&["a"]) {
                    if reopened.at == want.at && reopened.focused() == want.focused() {
                        return Some(reopened);
                    }
                    f = reopened;
                }
            }
        }
        if f.at != want.at {
            for _ in 0..3 {
                match self.press(&["b"]) {
                    Ok(g) if g.same(want) => return Some(g),
                    Ok(g) if g.at == want.at => {
                        f = g;
                        break;
                    }
                    Ok(g) => f = g,
                    Err(_) => break,
                }
            }
        }
        // Stay in a picker when it reopens on a different row. This
        // also restores the entry after walking a list to its other end.
        if key.is_empty() || opener.is_some() {
            if let Some(moves) = row_moves(&f, want, self.walked_rows.get(&want.at).map(Vec::as_slice)) {
                if !moves.is_empty() {
                    if let Ok(g) = self.press(&moves) {
                        if g.same(want) || (opener.is_some() && g.at == want.at && g.focused() == want.focused()) {
                            return Some(g);
                        }
                        f = g;
                    }
                }
            }
        }
        if f.at == want.at && f.focused() == want.focused() {
            let again: Vec<&str> = match key {
                // B dismisses the confirmation. Repeating A would restore
                // the backup and restart the UI, or create more backups.
                "a" if want.at == "settings:Backup" => vec!["b"],
                "left" => vec!["right"],
                "right" => vec!["left"],
                k => vec![k; 4],
            };
            for k in again {
                match self.press(&[k]) {
                    Ok(g) if g.same(want) => return Some(g),
                    Ok(g) if g.at != want.at => break,
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        }
        let mut g = self.replay_to(path, Some(want))?;
        let target = want.focused();
        // A newly opened backup page starts with its three actions
        // while it reads the dated rows already seen on this walk.
        if want.at == "settings:Backup" && want.list.is_some_and(|(_, n)| n > 3) {
            let until = Instant::now() + test_clock::timeout(Duration::from_secs(10));
            while g.at == want.at && g.list.is_some_and(|(_, n)| n == 3) && Instant::now() < until {
                let Ok(next) = self.press(&[]) else { break };
                g = next;
            }
        }
        if g.at == want.at && g.focused() == target {
            return Some(g);
        }
        // A saved choice may now be outside the original walk, or a new
        // dated backup may have shifted every older one. Search the real
        // list and verify the focus before trying the row's keys. Both
        // lists wrap, including the country picker with over 200 entries.
        if g.at == want.at && target.is_some() {
            let count = g.list.map_or(4 * MAX_WALK, |(_, n)| n);
            for _ in 0..count {
                let Ok(next) = self.press(&["down"]) else { break };
                if next.at != want.at {
                    break;
                }
                if next.focused() == target {
                    return Some(next);
                }
                if next.list == g.list && next.same(&g) {
                    break;
                }
                g = next;
            }
        }
        self.fail(format!("{} {:?}: could not restore the row for its checks, reached {} {:?}", spot(want), want.list, spot(&g), g.list));
        None
    }

    /// The time is up (the budget follows the machine's load): remembers the page it happened on, for the failure.
    fn out_of_time(&mut self, at: &str) -> bool {
        let up = self.started.elapsed() > self.budget;
        if up && self.timed_out.is_none() {
            self.timed_out = Some(at.to_string());
        }
        up
    }

    /// One walk from the UI's frame `from` in `dir`: the frames after each press, until the focus comes round to one seen,
    /// stops (a press changes nothing), leaves the page or the walk's length is reached.
    fn walk(&mut self, from: &Frame, dir: &str) -> (Vec<Frame>, Walked) {
        let mut frames: Vec<Frame> = Vec::new();
        let mut last = from.clone();
        for _ in 0..MAX_WALK {
            let Ok(f) = self.press(&[dir]) else {
                self.fail(format!("{}: {dir} ended pocket-ui", spot(&last)));
                return (frames, Walked::Ended);
            };
            // Up on a settings list's first row goes to its categories (`settings_tabs_with_the_dpad`): the list's end, not
            // a way out. A category of one row (for example a board with Wi-Fi alone) meets it on the walk Up.
            let to_tabs = dir == "up" && from.at.strip_prefix("settings:List ").is_some_and(|c| f.at == format!("settings:Tabs {c}"));
            if to_tabs {
                return (frames, Walked::Stopped);
            }
            if f.at != from.at {
                self.fail(format!("{}: {dir} left the page for {}", spot(&last), f.at));
                return (frames, Walked::Left);
            }
            self.check_focus(&last, &f, dir);
            self.note_feedback(&last, &f);
            if f.same(&last) {
                return (frames, Walked::Stopped);
            }
            let round = f.same(from) || frames.iter().any(|s| s.same(&f));
            frames.push(f.clone());
            if round {
                return (frames, Walked::Round);
            }
            last = f;
        }
        (frames, Walked::Cut)
    }

    /// Explores the page `path` leads to from a fresh start (the UI is on it, `entry` its frame): its rows, its keys, and the
    /// pages A (or another key) opens, one level deeper each. `ancestors`: the pages on the way, which A or B landing on is
    /// no new page.
    fn explore(&mut self, path: Vec<String>, entry: Frame, ancestors: Vec<String>, depth: usize, opener: Option<&Frame>) {
        if self.out_of_time(&entry.at) {
            return;
        }
        if leaves(&entry.at) && depth > 0 {
            // The shelf and a game are not this explorer's (tests/cabinet_navigation.rs and the journeys walk them).
            return;
        }
        *self.report.pages.entry(entry.at.clone()).or_default() += 1;
        if self.report.pages[&entry.at] > 1 {
            // Seen from another row: one walk per page.
            return;
        }
        // In Android's handheld view the finger reaches everything the pad does.
        if self.profile.extra_env.contains(&("POCKETUI_ANDROID_PROFILE", "1")) {
            for gap in touch_gaps_on(&entry) {
                self.fail(gap);
            }
        }
        if self.says_something {
            // What the page says of its own: not the clock, not a key or label of its hint bar, not its title (the top
            // line, with whatever stands beside it): a page that is only a title over an empty gap says nothing either.
            let own: Vec<&Rect> = entry.strings.iter().filter(|(_, s)| !clock(s) && !entry.hints.iter().any(|(k, l)| s.trim() == k || s.trim() == l)).map(|(r, _)| r).collect();
            let title = own.iter().map(|r| r.3).min();
            if !own.iter().any(|r| title.is_some_and(|t| r.1 >= t)) {
                self.fail(format!("{}: a blank page, nothing under its title but the hint bar ({})", entry.at, entry.hint_keys().join(" ")));
            }
        }
        // The rows, as Down reaches them from the entry and then Up from the entry: each focus once.
        let mut reached: BTreeSet<String> = entry.focused().into_iter().collect();
        let mut drawn: BTreeSet<String> = entry.controls().into_iter().map(|c| c.name).collect();
        // Rows a walk cut at its length showed only in its last screens: the list goes on, the walk stopped.
        let mut near_cut: BTreeSet<String> = BTreeSet::new();
        let note = |frames: &[Frame], how: &Walked, drawn: &mut BTreeSet<String>, reached: &mut BTreeSet<String>, near_cut: &mut BTreeSet<String>| {
            let tail = if *how == Walked::Cut { frames.len().saturating_sub(LAST_SCREENS) } else { frames.len() };
            for (i, f) in frames.iter().enumerate() {
                for c in f.controls() {
                    if drawn.insert(c.name.clone()) && i >= tail {
                        near_cut.insert(c.name.clone());
                    }
                }
                reached.extend(f.focused());
            }
        };
        let (downs, how) = self.walk(&entry, "down");
        note(&downs, &how, &mut drawn, &mut reached, &mut near_cut);
        if matches!(how, Walked::Ended | Walked::Left) {
            return;
        }
        let mut seq: Vec<Frame> = vec![entry.clone()];
        seq.extend(downs.iter().take_while(|f| !f.same(&entry)).cloned());
        if how != Walked::Round {
            // Back to the entry (Up as often as Down moved, else a fresh start), then Up from there.
            let moved = downs.len();
            let back: Vec<&str> = vec!["up"; moved];
            let at_entry = self.press(&back).is_ok_and(|f| f.at == entry.at && f.focused() == entry.focused());
            if at_entry || self.restore(&entry, &path, "").is_some() {
                let (ups, how) = self.walk(&entry, "up");
                note(&ups, &how, &mut drawn, &mut reached, &mut near_cut);
                if matches!(how, Walked::Ended | Walked::Left) {
                    return;
                }
            }
        }
        // A grid of tiles (Add games, the quick settings): every direction from every focus reached, going back with the
        // opposite one (a fresh start when that doesn't land), until no new focus turns up. Left/Right on a row of values
        // change the value and leave the focus: no new state, and the opposite key puts the value back.
        let mut extra: Vec<(Vec<String>, Frame)> = Vec::new();
        if near_cut.is_empty() && drawn.iter().any(|n| !reached.contains(n)) {
            let mut states: Vec<(Vec<String>, Frame)> = seq.iter().enumerate().map(|(j, f)| (vec!["down".to_string(); j], f.clone())).collect();
            let mut i = 0;
            while i < states.len() && states.len() < MAX_GRID && !self.out_of_time(&entry.at) {
                let (moves, at) = states[i].clone();
                for (dir, back) in [("right", "left"), ("left", "right"), ("down", "up"), ("up", "down")] {
                    let now = self.press(&[]).ok();
                    if !now.as_ref().is_some_and(|n| n.at == at.at && n.focused() == at.focused()) {
                        let full: Vec<String> = path.iter().chain(moves.iter()).cloned().collect();
                        match self.replay_to(&full, Some(&at)) {
                            Some(f) if f.at == at.at && f.focused() == at.focused() => {}
                            _ => break,
                        }
                    }
                    let Ok(f) = self.press(&[dir]) else { break };
                    if f.at != entry.at {
                        continue;
                    }
                    drawn.extend(f.controls().into_iter().map(|c| c.name));
                    if let Some(n) = f.focused() {
                        if reached.insert(n) {
                            let more: Vec<String> = moves.iter().cloned().chain([dir.to_string()]).collect();
                            states.push((more.clone(), f.clone()));
                            extra.push((more, f));
                        }
                    }
                    let _ = self.press(&[back]);
                }
                i += 1;
            }
        }
        if self.out_of_time(&entry.at) {
            // The grid's walk stopped for the time, not because no focus was left: no reachability verdict on rows it didn't
            // get to (a loaded gate machine, 07.11.2026, reported Add games' tiles as unreachable); the test fails as a timeout.
            return;
        }
        let missed: Vec<&String> = drawn.iter().filter(|n| !reached.contains(*n) && !near_cut.contains(*n)).collect();
        if !missed.is_empty() {
            self.fail(format!("{}: rows drawn that Up/Down never reach: {}", entry.at, missed.iter().map(|n| format!("“{n}”")).collect::<Vec<_>>().join(", ")));
        }
        if OWN_KEYS.contains(&page_of(&entry.at)) {
            self.report.notes.insert(format!("[{}] {}: takes every button itself; only leaving it is checked", self.profile.name, entry.at));
            return;
        }
        if let Some(rows) = seq.iter().map(Frame::focused).collect::<Option<Vec<_>>>() {
            if rows.iter().collect::<BTreeSet<_>>().len() == rows.len() {
                self.walked_rows.insert(entry.at.clone(), rows);
            }
        }
        // Each row of the Down walk: A, and the keys its hints name.
        let Some(mut here) = self.restore(&entry, &path, "") else { return };
        let mut tried: BTreeSet<(String, String)> = BTreeSet::new();
        for (j, want) in seq.iter().enumerate() {
            if self.out_of_time(&entry.at) {
                return;
            }
            let row_path: Vec<String> = path.iter().cloned().chain(std::iter::repeat_n("down".to_string(), j)).collect();
            if j > 0 {
                match self.press(&["down"]) {
                    Ok(f) if f.at == want.at && f.focused() == want.focused() => here = f,
                    _ => match self.restore(want, &row_path, "") {
                        Some(f) => here = f,
                        None => continue,
                    },
                }
            }
            self.try_a(&here, &row_path, &ancestors, depth);
            match self.restore_from(&here, &row_path, "a", opener) {
                Some(f) => here = f,
                None => continue,
            }
            // The keys the hints name on this row, each once per page and word. A key that opens a page of its own (X
            // "Style…", START "Skip the rest", the first start's B "Continue offline") is followed like A.
            for (k, label) in here.hints.clone() {
                let keys = keys_of(&k);
                let back = k == "B" && BACK_WORDS.contains(&label.as_str());
                if k == "A" || back || k == "HOME" || label.to_lowercase().contains("hold") || !tried.insert((k.clone(), label.clone())) {
                    continue;
                }
                if keys.is_empty() {
                    self.report.notes.insert(format!("[{}] {}: a hint key the explorer doesn't know: “{k} {label}”", self.profile.name, here.at));
                    continue;
                }
                let mut works = false;
                for key in keys {
                    match self.changes(&[key], &here) {
                        Ok((f, changed)) => {
                            works |= changed;
                            // Tabs (`side_by_side`): walked at the same depth, and the other key comes back instead of B.
                            let tab = matches!(key, "l1" | "r1") && side_by_side(&here.at, &f.at);
                            // A view switch: SELECT turns a game's box to its card page and back (docs/user/library.md "SELECT
                            // Box"/"SELECT Details", remembered per card); both views are the same card. SELECT, named on both
                            // bars, is the way back, and B on the page goes back one step to the box too (RG Rotate 05.12.2026).
                            let switch = key == "select" && here.at == "box" && f.at == "card" && f.names_hint("select");
                            if f.at != here.at && !leaves(&f.at) && !ancestors.contains(&f.at) && !self.report.pages.contains_key(&f.at) && (tab || depth < self.max_depth) {
                                let child_path: Vec<String> = row_path.iter().cloned().chain([key.to_string()]).collect();
                                let mut more = ancestors.clone();
                                more.push(here.at.clone());
                                self.explore(child_path.clone(), f.clone(), more, if tab { depth } else { depth + 1 }, None);
                                if tab {
                                    self.check_tab_back(&here, &f, &child_path, if key == "l1" { "r1" } else { "l1" });
                                } else if switch {
                                    self.check_switch_back(&here, &f, &child_path, key);
                                    self.check_switch_back(&here, &f, &child_path, "b");
                                } else if key != "b" {
                                    // B undoes what another key opened; not what B itself did.
                                    self.check_back(&here, &f, &child_path, false);
                                }
                            }
                        }
                        // It ended pocket-ui: it did something.
                        Err(_) => works = true,
                    }
                    match self.restore(&here, &row_path, key) {
                        Some(f) => here = f,
                        None => break,
                    }
                    if works {
                        break;
                    }
                }
                if !works {
                    self.fail(format!("{}: the hint bar names “{k} {label}”, and it does nothing", spot(&here)));
                }
            }
        }
        // The tiles only the grid's walk found: A on each (a fresh start there each).
        for (moves, want) in extra {
            if self.out_of_time(&entry.at) {
                return;
            }
            let row_path: Vec<String> = path.iter().chain(moves.iter()).cloned().collect();
            let Some(here) = self.replay_to(&row_path, Some(&want)) else { continue };
            if here.focused() == want.focused() {
                self.try_a(&here, &row_path, &ancestors, depth);
            }
        }
        // Keys the bar doesn't name, once per page on its first row.
        let Some(first) = self.restore(&entry, &path, "") else { return };
        let keys: Vec<&str> = OTHER_KEYS.iter().chain(if depth == 0 { ENTRY_KEYS } else { &[] }).copied().collect();
        for key in keys {
            if first.names_hint(key) {
                continue;
            }
            let Ok((f, changed)) = self.changes(&[key], &first) else {
                self.report.notes.insert(format!("[{}] {}: {key} ended pocket-ui", self.profile.name, spot(&first)));
                if self.restore(&first, &path, "").is_none() {
                    return;
                }
                continue;
            };
            if changed && self.changes_again(key, &first, &path) {
                self.report.unnamed.insert(format!("[{}] {}: {} works ({}) but the hint bar names {}", self.profile.name, first.at, key.to_uppercase(), if f.at != first.at { f.at.clone() } else { "the page changes".into() }, first.hint_keys().join(" ")));
            }
            if self.restore(&first, &path, key).is_none() {
                return;
            }
        }
    }

    /// A on the row `here` (the UI is there): a page of its own is explored and B must come back from it; a change on this
    /// page needs an A hint; nothing at all must not have one.
    fn try_a(&mut self, here: &Frame, row_path: &[String], ancestors: &[String], depth: usize) {
        if here.focused().as_deref().is_some_and(|n| NOT_PRESSED.iter().any(|p| n.starts_with(p))) {
            return;
        }
        match self.changes(&["a"], here) {
            Err(_) => {
                self.report.notes.insert(format!("[{}] {}: A ended pocket-ui (a restart or quit)", self.profile.name, spot(here)));
            }
            Ok((f, _)) if f.at != here.at && leaves(&f.at) => {
                // A went to the shelf or into a game (Finish, Continue): leaving, not a page.
            }
            Ok((f, _)) if f.at != here.at && !ancestors.contains(&f.at) && depth < self.max_depth => {
                let child_path: Vec<String> = row_path.iter().cloned().chain(["a".to_string()]).collect();
                let mut more = ancestors.to_vec();
                more.push(here.at.clone());
                self.explore(child_path.clone(), f.clone(), more, depth + 1, Some(here));
                self.check_back(here, &f, &child_path, true);
            }
            // The card's Delete sheet guards A against a double press (no A for DELETE_A_GUARD after it opens, so the A that
            // opened it can't also arm it): the explorer's press comes milliseconds after, a player's later. There only, once
            // more after the guard; that A arms the sheet and stays on it (the second, deleting A is never pressed).
            Ok((_, false)) if here.names_hint("a") && page_of(&here.at) == "card:Delete" => {
                std::thread::sleep(pocket_ui::game_card::DELETE_A_GUARD + Duration::from_millis(150));
                match self.changes(&["a"], here) {
                    Ok((f, true)) if f.at == here.at => {
                        self.report.notes.insert(format!("[{}] {}: A works after a pause (a guard against a double press)", self.profile.name, spot(here)));
                    }
                    Ok((f, true)) => self.fail(format!("{}: A after the guard went to {} instead of arming the sheet", spot(here), f.at)),
                    Ok((_, false)) => self.fail(format!("{}: the hint bar names A, and A does nothing", spot(here))),
                    Err(_) => self.fail(format!("{}: A after the guard ended pocket-ui", spot(here))),
                }
            }
            Ok((_, false)) if here.names_hint("a") => self.fail(format!("{}: the hint bar names A, and A does nothing", spot(here))),
            // A row of values whose hint names Left/Right for the change: A stepping it too is a second way, not a hidden one.
            Ok((f, true)) if !here.names_hint("a") && f.at == here.at && (here.names_hint("left") || here.names_hint("right")) => {
                self.report.unnamed.insert(format!("[{}] {}: A changes the value as Left/Right do", self.profile.name, spot(here)));
            }
            Ok((f, true)) if !here.names_hint("a") && f.at == here.at && self.changes_again("a", here, row_path) => {
                self.fail(format!("{}: A changes the page but the hint bar doesn't name A ({})", spot(here), here.hint_keys().join(" ")))
            }
            _ => {}
        }
    }

    /// A key seemed to change `here` though nothing names it: again from a fresh start, once the page stands still (a page
    /// still reading or counting changes by itself). True when it still does.
    fn changes_again(&mut self, key: &str, here: &Frame, row_path: &[String]) -> bool {
        let Some(mut f) = self.replay_to(row_path, Some(here)) else { return false };
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let Ok(g) = self.press(&[]) else { return false };
            // Wait until any asynchronous page load (`@busy`, e.g. Remote access reading sshd) has finished:
            // two identical frames while still loading do not mean the page has settled.
            if !g.busy && g.same(&f) {
                break;
            }
            if Instant::now() > until {
                self.report.notes.insert(format!("[{}] {}: the page keeps changing by itself; {} not judged", self.profile.name, spot(here), key.to_uppercase()));
                return false;
            }
            f = g;
        }
        // An asynchronous read can finish between the original frame and this recheck (Remote access: Off
        // without an address becomes externally enabled). Judge the key against the bar the settled page offers.
        if f.names_hint(key) {
            return false;
        }
        self.changes(&[key], &f).is_ok_and(|(_, changed)| changed)
    }

    /// The list moved its selection (`@list`): the picture changed, and the focus mark is on the selected row when it is on
    /// the list at all (a page with tiles above the list keeps the focus there).
    /// A move of the selection (the focused row or the list's selected row changed): did it ask for a tick and a sound?
    fn note_feedback(&mut self, before: &Frame, after: &Frame) {
        let Some(said) = &after.feedback else { return };
        let moved = after.focused() != before.focused() || after.list.map(|l| l.0) != before.list.map(|l| l.0);
        if !moved || after.at != before.at {
            return;
        }
        let e = self.report.feedback.entry(after.at.clone()).or_default();
        if !said.contains("tick") || !said.contains("sound:") {
            eprintln!("feedback diagnostic {}: before focus={:?} list={:?}; after focus={:?} list={:?}; feedback={said:?}", after.at, before.focused(), before.list, after.focused(), after.list);
        }
        e.moves += 1;
        e.ticks += usize::from(said.split(' ').any(|w| w == "tick"));
        e.sounds += usize::from(said.split(' ').any(|w| w.starts_with("sound:")));
    }

    fn check_focus(&mut self, before: &Frame, after: &Frame, dir: &str) {
        // Grids need no touch-list metadata. A move must still leave a visible selection on a drawn control. Not on a page
        // of text whose rows come into view as it scrolls (`SCROLLS_PAST_ROWS`): Up from its first row reads on above it.
        if before.focused().is_some() && after.focused().is_none() && after.controls().len() > 1 && !SCROLLS_PAST_ROWS.contains(&page_of(&after.at)) {
            self.fail(format!("{}: after {dir} no drawn control shows the focus", after.at));
        }
        let (Some((sel, _)), Some((was, _))) = (after.list, before.list) else { return };
        if sel != was && after.hash == before.hash {
            self.fail(format!("{}: {dir} moves the selection (row {was} → {sel}) and the picture stays the same", spot(before)));
        }
        let on = |f: &Rect, r: &Rect| overlap(f, r) * 2 > area(r).min(area(f));
        let Some((r, _)) = after.hits.iter().find(|(_, i)| *i == sel) else { return };
        if after.focus.is_empty() && after.controls().len() > 1 {
            self.fail(format!("{}: after {dir} the list's row {sel} is selected and nothing on the page shows the focus", after.at));
        } else if !after.focus.iter().any(|f| on(f, r)) && after.focus.iter().any(|f| after.hits.iter().any(|(h, i)| *i != sel && on(f, h))) {
            self.fail(format!("{}: after {dir} the list's row {sel} is selected and the focus mark is on another row", after.at));
        }
    }

    /// B from the page `child_entry` (opened from `parent` by `child_path`'s last key) must come back to `parent`'s page and
    /// row, in at most two presses (a dialog first), and a page B leaves must say B in its bar. A Settings page opened from
    /// outside Settings (a deep link: the update card's A, the leave dialog's Report a problem) goes back into Settings.
    /// `by_a`: A opened it, so B comes back to that row; a shortcut key (Y "From your phone" on a system tile) only has to come
    /// back to the page.
    /// A tab (`side_by_side`) reached with L1 or R1: the other key (`back`) goes to the tab it came from, and the hint bar
    /// names both.
    fn check_tab_back(&mut self, parent: &Frame, child_entry: &Frame, child_path: &[String], back: &str) {
        let Some(child) = self.replay_to(child_path, Some(child_entry)) else { return };
        if !(child.names_hint("l1") && child.names_hint("r1")) {
            self.fail(format!("{}: a tab without L1 and R1 in its hint bar ({})", child.at, child.hint_keys().join(" ")));
        }
        match self.press(&[back]) {
            Ok(g) if g.at == parent.at => {}
            Ok(g) => self.fail(format!("{}: {} goes to {} instead of {}", child.at, back.to_uppercase(), g.at, parent.at)),
            Err(_) => self.fail(format!("{}: {} ended pocket-ui", child.at, back.to_uppercase())),
        }
    }

    /// A second view of the same thing reached with `key` (SELECT: a game's box and its card page): `key` again shows the
    /// first view (and B, one step back: `key` "b").
    fn check_switch_back(&mut self, parent: &Frame, child_entry: &Frame, child_path: &[String], key: &str) {
        let Some(_child) = self.replay_to(child_path, Some(child_entry)) else { return };
        match self.press(&[key]) {
            Ok(g) if g.at == parent.at => {}
            Ok(g) => self.fail(format!("{}: {} goes to {} instead of back to {}", child_entry.at, key.to_uppercase(), g.at, parent.at)),
            Err(_) => self.fail(format!("{}: {} ended pocket-ui", child_entry.at, key.to_uppercase())),
        }
    }

    fn check_back(&mut self, parent: &Frame, child_entry: &Frame, child_path: &[String], by_a: bool) {
        // Where the walk of the child page left the UI: still on that page, B goes from there; else a fresh start.
        let here = self.press(&[]).ok().filter(|f| f.at == child_entry.at);
        let child = match here {
            Some(f) => f,
            None => match self.replay_to(child_path, Some(child_entry)) {
                Some(f) => f,
                None => return,
            },
        };
        // What the page's entry said (its hints are the ones a player sees on arriving).
        let child = Frame { hints: child_entry.hints.clone(), ..child };
        let deep_link = child.at.starts_with("settings:") && !parent.at.starts_with("settings:");
        let mut f = child.clone();
        for presses in 1..=2 {
            let Ok(g) = self.press(&["b"]) else {
                self.fail(format!("{}: B ended pocket-ui", spot(&child)));
                return;
            };
            // The parent's page, also when what covered it has closed since (the quick settings, a card said once).
            // A first-start stage goes back a stage, opened as when reached forward (`Setup::go_back_a_stage`): from your
            // games reached by a time zone's list (no Wi-Fi chip, so the time zone is the stage before), B shows the time
            // zone's card, not that list (R36S explorer, 15.11.).
            let stage_back = !self.onboarded && parent.at.starts_with("setup:zone: ") && !child.at.starts_with("setup:zone") && page_of(&g.at) == "setup:zone";
            let landed = page_of(&g.at) == page_of(&parent.at) || stage_back || (deep_link && g.at.starts_with("settings:") && g.at != child.at);
            if landed {
                if by_a && g.at == parent.at && !g.same_row(parent) {
                    self.fail(format!("{}: B goes back to {} but not to the row it came from ({:?} instead of {:?})", child.at, parent.at, g.focused(), parent.focused()));
                }
                if presses == 1 && !child.names_hint("b") && !OWN_KEYS.contains(&page_of(&child.at)) {
                    self.fail(format!("{}: B goes back, and the hint bar doesn't say so ({})", child.at, child.hint_keys().join(" ")));
                }
                return;
            }
            if g.same(&f) {
                break;
            }
            f = g;
        }
        // Another key the bar names for going back (the first start's L1 Back).
        let back = child.hints.iter().find(|(k, l)| k != "B" && BACK_WORDS.contains(&l.as_str())).cloned();
        if let Some((k, l)) = back {
            if let Some(f) = self.replay_to(child_path, Some(child_entry)) {
                if let Some(key) = keys_of(&k).first() {
                    if self.press(&[key]).is_ok_and(|g| g.at == parent.at) {
                        self.report.notes.insert(format!("[{}] {}: leaves with “{k} {l}”, not B", self.profile.name, f.at));
                        return;
                    }
                }
            }
        }
        self.fail(format!("{}: B does not lead back to {} (opened from {})", child.at, parent.at, spot(parent)));
    }

    /// The card on the shelf saying a newer pocket-ui is ready (its keys are in its words, "Press A for Settings › System ›
    /// Updates, B to close."): A goes to the Updates page and B from there back, B on the card closes it. On Android's
    /// handheld view the card leaves A to the shelf ("A plays as usual, B closes the card"): A must not open Updates
    /// there, only stay on the shelf (Shelf look) or launch the focused game (Cabinet look).
    fn update_card(&mut self) {
        let Some(card) = self.replay(&[]) else { return };
        if !card.at.ends_with(" / notice") {
            self.fail(format!("the newer-version card is not on the shelf ({})", card.at));
            return;
        }
        let android = self.profile.extra_env.iter().any(|(k, _)| *k == "POCKETUI_ANDROID_PROFILE");
        match self.press(&["a"]) {
            Ok(f) if android && (f.at.starts_with("shelf:") || f.at == "game") => {}
            Ok(f) if android => self.fail(format!("A on the newer-version card goes to {} instead of staying on the shelf or launching the game", f.at)),
            Ok(f) if f.at == "settings:Updates" => self.check_back(&card, &f, &["a".to_string()], true),
            Ok(f) => self.fail(format!("A on the newer-version card goes to {} instead of Settings › System › Updates", f.at)),
            Err(_) => self.fail("A on the newer-version card ended pocket-ui".to_string()),
        }
        let Some(card) = self.replay(&[]) else { return };
        match self.press(&["b"]) {
            Ok(f) if f.at == page_of(&card.at) => {}
            Ok(f) => self.fail(format!("B on the newer-version card leads to {} instead of closing it", f.at)),
            Err(_) => self.fail("B on the newer-version card ended pocket-ui".to_string()),
        }
        *self.report.pages.entry(card.at).or_default() += 1;
    }

    /// Explores what `keys` open from a fresh start, as a page of its own.
    fn entry(&mut self, keys: &[&str], ancestors: &[&str]) {
        let path: Vec<String> = keys.iter().map(|k| k.to_string()).collect();
        let Some(f) = self.replay(&path) else {
            self.fail(format!("{keys:?} from a fresh start ended pocket-ui"));
            return;
        };
        // START opens a category's list at once (SETTINGS-IA package 2): it stands where the categories page's lists stood,
        // one level in, so the walk reaches as deep into Settings as before (the first start behind Help & tools is
        // `Part::FirstStart`'s walk).
        let depth = usize::from(f.at.starts_with("settings:List "));
        self.explore(path, f, ancestors.iter().map(|a| a.to_string()).collect(), depth, None);
    }

    fn finish(mut self) -> (Report, usize, usize) {
        let frames = self.ui.as_ref().map_or(0, |u| u.frames);
        if let Some(at) = self.timed_out.take() {
            let budget = self.budget.as_secs();
            self.fail(format!("explorer ran out of time at {at} (budget {budget} s for this machine's load): pages after it not walked, nothing proven unreachable"));
        }
        self.report.notes.insert(format!("[{}] {} starts ({} replayed one button at a time), {:.0} s starting and replaying", self.profile.name, self.runs, self.report.slow_replays, self.replaying.as_secs_f64()));
        (self.report, self.runs, frames)
    }
}

/// What one test explores.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    /// START on the shelf: every category, row and page of Settings.
    Settings,
    /// What covers the shelf or a game: the quick settings (HOME), the power menu, SELECT + START's dialog, the pause menu of
    /// a game, the card saying a newer pocket-ui is ready.
    Overlays,
    /// The first start on a fresh card, every step from the welcome.
    FirstStart,
    /// A card with its consoles and no game in them: the shelf's empty page and every key it offers, Recent games (SELECT),
    /// and every page of Settings (Saves, Screenshots, Ports, Game check, Add games on an empty library). Every page says
    /// something besides its hint bar.
    EmptyLibrary,
}

fn run(profile: Profile, part: Part) {
    let card = Card::with_games(&profile, part != Part::EmptyLibrary);
    let started = Instant::now();
    let mut reports = Vec::new();
    let mut starts = 0;
    let mut explore = |onboarded: bool, env: Vec<(&'static str, &'static str)>, entries: &[&[&str]]| {
        let mut ex = Explorer::new(&card, profile, onboarded, env);
        ex.says_something = part == Part::EmptyLibrary;
        let home = ex.replay(&[]).expect("pocket-ui starts").at;
        for keys in entries {
            if keys.is_empty() && home.ends_with(" / notice") {
                ex.update_card();
            } else {
                ex.entry(keys, &[&home]);
            }
        }
        let (report, runs, _) = ex.finish();
        starts += runs;
        reports.push(report);
    };
    match part {
        Part::Settings => explore(true, Vec::new(), &[&["start"][..]]),
        Part::Overlays => {
            // A game first (the stand-in), then HOME: the pause menu.
            explore(true, Vec::new(), &[&["home"][..], &["powermenu"][..], &["leave"][..], &["a", "a", "home"][..]]);
            // The card, and (outside Android, where A plays as usual instead of opening Updates) the Updates page it opens.
            let android = profile.extra_env.iter().any(|(k, _)| *k == "POCKETUI_ANDROID_PROFILE");
            let notice_entries: &[&[&str]] = if android { &[&[][..]] } else { &[&[][..], &["a"][..]] };
            explore(true, vec![("POCKETUI_UPDATE_HINT", "99.0.0")], notice_entries);
        }
        // A time zone the system already has, as the ROCKNIX mock has New York: a Brick build's mock took the zone of
        // the computer running the test (UTC in a container), which counts as unknown, so a fresh start showed the
        // time zone stage while the walk had skipped it after choosing a zone on the Wi-Fi page, and its replays
        // landed on other pages (Brick and Smart Pro red, 14.11.). The stage itself: the ROCKNIX first start and the
        // journeys' fresh UTC start.
        Part::FirstStart => explore(false, vec![("POCKETUI_MOCK_ZONE", "America/New_York")], &[&[][..]]),
        // The shelf as it opens (its empty page: A, B, X, START and the hint bar), Recent games, Settings.
        Part::EmptyLibrary => explore(true, Vec::new(), &[&[][..], &["select"][..], &["start"][..]]),
    }
    let mut all = Report::default();
    for r in reports {
        all.failures.extend(r.failures);
        all.unnamed.extend(r.unnamed);
        all.notes.extend(r.notes);
        for (p, n) in r.pages {
            *all.pages.entry(p).or_default() += n;
        }
        for (p, f) in r.feedback {
            let e = all.feedback.entry(p).or_default();
            (e.moves, e.ticks, e.sounds) = (e.moves + f.moves, e.ticks + f.ticks, e.sounds + f.sounds);
        }
    }
    for (p, f) in &all.feedback {
        if f.ticks < f.moves || f.sounds < f.moves {
            all.failures.insert(format!("[{}] {p}: of {} moves of the selection, {} asked for the haptic tick and {} for a sound", profile.name, f.moves, f.ticks, f.sounds));
        }
    }
    let mut out = format!("{} {part:?}: {} pages, {starts} starts, {:.0} s\n", profile.name, all.pages.len(), started.elapsed().as_secs_f64());
    for p in all.pages.keys() {
        out += &format!("  page {p}\n");
    }
    for (p, f) in &all.feedback {
        out += &format!("  feedback {p}: {} moves, {} ticks, {} sounds\n", f.moves, f.ticks, f.sounds);
    }
    for n in &all.notes {
        out += &format!("  note {n}\n");
    }
    for n in &all.unnamed {
        out += &format!("  unnamed {n}\n");
    }
    eprintln!("{out}");
    if let Ok(dir) = std::env::var("POCKETUI_NAV_REPORT") {
        let _ = std::fs::create_dir_all(&dir);
        let failures = all.failures.iter().cloned().collect::<Vec<_>>().join("\n");
        let _ = std::fs::write(Path::new(&dir).join(format!("{}-{part:?}.txt", profile.name)), format!("{out}{failures}\n"));
    }
    assert!(all.failures.is_empty(), "{} navigation failures:\n{}", all.failures.len(), all.failures.iter().cloned().collect::<Vec<_>>().join("\n"));
}

/// Handhelds without a Wi-Fi chip (`device::Device::has_wifi`), and what no page may tell a player there.
const NO_WIFI_DEVICES: &[&str] = &["r36s", "rg28xx", "rg35xx-2024"];
const WIFI_ADVICE: &[&str] = &["Check Wi-Fi", "Connect to Wi-Fi", "connect to Wi-Fi", "turn Wi-Fi on", "Turn Wi-Fi on", "over Wi-Fi", "same Wi-Fi", "Needs Wi-Fi", "Waiting for Wi-Fi", "needs Wi-Fi"];

/// The Mini V2 (1240x1080), an RG35XX Plus (640x480, no touch, no fan) and the RG DS Plus (1024x768): the three sizes.
const MINI_V2: Profile = Profile { name: "miniv2-1240x1080", device: "miniv2", text_size: "normal", extra_env: &[] };
const RG35XX_PLUS: Profile = Profile { name: "rg35xx-plus-640x480", device: "rg35xx-plus", text_size: "normal", extra_env: &[] };
const RG_DS_PLUS: Profile = Profile { name: "rgdsplus-1024x768", device: "rgdsplus", text_size: "normal", extra_env: &[] };
const RG_DS_PLUS_LARGE: Profile = Profile { name: "rgdsplus-1024x768-large", device: "rgdsplus", text_size: "large", extra_env: &[] };
/// An SM8550 handheld: the screen only turns off (no sleep), ROCKNIX owns the fan; Settings has rows of its own.
/// The TrimUI Brick on its own card (1024x768), as tests/brick_settings_walk.rs runs it.
#[cfg(feature = "brick")]
const BRICK: Profile = Profile { name: "brick-1024x768", device: "brick", text_size: "normal", extra_env: &[("POCKETUI_BRICK_STANDALONE", "1")] };
/// The same card on a TrimUI Smart Pro (1280x720, sticks; docs/TRIMUI-SMART-PRO.md).
#[cfg(feature = "brick")]
const SMART_PRO: Profile = Profile { name: "smartpro-1280x720", device: "smartpro", text_size: "normal", extra_env: &[("POCKETUI_BRICK_STANDALONE", "1")] };
/// The Anbernic RG CubeXX's square 720x720 panel (an H700 board; the logical canvas is scaled down to it, docs/H700-SCALED-LAYOUT.md).
const RG_CUBEXX: Profile = Profile { name: "rgcubexx-720x720", device: "rgcubexx", text_size: "normal", extra_env: &[] };
/// The Anbernic RG503's 960x544 (an RK3566 handheld; the canvas, 1694x960, is reduced by a fraction to it).
const RG503: Profile = Profile { name: "rg503-960x544", device: "rg503", text_size: "normal", extra_env: &[] };
/// The R36S (ROCKNIX's RK3326 image): 640x480 like the RG35XX Plus, but no Wi-Fi, two sticks and a second card slot, so the
/// Wi-Fi, stick-light and Add games pages differ.
const R36S: Profile = Profile { name: "r36s-640x480", device: "r36s", text_size: "normal", extra_env: &[] };
/// The RG28XX (H700, 640x480 like the RG35XX Plus): no Wi-Fi chip, no sticks.
const RG28XX: Profile = Profile { name: "rg28xx-640x480", device: "rg28xx", text_size: "normal", extra_env: &[] };
const ODIN_2_MINI: Profile = Profile { name: "odin2mini", device: "odin2mini", text_size: "normal", extra_env: &[] };
/// Android's handheld view on the Odin 2 Mini (android/handheld): the rows Android owns are gone (`device::ANDROID_HIDES`),
/// the quick settings have Brightness, Volume and All apps (on the shelf).
const ANDROID_SQUARE_LARGE: Profile = Profile { name: "android-square-720x720-large", device: "rgrotate", text_size: "large", extra_env: &[("POCKETUI_ANDROID_PROFILE", "1")] };
const ANDROID_ODIN: Profile = Profile { name: "android-odin2mini", device: "odin2mini", text_size: "normal", extra_env: &[("POCKETUI_ANDROID_PROFILE", "1")] };

/// A row of two lines that start at the same x is named by its top line, whichever first letter's ink starts a pixel
/// further left: the Mini V2's power menu ("Power off" at 129, its line at 127) was named "Saves the game, then switches
/// off.", the explorer pressed A on it as on any row, and reported that B does not leave "powering off" (14.11.).
#[test]
fn a_row_of_two_lines_is_named_by_its_top_line() {
    let record = format!(
        "@where\tpause:Main / power\n140\t300\t1100\t420\t{ROW}\n140\t300\t1100\t420\t{FOCUS}\n129\t320\t300\t360\tPower off\n127\t372\t700\t400\tSaves the game, then switches off.\n"
    );
    let f = Frame::parse(&record);
    assert_eq!(f.focused().as_deref(), Some("Power off"));
    // A string truly further left still names the row (a value at the left of a wide row is no second line).
    let record = format!("@where\tx\n100\t300\t1100\t420\t{ROW}\n110\t340\t300\t380\tLeft\n400\t310\t600\t340\tTop right\n");
    assert_eq!(Frame::parse(&record).controls()[0].name, "Left");
}

/// A provisional list must not become the reference for a reachability walk,
/// even if the worker has not answered by the next frame.
#[test]
fn provisional_rows_do_not_settle_before_the_worker_replies() {
    let frame = |at: &str, value: &str| Frame::parse(&format!("@where\t{at}\n10\t20\t200\t80\t{value}\n@end\n"));
    for at in ["shelf:Home / quick", "pause:Main / quick", "settings:List System / time"] {
        assert!(frame(at, "…").busy);
        assert!(!frame(at, "50%").busy);
    }
    let regions = format!("@where\tsettings:List System / time:regions\n10\t20\t200\t80\t{ROW}\n");
    assert!(Frame::parse(&regions).busy);
    assert!(!Frame::parse(&format!("{regions}10\t80\t200\t140\t{ROW}\n")).busy);
    for at in ["setup:zone", "settings:Updates"] {
        assert!(frame(at, "Checking…").busy);
        assert!(!frame(at, FOCUS).busy);
    }
    for lang in pocket_ui::i18n::Lang::ALL {
        let label = pocket_ui::i18n::tr_in(lang, "Get all games");
        assert!(frame("settings:Starter", &label).busy);
        assert!(!frame("settings:Starter", "Get all 5 games").busy);
    }
    assert!(!frame("settings:List Games", "…").busy);
}

/// Replaying the old path can now open the same list one row earlier.
/// A subsequent action must still go to the requested row.
#[test]
fn a_shifted_list_is_restored_to_the_requested_control() {
    for profile in [RG35XX_PLUS, ANDROID_ODIN] {
        let card = Card::new(&profile);
        let mut ex = Explorer::new(&card, profile, true, Vec::new());
        let path = ["start".to_string()];
        let first = ex.replay(&path).unwrap();
        let wanted = ex.press(&["down"]).unwrap();
        assert_ne!(first.focused(), wanted.focused());
        ex.press(&["up"]).unwrap();
        let restored = ex.restore(&wanted, &path, "").expect("find the shifted row");
        assert_eq!(restored.at, wanted.at);
        assert_eq!(restored.focused(), wanted.focused());
        assert!(ex.report.failures.is_empty());
    }
}

/// Brazilian Portuguese on the three screens that matter (docs/i18n-glossary.md): the RG35XX Plus's 640x480, the Brick's 1024x768 and
/// the CubeXX's square 720x720, each in Normal and Large text. `LANG` is the system language of a first start, and the card's settings.json says "pt" (`POCKETUI_LANG` would pin it).
const PT_640: Profile = Profile { name: "rg35xx-plus-640x480-pt", device: "rg35xx-plus", text_size: "normal", extra_env: &[("LANG", "pt_BR.UTF-8")] };
const PT_640_LARGE: Profile = Profile { name: "rg35xx-plus-640x480-pt-large", device: "rg35xx-plus", text_size: "large", extra_env: &[("LANG", "pt_BR.UTF-8")] };
const PT_1024: Profile = Profile { name: "rgdsplus-1024x768-pt", device: "rgdsplus", text_size: "normal", extra_env: &[("LANG", "pt_BR.UTF-8")] };
const PT_1024_LARGE: Profile = Profile { name: "rgdsplus-1024x768-pt-large", device: "rgdsplus", text_size: "large", extra_env: &[("LANG", "pt_BR.UTF-8")] };
const PT_CUBEXX: Profile = Profile { name: "rgcubexx-720x720-pt", device: "rgcubexx", text_size: "normal", extra_env: &[("LANG", "pt_BR.UTF-8")] };
const PT_CUBEXX_LARGE: Profile = Profile { name: "rgcubexx-720x720-pt-large", device: "rgcubexx", text_size: "large", extra_env: &[("LANG", "pt_BR.UTF-8")] };

#[test]
#[ignore = "release check: the explorer in Brazilian Portuguese at 640x480"]
fn portuguese_every_page_overlay_and_first_start_step_at_640x480() {
    for profile in [PT_640, PT_640_LARGE] {
        for part in [Part::Settings, Part::Overlays, Part::FirstStart] {
            run(profile, part);
        }
    }
}

#[test]
#[ignore = "release check: the explorer in Brazilian Portuguese at 1024x768"]
fn portuguese_every_page_overlay_and_first_start_step_at_1024x768() {
    for profile in [PT_1024, PT_1024_LARGE] {
        for part in [Part::Settings, Part::Overlays, Part::FirstStart] {
            run(profile, part);
        }
    }
}

#[test]
#[ignore = "release check: the explorer in Brazilian Portuguese on the square 720x720 CubeXX"]
fn portuguese_every_page_overlay_and_first_start_step_on_the_cubexx() {
    for profile in [PT_CUBEXX, PT_CUBEXX_LARGE] {
        for part in [Part::Settings, Part::Overlays, Part::FirstStart] {
            run(profile, part);
        }
    }
}

/// French on the same three screens (docs/i18n-glossary.md "French glossary"), Normal and Large text; `LANG` as for Portuguese.
const FR_640: Profile = Profile { name: "rg35xx-plus-640x480-fr", device: "rg35xx-plus", text_size: "normal", extra_env: &[("LANG", "fr_FR.UTF-8")] };
const FR_640_LARGE: Profile = Profile { name: "rg35xx-plus-640x480-fr-large", device: "rg35xx-plus", text_size: "large", extra_env: &[("LANG", "fr_FR.UTF-8")] };
const FR_1024: Profile = Profile { name: "rgdsplus-1024x768-fr", device: "rgdsplus", text_size: "normal", extra_env: &[("LANG", "fr_FR.UTF-8")] };
const FR_1024_LARGE: Profile = Profile { name: "rgdsplus-1024x768-fr-large", device: "rgdsplus", text_size: "large", extra_env: &[("LANG", "fr_FR.UTF-8")] };
const FR_CUBEXX: Profile = Profile { name: "rgcubexx-720x720-fr", device: "rgcubexx", text_size: "normal", extra_env: &[("LANG", "fr_FR.UTF-8")] };
const FR_CUBEXX_LARGE: Profile = Profile { name: "rgcubexx-720x720-fr-large", device: "rgcubexx", text_size: "large", extra_env: &[("LANG", "fr_FR.UTF-8")] };

/// Full 6-language explorer matrix runs on release checks (`POCKETUI_FULL_MATRIX=1`); nightly walks English + longest
/// Latin (`pt`) across the representative aspect ratios (`640x480`, `1024x768`, `720x720`).
fn full_matrix() -> bool {
    std::env::var_os("POCKETUI_FULL_MATRIX").is_some_and(|v| v == "1")
}

#[test]
#[ignore = "release check: the explorer in French at 640x480"]
fn french_every_page_overlay_and_first_start_step_at_640x480() {
    if !full_matrix() {
        eprintln!("SKIPPED: French explorer runs with POCKETUI_FULL_MATRIX=1 (nightly walks Portuguese across 640x480/1024x768/720x720)");
        return;
    }
    for profile in [FR_640, FR_640_LARGE] {
        for part in [Part::Settings, Part::Overlays, Part::FirstStart] {
            run(profile, part);
        }
    }
}

#[test]
#[ignore = "release check: the explorer in French at 1024x768"]
fn french_every_page_overlay_and_first_start_step_at_1024x768() {
    if !full_matrix() {
        eprintln!("SKIPPED: French explorer runs with POCKETUI_FULL_MATRIX=1 (nightly walks Portuguese across 640x480/1024x768/720x720)");
        return;
    }
    for profile in [FR_1024, FR_1024_LARGE] {
        for part in [Part::Settings, Part::Overlays, Part::FirstStart] {
            run(profile, part);
        }
    }
}

#[test]
#[ignore = "release check: the explorer in French on the square 720x720 CubeXX"]
fn french_every_page_overlay_and_first_start_step_on_the_cubexx() {
    if !full_matrix() {
        eprintln!("SKIPPED: French explorer runs with POCKETUI_FULL_MATRIX=1 (nightly walks Portuguese across 640x480/1024x768/720x720)");
        return;
    }
    for profile in [FR_CUBEXX, FR_CUBEXX_LARGE] {
        for part in [Part::Settings, Part::Overlays, Part::FirstStart] {
            run(profile, part);
        }
    }
}

/// Italian on the same three screens, Normal and Large text (docs/i18n-glossary.md "Italian glossary").
const IT_640: Profile = Profile { name: "rg35xx-plus-640x480-it", device: "rg35xx-plus", text_size: "normal", extra_env: &[("LANG", "it_IT.UTF-8")] };
const IT_640_LARGE: Profile = Profile { name: "rg35xx-plus-640x480-it-large", device: "rg35xx-plus", text_size: "large", extra_env: &[("LANG", "it_IT.UTF-8")] };
const IT_1024: Profile = Profile { name: "rgdsplus-1024x768-it", device: "rgdsplus", text_size: "normal", extra_env: &[("LANG", "it_IT.UTF-8")] };
const IT_1024_LARGE: Profile = Profile { name: "rgdsplus-1024x768-it-large", device: "rgdsplus", text_size: "large", extra_env: &[("LANG", "it_IT.UTF-8")] };
const IT_CUBEXX: Profile = Profile { name: "rgcubexx-720x720-it", device: "rgcubexx", text_size: "normal", extra_env: &[("LANG", "it_IT.UTF-8")] };
const IT_CUBEXX_LARGE: Profile = Profile { name: "rgcubexx-720x720-it-large", device: "rgcubexx", text_size: "large", extra_env: &[("LANG", "it_IT.UTF-8")] };

#[test]
#[ignore = "release check: the explorer in Italian at 640x480"]
fn italian_every_page_overlay_and_first_start_step_at_640x480() {
    if !full_matrix() {
        eprintln!("SKIPPED: Italian explorer runs with POCKETUI_FULL_MATRIX=1 (nightly walks Portuguese across 640x480/1024x768/720x720)");
        return;
    }
    for profile in [IT_640, IT_640_LARGE] {
        for part in [Part::Settings, Part::Overlays, Part::FirstStart] {
            run(profile, part);
        }
    }
}

#[test]
#[ignore = "release check: the explorer in Italian at 1024x768"]
fn italian_every_page_overlay_and_first_start_step_at_1024x768() {
    if !full_matrix() {
        eprintln!("SKIPPED: Italian explorer runs with POCKETUI_FULL_MATRIX=1 (nightly walks Portuguese across 640x480/1024x768/720x720)");
        return;
    }
    for profile in [IT_1024, IT_1024_LARGE] {
        for part in [Part::Settings, Part::Overlays, Part::FirstStart] {
            run(profile, part);
        }
    }
}

#[test]
#[ignore = "release check: the explorer in Italian on the square 720x720 CubeXX"]
fn italian_every_page_overlay_and_first_start_step_on_the_cubexx() {
    if !full_matrix() {
        eprintln!("SKIPPED: Italian explorer runs with POCKETUI_FULL_MATRIX=1 (nightly walks Portuguese across 640x480/1024x768/720x720)");
        return;
    }
    for profile in [IT_CUBEXX, IT_CUBEXX_LARGE] {
        for part in [Part::Settings, Part::Overlays, Part::FirstStart] {
            run(profile, part);
        }
    }
}

// The merge gate: each part once, at a different size (1024x768 is the tightest page, where hints give way first).

#[test]
#[cfg_attr(feature = "brick", ignore = "release check: the ROCKNIX sizes; main's gate runs them, a Brick build runs the Brick's")]
fn every_settings_page_at_1024x768() {
    run(RG_DS_PLUS, Part::Settings);
}

#[test]
#[cfg_attr(feature = "brick", ignore = "release check: the ROCKNIX sizes; main's gate runs them, a Brick build runs the Brick's")]
fn quick_settings_power_menu_pause_menu_and_update_card_at_640x480() {
    run(RG35XX_PLUS, Part::Overlays);
}

#[test]
#[cfg_attr(feature = "brick", ignore = "release check: the ROCKNIX sizes; main's gate runs them, a Brick build runs the Brick's")]
fn the_first_start_step_by_step() {
    run(MINI_V2, Part::FirstStart);
}

/// An empty library (escaped class: views that showed a blank gap or nothing to do with no games): the shelf's empty page,
/// Recent games and every page of Settings, by the pad, each saying something of its own and each left the way its hint bar
/// says.
#[test]
#[cfg_attr(feature = "brick", ignore = "release check: the ROCKNIX sizes; main's gate runs them, a Brick build runs the Brick's")]
fn every_page_of_an_empty_library_by_the_pad() {
    run(MINI_V2, Part::EmptyLibrary);
}

#[test]
#[cfg_attr(feature = "brick", ignore = "release check: the ROCKNIX sizes; main's gate runs them, a Brick build runs the Brick's")]
fn every_settings_page_in_android_s_handheld_view() {
    run(ANDROID_ODIN, Part::Settings);
}

// The release check (scripts/release-check.sh): the other sizes and Large text.

#[test]
#[ignore = "release check: the explorer at the other sizes"]
fn every_settings_page_on_the_mini_v2() {
    run(MINI_V2, Part::Settings);
}

#[test]
#[ignore = "release check: the explorer at the other sizes"]
fn every_settings_page_at_640x480() {
    run(RG35XX_PLUS, Part::Settings);
}

#[test]
#[ignore = "release check: the explorer on an SM8550 handheld"]
fn every_settings_page_on_the_odin_2_mini() {
    run(ODIN_2_MINI, Part::Settings);
}

#[test]
#[ignore = "release check: the explorer in Android's handheld view"]
fn quick_settings_power_menu_pause_menu_and_update_card_in_android_s_handheld_view() {
    run(ANDROID_ODIN, Part::Overlays);
}

#[test]
#[ignore = "release check: the explorer in Android's handheld view"]
fn the_first_start_step_by_step_in_android_s_handheld_view() {
    run(ANDROID_ODIN, Part::FirstStart);
}

#[test]
#[ignore = "release check: the explorer in Large text"]
fn every_settings_page_at_1024x768_in_large_text() {
    run(RG_DS_PLUS_LARGE, Part::Settings);
}

#[test]
#[ignore = "release check: the explorer at the other sizes"]
fn quick_settings_power_menu_pause_menu_and_update_card_on_the_mini_v2() {
    run(MINI_V2, Part::Overlays);
}

#[test]
#[ignore = "release check: the explorer at the other sizes"]
fn the_first_start_step_by_step_at_640x480() {
    run(RG35XX_PLUS, Part::FirstStart);
}

#[test]
#[ignore = "release check: the explorer on the square 720x720 CubeXX"]
fn every_settings_page_on_the_cubexx() {
    run(RG_CUBEXX, Part::Settings);
}

#[test]
#[ignore = "release check: the explorer on the square 720x720 CubeXX"]
fn quick_settings_power_menu_pause_menu_and_update_card_on_the_cubexx() {
    run(RG_CUBEXX, Part::Overlays);
}

#[test]
#[ignore = "release check: the explorer on the square 720x720 CubeXX"]
fn the_first_start_step_by_step_on_the_cubexx() {
    run(RG_CUBEXX, Part::FirstStart);
}

#[test]
#[ignore = "release check: the explorer on the RG503's 960x544"]
fn every_settings_page_on_the_rg503() {
    run(RG503, Part::Settings);
}

#[test]
#[ignore = "release check: the explorer on the RG503's 960x544"]
fn quick_settings_power_menu_pause_menu_and_update_card_on_the_rg503() {
    run(RG503, Part::Overlays);
}

#[test]
#[ignore = "release check: the explorer on the RG503's 960x544"]
fn the_first_start_step_by_step_on_the_rg503() {
    run(RG503, Part::FirstStart);
}

#[test]
#[ignore = "release check: the explorer on the R36S (640x480, no Wi-Fi)"]
fn every_settings_page_on_the_r36s() {
    run(R36S, Part::Settings);
}

#[test]
#[ignore = "release check: the explorer on the R36S (640x480, no Wi-Fi)"]
fn quick_settings_power_menu_pause_menu_and_update_card_on_the_r36s() {
    run(R36S, Part::Overlays);
}

#[test]
#[ignore = "release check: the explorer on the R36S (640x480, no Wi-Fi)"]
fn the_first_start_step_by_step_on_the_r36s() {
    run(R36S, Part::FirstStart);
}

#[test]
#[ignore = "release check: the explorer on the RG28XX (640x480, no Wi-Fi)"]
fn every_settings_page_on_the_rg28xx() {
    run(RG28XX, Part::Settings);
}

// A Brick build's gate: the three parts on the Brick, where Settings › Look › Layout's unreachable rows were found.

#[cfg(feature = "brick")]
#[test]
fn every_settings_page_on_the_brick() {
    run(BRICK, Part::Settings);
}

#[cfg(feature = "brick")]
#[test]
fn quick_settings_power_menu_pause_menu_and_update_card_on_the_brick() {
    run(BRICK, Part::Overlays);
}

#[cfg(feature = "brick")]
#[test]
fn the_first_start_step_by_step_on_the_brick() {
    run(BRICK, Part::FirstStart);
}

// The Smart Pro beta (a Brick build's gate runs these too: `scripts/gate.sh`, filter `on_the_smart_pro`): its Settings without the
// Brick's lights page, the overlays and the first start at 1280x720.

#[cfg(feature = "brick")]
#[test]
fn every_settings_page_on_the_smart_pro() {
    run(SMART_PRO, Part::Settings);
}

#[cfg(feature = "brick")]
#[test]
fn quick_settings_power_menu_pause_menu_and_update_card_on_the_smart_pro() {
    run(SMART_PRO, Part::Overlays);
}

#[cfg(feature = "brick")]
#[test]
fn the_first_start_step_by_step_on_the_smart_pro() {
    run(SMART_PRO, Part::FirstStart);
}

// Device regressions run in the merge gate too: the broad walk at one size cannot cover a short grid,
// a fan owned by the OS, and a saved-network sheet reached during the first start.
fn rc03_profiles() -> [Profile; 3] {
    [RG35XX_PLUS, MINI_V2, ODIN_2_MINI]
}

fn select_named(ui: &mut Ui, name: &str) -> Frame {
    let mut f = ui.settled(&[]).unwrap();
    for _ in 0..MAX_WALK {
        if f.focused().as_deref() == Some(name) { return f; }
        f = ui.settled(&["down"]).unwrap();
    }
    panic!("cannot focus {name:?} on {}:\n{}", f.at, f.text());
}

/// Settings' category `name` (English, as `@where` names it), from anywhere in Settings' lists: R1 until the symbols at
/// the top have it selected. START shows the first category's rows; there is no page of categories (SETTINGS-IA package 2).
fn open_category(ui: &mut Ui, name: &str) -> Frame {
    let want = format!("settings:List {name}");
    let mut f = ui.settled(&[]).unwrap();
    for _ in 0..8 {
        if f.at == want {
            return f;
        }
        f = ui.settled(&["r1"]).unwrap();
    }
    panic!("R1 never reached {want}: {}", f.at);
}

fn open_named(ui: &mut Ui, name: &str) -> Frame {
    select_named(ui, name);
    ui.settled(&["a"]).unwrap()
}

/// Connections holds Wi-Fi, Bluetooth and the network services, START lands on Look, and overlays/hardware tools
/// live under System › Advanced: reachable with the built-in pad, A opens each page, B returns to its list keeping the
/// row, and B from Advanced returns to System on Advanced.
fn connections_network_tools(profile: Profile) {
    let card = Card::new(&profile);
    let mut ui = Ui::start(&card, &profile, true, 1, &[]);
    // START opens Look's rows at once, on Layout (0.9: every platform opens on Look).
    let look = ui.settled(&["start"]).unwrap();
    assert_eq!(look.at, "settings:List Look", "{}: START lands on Look's rows", profile.name);
    assert_eq!(look.focused().as_deref(), Some("Layout"));
    assert!(look.names_hint("l1") && look.names_hint("r1"), "{}: L1 and R1 at the top: {:?}", profile.name, look.hints);
    // Connections holds Wi-Fi, Bluetooth and the network services.
    let connections = open_category(&mut ui, "Connections");
    let conn_names = walk_rows(&mut ui, &connections);
    let expected_conn: &[&str] = if profile.device == "brick" {
        &["Wi-Fi", "Bluetooth", "Web companion", "Remote access (SSH)", "Tailscale", "Syncthing"]
    } else {
        &["Wi-Fi", "Bluetooth", "Web companion", "Remote access (SSH)", "Tailscale", "Syncthing", "PC streaming"]
    };
    assert_eq!(conn_names, expected_conn, "{}: Connections holds wireless & network services", profile.name);
    let openable: &[&str] = if profile.device == "brick" { &["Remote access (SSH)", "Tailscale", "Syncthing"] } else { &["Remote access (SSH)", "Tailscale", "Syncthing", "PC streaming"] };
    for name in openable.iter().copied() {
        let selected = select_named(&mut ui, name);
        let page = ui.settled(&["a"]).unwrap();
        assert_ne!(page.at, selected.at, "A opens {name}");
        let back = ui.settled(&["b"]).unwrap();
        assert_eq!(back.at, connections.at, "B returns to Connections");
        assert_eq!(back.focused().as_deref(), Some(name), "B keeps the row");
    }
    // Overlays and hardware tools stay under System › Advanced (no network services left behind).
    let system = open_category(&mut ui, "System");
    let adv = open_named(&mut ui, "Advanced");
    assert_eq!(adv.at, "settings:Advanced", "{}: A opens System › Advanced", profile.name);
    let adv_names = walk_rows(&mut ui, &adv);
    for moved in ["Web companion", "Remote access (SSH)", "Tailscale", "Syncthing", "PC streaming"] {
        assert!(!adv_names.iter().any(|r| r == moved), "{}: {moved} moved out of Advanced: {adv_names:?}", profile.name);
    }
    assert!(adv_names.iter().any(|r| r == "Screen colour"), "{}: Advanced keeps Screen colour: {adv_names:?}", profile.name);
    let back_sys = ui.settled(&["b"]).unwrap();
    assert_eq!(back_sys.at, system.at, "{}: B from Advanced returns to System", profile.name);
    assert_eq!(back_sys.focused().as_deref(), Some("Advanced"), "{}: B keeps the Advanced row", profile.name);
    let shelf = ui.settled(&["b"]).unwrap();
    assert!(leaves(&shelf.at), "{}: B in the list goes back to the shelf at once: {}", profile.name, shelf.at);
}

#[test]
fn connections_network_tools_on_rocknix() {
    connections_network_tools(RG35XX_PLUS);
}

#[cfg(feature = "brick")]
#[test]
fn connections_network_tools_on_brick() {
    connections_network_tools(BRICK);
}

/// Settings › Connections › Web companion, off and on (0.5: it listens on the Wi-Fi too): every row is reached with
/// Down, the page says where it works (the Wi-Fi first), and B comes back to its row in Connections. On, the server
/// runs for real; the Wi-Fi is a name no machine has, so it waits for one (or, where a tailnet exists and port 80 is not
/// allowed, says why it is not listening). A is never pressed on the page's rows: the switch would change the card.
fn web_companion_page(profile: Profile) {
    let card = Card::new(&profile);
    for (run, on) in [(1, false), (2, true)] {
        if on {
            let data = card.path().join(format!("run-{run}/data"));
            std::fs::create_dir_all(&data).unwrap();
            std::fs::write(data.join("web.json"), r#"{"enabled":true,"trust_tailnet":true}"#).unwrap();
        }
        let mut ui = Ui::start(&card, &profile, true, run, &[("POCKETUI_WIFI_IFACE", "pocketnav0")]);
        ui.settled(&["start"]).unwrap();
        let conn = open_category(&mut ui, "Connections");
        assert_eq!(conn.at, "settings:List Connections", "{}", profile.name);
        let page = open_named(&mut ui, "Web companion");
        assert_ne!(page.at, conn.at, "{}: A opens the Web companion", profile.name);
        let text = page.text();
        if on {
            assert!(text.contains("Waiting for Wi-Fi") || text.contains("Not listening"), "{}: on, without a network: {text}", profile.name);
        } else {
            assert!(text.replace('\n', " ").contains("your Wi-Fi") && !text.contains("Needs Tailscale"), "{}: the Off page names the Wi-Fi: {text}", profile.name);
        }
        let mut seen = vec![page.focused().unwrap_or_default()];
        let mut f = page;
        for _ in 0..6 {
            f = ui.settled(&["down"]).unwrap();
            let name = f.focused().unwrap_or_default();
            if seen.contains(&name) {
                break;
            }
            seen.push(name);
        }
        for row in ["Web companion", "Pair a browser", "Paired browsers", "Your Tailscale devices"] {
            assert!(seen.iter().any(|s| s == row), "{} (on: {on}): Down never reached {row:?}: {seen:?}", profile.name);
        }
        assert!(f.names_hint("b"), "{}: the bar names B: {:?}", profile.name, f.hints);
        let back = ui.settled(&["b"]).unwrap();
        assert_eq!(back.at, conn.at, "{}: B returns to Connections", profile.name);
        assert_eq!(back.focused().as_deref(), Some("Web companion"), "{}: B keeps the row", profile.name);
    }
}

#[test]
fn web_companion_page_on_rocknix() {
    web_companion_page(RG35XX_PLUS);
}

#[cfg(feature = "brick")]
#[test]
fn web_companion_page_on_brick() {
    web_companion_page(BRICK);
}

/// A hand test of 0.5 (15.11.): L1/R1 must not be the only way between Settings' categories. The tab pattern of
/// console settings, with the D-pad alone: Up on the first row puts the focus on the symbols at the top (a focus mark there,
/// no row selected, the hint bar naming Left/Right); Left/Right reach every category this device has and come round, the
/// rows under them changing live; Down goes into the chosen category's first row; B leaves Settings from up there too.
fn settings_tabs_with_the_dpad(profile: Profile) {
    let card = Card::new(&profile);
    let mut ui = Ui::start(&card, &profile, true, 1, &[]);
    let start = ui.settled(&["start"]).unwrap();
    assert!(start.at.starts_with("settings:List "), "{}: START shows a category's rows: {}", profile.name, start.at);
    let first = start.at.trim_start_matches("settings:List ").to_string();
    let first_row = start.focused().expect("a row is selected");
    let bar = ui.settled(&["up"]).unwrap();
    assert_eq!(bar.at, format!("settings:Tabs {first}"), "{}: Up on the first row goes to the categories", profile.name);
    assert!(!bar.focus.is_empty(), "{}: the focus is shown up there:\n{}", profile.name, bar.text());
    assert_ne!(bar.focused().as_deref(), Some(first_row.as_str()), "{}: no row stays selected", profile.name);
    assert!(bar.names_hint("left") && bar.names_hint("right"), "{}: the hint bar names Left/Right: {:?}", profile.name, bar.hints);
    assert!(bar.names_hint("b"), "{}: and B: {:?}", profile.name, bar.hints);
    assert_eq!(ui.settled(&["up"]).unwrap().at, bar.at, "{}: Up up there stays", profile.name);
    // Right all the way round: each category once, the rows under the symbols those of the category named.
    let mut seen = vec![first.clone()];
    let mut f = bar.clone();
    for _ in 0..10 {
        f = ui.settled(&["right"]).unwrap();
        let name = f.at.strip_prefix("settings:Tabs ").unwrap_or_else(|| panic!("{}: Right left the categories: {}", profile.name, f.at)).to_string();
        if name == first {
            break;
        }
        assert!(!seen.contains(&name), "{}: {name} twice before coming round: {seen:?}", profile.name);
        seen.push(name);
    }
    assert_eq!(f.at, bar.at, "{}: Right comes round to the first", profile.name);
    // Every platform shows all 8 (Android's Connections holds Web companion alone).
    assert_eq!(seen.len(), 8, "{}: every category: {seen:?}", profile.name);
    // Left goes the other way: the last one, and Down into its rows on the first.
    let last = ui.settled(&["left"]).unwrap();
    assert_eq!(last.at, format!("settings:Tabs {}", seen.last().unwrap()), "{}: Left from the first: the last", profile.name);
    let rows = ui.settled(&["down"]).unwrap();
    assert_eq!(rows.at, format!("settings:List {}", seen.last().unwrap()), "{}: Down goes into the category chosen", profile.name);
    assert!(rows.focused().is_some(), "{}: on a row: {}", profile.name, rows.text());
    // L1/R1 still work from the rows; B from the categories leaves Settings.
    assert_eq!(ui.settled(&["r1"]).unwrap().at, start.at, "{}: R1 still goes on", profile.name);
    ui.settled(&["up"]).unwrap();
    assert!(leaves(&ui.settled(&["b"]).unwrap().at), "{}: B on the categories leaves Settings", profile.name);
}

#[test]
fn settings_tabs_with_the_dpad_at_640x480() {
    settings_tabs_with_the_dpad(RG35XX_PLUS);
}

#[test]
fn settings_tabs_with_the_dpad_at_1024x768_in_large_text() {
    settings_tabs_with_the_dpad(RG_DS_PLUS_LARGE);
}

#[test]
fn settings_tabs_with_the_dpad_in_android_s_handheld_view() {
    settings_tabs_with_the_dpad(ANDROID_ODIN);
}

#[cfg(feature = "brick")]
#[test]
fn settings_tabs_with_the_dpad_on_the_brick() {
    settings_tabs_with_the_dpad(BRICK);
}

#[cfg(feature = "brick")]
#[test]
fn settings_tabs_with_the_dpad_on_the_smart_pro() {
    settings_tabs_with_the_dpad(SMART_PRO);
}

/// The rows of the Settings list `f` is on, from its selected row with Down until the first comes round again (also the
/// ones under the fold): each once, Down never leaving the list. Ends on the row it started on.
fn walk_rows(ui: &mut Ui, f: &Frame) -> Vec<String> {
    let first = f.focused().unwrap_or_else(|| panic!("{} opens on a row:\n{}", f.at, f.text()));
    let mut rows = vec![first.clone()];
    for _ in 0..MAX_WALK {
        let g = ui.settled(&["down"]).unwrap();
        assert_eq!(g.at, f.at, "Down stays in the list");
        let row = g.focused().unwrap_or_else(|| panic!("a row selected on {}:\n{}", g.at, g.text()));
        if row == first {
            return rows;
        }
        assert!(!rows.contains(&row), "{}: {row} twice before coming round: {rows:?}", f.at);
        rows.push(row);
    }
    panic!("Down never came round on {}: {rows:?}", f.at);
}

/// Settings categories in their order with R1 from START, back with L1, and every row of each
/// one reached with Down (round to the first), on the built-in pad. Android's Connections holds Web companion alone.
fn every_category_by_r1_l1_and_every_row_by_the_dpad(profile: Profile) {
    let android = profile.extra_env.iter().any(|(k, _)| *k == "POCKETUI_ANDROID_PROFILE");
    let all = ["Connections", "Look", "Screen & sound", "Controls", "Playing", "Games", "System", "Help & tools"];
    // START opens on Look on every platform: R1 goes round from Look, with Connections last.
    let want: Vec<&str> = all[1..].iter().chain(&all[..1]).copied().collect();
    let card = Card::new(&profile);
    let mut ui = Ui::start(&card, &profile, true, 1, &[]);
    let mut f = ui.settled(&["start"]).unwrap();
    let mut seen = Vec::new();
    for _ in 0..want.len() {
        let name = f.at.strip_prefix("settings:List ").unwrap_or_else(|| panic!("{}: R1 left the lists: {}", profile.name, f.at)).to_string();
        // Every row with Down, the first again after the last: none is skipped or a dead end.
        let rows = walk_rows(&mut ui, &f);
        if android && name == "Connections" {
            assert_eq!(rows, ["Web companion"], "{}: Android's Connections", profile.name);
        } else {
            assert!(rows.len() >= 2, "{}: {name} has rows: {rows:?}", profile.name);
        }
        match name.as_str() {
            "Screen & sound" => assert_eq!(rows[..2], ["Brightness", "Volume"], "{}: the levels first", profile.name),
            // Android hides Controller setup, Test buttons and Haptics (only Buttons and Game rumble in Controls).
            "Controls" if android => assert_eq!(rows, ["Buttons", "Game rumble"], "{}", profile.name),
            "Controls" => {
                assert_eq!(rows[..2], ["Buttons", "Controller setup"], "{}", profile.name);
                assert!(rows.iter().any(|r| r == "Haptics"), "{}: {rows:?}", profile.name);
            }
            "Look" => assert!(rows.iter().any(|r| r == "Game start animation"), "{}: {rows:?}", profile.name),
            _ => {}
        }
        seen.push(name);
        f = ui.settled(&["r1"]).unwrap();
    }
    assert_eq!(seen, want, "{}: R1 visits every category once, in order", profile.name);
    assert_eq!(f.at, format!("settings:List {}", want[0]), "{}: and comes round", profile.name);
    let mut back = Vec::new();
    for _ in 0..want.len() {
        f = ui.settled(&["l1"]).unwrap();
        back.push(f.at.trim_start_matches("settings:List ").to_string());
    }
    // From the first: the last, the one before … and the first again.
    let rev: Vec<String> = want.iter().rev().map(|s| s.to_string()).collect();
    assert_eq!(back.last().map(String::as_str), Some(want[0]), "{}: L1 comes round: {back:?}", profile.name);
    assert_eq!(back, rev, "{}: L1 goes back the same way", profile.name);
}

#[test]
fn every_category_and_row_by_the_pad_at_640x480() {
    every_category_by_r1_l1_and_every_row_by_the_dpad(RG35XX_PLUS);
}

#[test]
fn every_category_and_row_by_the_pad_at_1024x768() {
    every_category_by_r1_l1_and_every_row_by_the_dpad(RG_DS_PLUS);
}

#[test]
fn every_category_and_row_by_the_pad_in_android_s_handheld_view() {
    every_category_by_r1_l1_and_every_row_by_the_dpad(ANDROID_ODIN);
}

/// 17.11.2026 (Retroid Pocket Mini V2): Android's handheld view had no way to look for an update by hand; the notice was
/// the only way, and it did not come. Settings › System › Updates is there now, in every language, by the pad: its row in
/// System, the offer with a newer version (`POCKETUI_UPDATE_HINT` stands in for Android's list), every row with Down and
/// round again, A on the offer asks first and says that pocket-ui closes, B back to the page and to the Updates row.
#[test]
fn the_updates_page_in_android_s_handheld_view_by_the_pad_in_every_language() {
    let languages = [
        ("en", "Updates", "Install pocket-ui 99.0.0", "Install now", "Reopen"),
        ("de", "Updates", "pocket-ui 99.0.0 installieren", "Jetzt installieren", "Öffne"),
        ("es", "Actualizaciones", "Instalar pocket-ui 99.0.0", "Instalar ahora", "Ábrelo"),
        ("fr", "Mises à jour", "Installer pocket-ui 99.0.0", "Installer maintenant", "Rouvre-le"),
        ("it", "Aggiornamenti", "Installa pocket-ui 99.0.0", "Installa ora", "Riaprilo"),
        ("pt", "Atualizações", "Instalar pocket-ui 99.0.0", "Instalar agora", "Abra"),
    ];
    for (lang, row, install, now, closes) in languages {
        let card = Card::new(&ANDROID_ODIN);
        let mut ui = Ui::start(&card, &ANDROID_ODIN, true, 1, &[("POCKETUI_LANG", lang), ("POCKETUI_UPDATE_HINT", "99.0.0")]);
        // The notice of the newer version is on the shelf: B closes it (its A installs at once on Android).
        let shelf = ui.settled(&[]).unwrap();
        if shelf.at.ends_with(" / notice") {
            ui.settled(&["b"]).unwrap();
        }
        ui.settled(&["start"]).unwrap();
        open_category(&mut ui, "System");
        let system = select_named(&mut ui, row);
        let page = ui.settled(&["a"]).unwrap();
        assert_eq!(page.at, "settings:Updates", "{lang}: A on {row} opens the page");
        assert_eq!(page.focused().as_deref(), Some(install), "{lang}: the offer first:\n{}", page.text());
        let rows = walk_rows(&mut ui, &page);
        assert_eq!(rows.len(), 5, "{lang}: the offer, Check again, Update channel and both switches, no card row on Android: {rows:?}");
        let ask = ui.settled(&["a"]).unwrap();
        assert_eq!(ask.focused().as_deref(), Some(now), "{lang}: A asks first:\n{}", ask.text());
        assert!(ask.text().contains(closes), "{lang}: the question says pocket-ui closes and how to come back:\n{}", ask.text());
        assert!(ask.names_hint("b"), "{lang}: B is hinted on the question: {:?}", ask.hints);
        let back = ui.settled(&["b"]).unwrap();
        assert_eq!((back.at.as_str(), back.focused().as_deref()), ("settings:Updates", Some(install)), "{lang}: B on the question is Later");
        let list = ui.settled(&["b"]).unwrap();
        assert_eq!(list.at, system.at, "{lang}: B leaves the page for System");
        assert!(list.same_row(&system), "{lang}: on the Updates row again");
    }
}

#[cfg(feature = "brick")]
#[test]
fn every_category_and_row_by_the_pad_at_1280x720() {
    every_category_by_r1_l1_and_every_row_by_the_dpad(SMART_PRO);
}

// ---- touch in Android's handheld view ----------------------------------------------------------------------------------

/// A finger in the middle of `r`, then the settled frame.
fn tap(ui: &mut Ui, f: &Frame, r: &Rect) -> Frame {
    let (x, y) = centre(r);
    ui.last_settled = None;
    ui.send(&format!("tap {:.4} {:.4}", x as f32 / f.screen.0 as f32, y as f32 / f.screen.1 as f32)).unwrap();
    ui.settled(&[]).unwrap()
}

/// A finger on the row named `name`, wherever the selection is.
fn tap_row(ui: &mut Ui, f: &Frame, name: &str) -> Frame {
    let row = f.controls().into_iter().find(|c| c.name.starts_with(name)).unwrap_or_else(|| panic!("no row {name:?} on {}:\n{}", f.at, f.text()));
    tap(ui, f, &row.rect)
}

/// A finger on the hint key `key` of the bar.
fn tap_hint(ui: &mut Ui, f: &Frame, key: &str) -> Frame {
    let i = f.hints.iter().position(|(k, _)| k == key).unwrap_or_else(|| panic!("no hint {key} on {}: {:?}", f.at, f.hints));
    tap(ui, f, &f.hint_rects[i])
}

/// What the row named `name` says beside its name.
fn row_value(f: &Frame, name: &str) -> String {
    let row = f.controls().into_iter().find(|c| c.name.starts_with(name)).unwrap_or_else(|| panic!("no row {name:?} on {}:\n{}", f.at, f.text()));
    f.strings.iter().filter(|(r, s)| inside(centre(r), &row.rect) && *s != row.name).map(|(_, s)| s.clone()).collect::<Vec<_>>().join(" ")
}

/// Settings opened on a page by the pad: the category, then the row.
fn open_settings(ui: &mut Ui, category: &str, row: &str) -> Frame {
    if ui.settled(&[]).unwrap().at.ends_with(" / notice") {
        ui.settled(&["b"]).unwrap();
    }
    ui.settled(&["start"]).unwrap();
    open_category(ui, category);
    open_named(ui, row)
}

/// A handheld without its pad has only the screen: Updates answered no tap on a row, so the update channel took a borrowed
/// controller to change. Every row by the finger alone: the first tap selects it and shows what it is about, the second does
/// it, as on every list; both switches and the channel go there and back, and the question before an install can be left.
#[test]
fn every_row_of_updates_works_by_touch() {
    let card = Card::new(&ANDROID_ODIN);
    let mut ui = Ui::start(&card, &ANDROID_ODIN, true, 1, &[("POCKETUI_UPDATE_HINT", "99.0.0")]);
    let mut f = open_settings(&mut ui, "System", "Updates");
    assert_eq!(f.at, "settings:Updates");
    assert_eq!(f.touch_gaps(), Vec::<String>::new());
    // The offer is selected when the page opens: one tap asks.
    assert_eq!(f.focused().as_deref(), Some("Install pocket-ui 99.0.0"));
    let ask = tap_row(&mut ui, &f, "Install pocket-ui 99.0.0");
    assert_eq!(ask.focused().as_deref(), Some("Install now"), "{}", ask.text());
    assert_eq!(ask.touch_gaps(), Vec::<String>::new());
    let later = tap_row(&mut ui, &ask, "Later");
    assert_eq!(later.focused().as_deref(), Some("Later"));
    let back = tap_row(&mut ui, &later, "Later");
    assert!(back.controls().iter().any(|c| c.name.starts_with("Install pocket-ui")), "Later leaves the question:\n{}", back.text());
    f = back;
    for (row, values) in [("Check for updates automatically", ["On", "Off"]), ("Send anonymous", ["On", "Off"]), ("Update channel", ["Stable", "Beta"])] {
        assert_eq!(row_value(&f, row), values[0], "{row} at first");
        f = tap_row(&mut ui, &f, row);
        assert!(f.focused().is_some_and(|n| n.starts_with(row)), "{row}: the first tap selects, not {:?}", f.focused());
        assert_eq!(row_value(&f, row), values[0], "{row}: and changes nothing");
        for want in [values[1], values[0]] {
            f = tap_row(&mut ui, &f, row);
            assert_eq!(f.at, "settings:Updates");
            assert_eq!(row_value(&f, row), want, "{row}: a tap on the selected row changes it");
        }
    }
    let checked = tap_row(&mut ui, &f, "Check again");
    let checked = tap_row(&mut ui, &checked, "Check again");
    assert_eq!(checked.at, "settings:Updates");
    assert_eq!(tap_hint(&mut ui, &checked, "B").at, "settings:List System", "the hint keys are buttons");
}

/// The card a player had in, All files access given, and Artwork storage said "No microSD card found": Android refuses the
/// listing of /storage on many devices, and mounts some cards under a label. Such a card, reported by Android, is offered; a
/// finger on the row goes there and back, and the Move key puts the artwork on it.
#[test]
fn artwork_storage_finds_a_card_only_android_names_and_moves_there_by_touch() {
    let card = Card::new(&ANDROID_ODIN);
    let sd = card.path().join("volumes/SDCARD1");
    std::fs::create_dir_all(&sd).unwrap();
    let art = card.path().join("run-1/data/covers/gba/A.png");
    std::fs::create_dir_all(art.parent().unwrap()).unwrap();
    std::fs::write(&art, vec![7u8; 4096]).unwrap();
    // /storage itself can't be listed.
    let closed = card.path().join("no-listing");
    let env = [("POCKETUI_ANDROID_STORAGE", closed.to_str().unwrap()), ("POCKETUI_ANDROID_VOLUMES", sd.to_str().unwrap())];
    let mut ui = Ui::start(&card, &ANDROID_ODIN, true, 1, &env);
    let mut f = open_settings(&mut ui, "System", "Artwork storage");
    assert_eq!(f.at, "settings:Artwork storage");
    assert!(!f.text().contains("No microSD card found"), "{}", f.text());
    let row = "Keep artwork on";
    for want in ["microSD card", "Internal storage", "microSD card"] {
        assert_eq!(f.touch_gaps(), Vec::<String>::new());
        f = tap_row(&mut ui, &f, row);
        assert!(row_value(&f, row).contains(want), "a tap on the row goes to {want}: {}", row_value(&f, row));
        assert!(art.exists(), "stepping the row moves nothing");
    }
    tap_hint(&mut ui, &f, "A");
    let moved = sd.join("pocket-ui-media/covers/gba/A.png");
    ui.wait(|| moved.exists() && !art.exists(), "the artwork on the card").unwrap();
    assert_eq!(std::fs::read(&moved).unwrap(), vec![7u8; 4096]);

    // Without a card the page says so, and nothing pretends to be a choice.
    let mut ui = Ui::start(&card, &ANDROID_ODIN, true, 2, &env[..1]);
    let f = open_settings(&mut ui, "System", "Artwork storage");
    assert!(f.text().contains("No microSD card found"), "{}", f.text());
}

/// An on-screen keyboard by the finger alone: every key types where it is touched, and the keys of the bar are buttons. The
/// sign-in to RetroAchievements and the address of a RomM server took no touch at all, not even to go back.
#[test]
fn the_on_screen_keyboards_type_by_touch() {
    let card = Card::new(&ANDROID_ODIN);
    // The sign-in asks for a network first: a made-up one.
    executable(&card.path().join("bin/ip"), "#!/bin/sh\necho '1: lo    inet 192.0.2.5/24 scope global lo'\n");
    let net = card.path().join("net");
    std::fs::create_dir_all(net.join("lo")).unwrap();
    let online = [("POCKETUI_NET_CLASS", net.to_str().unwrap()), ("POCKETUI_WIFI_IFACE", "lo")];
    for (run, (category, page, row, typed)) in [("Playing", "RetroAchievements", "Sign in", "Hi2"), ("Games", "RomM", "Server", "Hi2")].into_iter().enumerate() {
        let mut ui = Ui::start(&card, &ANDROID_ODIN, true, run + 1, &online);
        let list = open_settings(&mut ui, category, page);
        let mut f = tap_row(&mut ui, &list, row);
        if f.keys.is_empty() {
            f = tap_row(&mut ui, &f, row);
        }
        assert_eq!(f.keys.len(), 45, "{page}: every key can be touched:\n{}", f.text());
        assert_eq!(f.touch_gaps(), Vec::<String>::new(), "{page}");
        let key = |f: &Frame, at: &str| f.keys.iter().find(|(_, k)| k == at).unwrap().0;
        // Shift, "h", "i", "2".
        for at in ["4-0", "2-5", "1-7", "0-1"] {
            let r = key(&f, at);
            f = tap(&mut ui, &f, &r);
        }
        assert!(f.strings.iter().any(|(_, s)| s == typed), "{page}: “{typed}” is in the field:\n{}", f.text());
        for _ in 0..typed.len() + 1 {
            f = tap_hint(&mut ui, &f, "B");
        }
        assert!(f.keys.is_empty(), "{page}: B on an empty field goes back:\n{}", f.text());
    }

    // All apps has the search's keyboard, with a last row of its own: Space, Delete, Done.
    let mut ui = Ui::start(&card, &ANDROID_ODIN, true, 3, &[(pocket_ui::android_games::APPS_ENV, ANDROID_APPS)]);
    open_settings(&mut ui, "Games", "Ports & apps");
    let apps = ui.settled(&["x"]).unwrap();
    assert_eq!(apps.at, "settings:All apps");
    let mut f = ui.settled(&["x"]).unwrap();
    assert_eq!(f.touch_gaps(), Vec::<String>::new(), "All apps' search");
    for at in ["1-4", "1-8", "1-8", "4-1", "4-2"] {
        let r = f.keys.iter().find(|(_, k)| k == at).unwrap_or_else(|| panic!("no key {at}: {:?}\n{}", f.keys, f.text())).0;
        f = tap(&mut ui, &f, &r);
    }
    assert!(f.keys.is_empty(), "Done closes the keyboard:\n{}", f.text());
    assert!(f.text().contains("Tower Quest") && !f.text().contains("Pixel Racer"), "the apps with “to”:\n{}", f.text());
}

fn swipe(ui: &mut Ui, f: &Frame, rows: i32) -> Frame {
    assert!(f.pitch.1 > 0 && f.pitch.0 == 0, "{}: vertical list {:?}", f.at, f.pitch);
    let command = if rows == 0 {
        "swipe 0.8 0.5 0.2 0.5".to_string()
    } else {
        let dy = rows as f32 * f.pitch.1 as f32 * 1.1 / f.screen.1 as f32;
        format!("swipe 0.5 0.5 0.5 {}", 0.5 - dy)
    };
    ui.settled(&[&command]).unwrap()
}

fn tap_label(ui: &mut Ui, f: &Frame, name: &str) -> Frame {
    let (r, _) = f.strings.iter().find(|(_, s)| s == name).unwrap_or_else(|| panic!("missing {name}: {}", f.text()));
    tap(ui, f, r)
}

/// Visit each row by touch, including rows first revealed by scrolling. A tap
/// away from the selection must move the painted highlight and leave the page open.
fn touch_rows(ui: &mut Ui, mut f: Frame) -> Frame {
    let (at, count) = f.list.expect("a list");
    assert!(count > 1, "{}", f.text());
    assert_eq!(swipe(ui, &f, 0).list, f.list, "sideways on {}", f.at);
    let step = if at == 0 { 1 } else { -1 };
    let scrolled = swipe(ui, &f, step);
    assert_eq!(scrolled.list, Some(((at as i32 + step) as usize, count)), "swipe on {}", f.at);
    f = swipe(ui, &scrolled, -step);
    for i in (0..count).cycle().skip(at + 1).take(count) {
        while !f.hits.iter().any(|(_, k)| *k == i) {
            let from = f.list.unwrap().0;
            let direction = (i as i32 - from as i32).signum();
            assert_ne!(direction, 0, "{}: missing row {i}", f.at);
            f = swipe(ui, &f, direction);
            assert_eq!(f.list, Some(((from as i32 + direction) as usize, count)), "swipe to row {i} on {}", f.at);
        }
        let r = f.hits.iter().find(|(_, k)| *k == i).unwrap().0;
        if f.list.unwrap().0 != i {
            let next = tap(ui, &f, &r);
            assert_eq!(next.at, f.at);
            f = next;
        }
        assert_eq!(f.list, Some((i, count)), "row {i}: {}", f.text());
        let selected = f.hits.iter().find(|(_, k)| *k == i).unwrap().0;
        assert!(f.focus.iter().any(|r| inside(centre(&selected), r)), "{}: focus on {i}", f.at);
        assert!(f.touch_gaps().is_empty(), "{}: {:?}", f.at, f.touch_gaps());
    }
    f
}

#[test]
fn setup_welcome_and_first_look_by_touch() {
    for profile in [&ANDROID_ODIN, &ANDROID_SQUARE_LARGE] {
        let card = Card::new(profile);
        let mut ui = Ui::start(&card, profile, true, 1, &[]);
        let welcome = open_settings(&mut ui, "Help & tools", "First-start setup");
        let (other, back) = if profile.text_size == "large" { ("Normal", "Large") } else { ("Large", "Normal") };
        let resized = tap_label(&mut ui, &welcome, other);
        assert!(resized.list.is_some_and(|(sel, _)| sel == 1));
        assert_ne!(resized.hash, welcome.hash);
        let restored = tap_label(&mut ui, &resized, back);
        let games = tap_hint(&mut ui, &restored, "A");
        assert_eq!(games.at, "setup:your games");
        let games = touch_rows(&mut ui, games);
        let mut look = tap_row(&mut ui, &games, "Next");
        if look.at == "setup:your handheld" {
            look = tap_hint(&mut ui, &look, "A");
        }
        assert_eq!(look.at, "setup:look");
        assert!(look.touch_gaps().is_empty(), "{:?}", look.touch_gaps());
        for (row, label) in [(1, "By series"), (2, "Retro"), (3, "Theme"), (4, "Light")] {
            look = tap_label(&mut ui, &look, label);
            assert_eq!(look.list, Some((row, 5)), "{label}");
        }
        let cozy = tap_hint(&mut ui, &look, "A");
        assert_eq!(cozy.at, "setup:how cozy");
        let cozy = touch_rows(&mut ui, cozy);
        // The last page: its A ends the first start, its B goes back to the look.
        assert!(cozy.touch_gaps().is_empty(), "{:?}", cozy.touch_gaps());
        let look = tap_hint(&mut ui, &cozy, "B");
        assert_eq!(look.at, "setup:look");
        let cozy = tap_hint(&mut ui, &look, "A");
        let after = tap_hint(&mut ui, &cozy, "A");
        assert!(!after.at.starts_with("setup:"), "A on the last page leaves the first start: {}", after.at);
    }
}

#[test]
fn setup_layout_by_touch() {
    for profile in [&ANDROID_ODIN, &ANDROID_SQUARE_LARGE] {
        let card = Card::new(profile);
        let mut ui = Ui::start(&card, profile, true, 1, &[]);
        let mut f = open_settings(&mut ui, "Look", "Layout");
        for (pill, note) in [("By series", "A shelf for each series"), ("By console", "A shelf for each console")] {
            f = tap_label(&mut ui, &f, pill);
            assert!(f.text().contains(note), "{}", f.text());
        }
        let mut seen = BTreeSet::new();
        for _ in 0..4 {
            let w = f.screen.0;
            let y = centre(&f.hits.iter().find(|(_, i)| *i == 0).unwrap().0).1;
            f = tap(&mut ui, &f, &(w - 24, y, w, y + 2));
            assert_eq!(f.list, Some((0, 2)));
            for name in ["Cabinet", "Shelf", "Easy", "Split"] {
                if f.strings.iter().any(|(_, s)| s == name) {
                    seen.insert(name);
                }
            }
        }
        assert_eq!(seen.len(), 4, "neighbouring previews: {seen:?}");
        assert_eq!(tap_hint(&mut ui, &f, "B").at, "settings:List Look");
    }
}

#[test]
fn setup_shelf_systems_by_touch() {
    for profile in [&ANDROID_ODIN, &ANDROID_SQUARE_LARGE] {
        let card = Card::new(profile);
        let mut ui = Ui::start(&card, profile, true, 1, &[]);
        let f = open_settings(&mut ui, "Games", "Systems on the shelf");
        let f = touch_rows(&mut ui, f);
        let selected = tap_row(&mut ui, &f, "Favourites first");
        let changed = tap_row(&mut ui, &selected, "Favourites first");
        assert_ne!(selected.hints, changed.hints);
        let restored = tap_row(&mut ui, &changed, "Favourites first");
        assert_eq!(restored.hints, selected.hints);
        let system = tap_row(&mut ui, &restored, "Game Boy Advance");
        let hidden = tap_row(&mut ui, &system, "Game Boy Advance");
        assert_ne!(system.hints, hidden.hints);
        assert_eq!(tap_row(&mut ui, &hidden, "Game Boy Advance").hints, system.hints);
    }
}

#[test]
fn setup_play_profiles_and_cards_by_touch() {
    for profile in [&ANDROID_ODIN, &ANDROID_SQUARE_LARGE] {
        let card = Card::new(profile);
        let mut ui = Ui::start(&card, profile, true, 1, &[]);
        let f = open_settings(&mut ui, "Help & tools", "How you like to play");
        let mut f = touch_rows(&mut ui, f);
        let choose = "Choose for yourself";
        if f.focused().as_deref() != Some(choose) {
            f = tap_row(&mut ui, &f, choose);
        }
        let first = tap_row(&mut ui, &f, choose);
        assert!(first.at.starts_with("setup:feature cards"), "{}", first.text());
        let first = touch_rows(&mut ui, first);
        let next = tap(&mut ui, &first, &first.hits.iter().find(|(_, k)| *k == first.list.unwrap().0).unwrap().0);
        assert_ne!(next.text(), first.text());
    }
}

#[test]
fn setup_downloads_and_screenscraper_by_touch() {
    for profile in [&ANDROID_ODIN, &ANDROID_SQUARE_LARGE] {
        let card = Card::new(profile);
        let mut ui = Ui::start(&card, profile, true, 1, &[("POCKETUI_SCREENSCRAPER_ROW", "1")]);
        let f = open_settings(&mut ui, "Games", "Box art & downloads");
        assert!(f.list.unwrap().1 >= 9);
        let f = touch_rows(&mut ui, f);
        let pictures = tap_row(&mut ui, &f, "Pictures");
        let changed = tap_row(&mut ui, &pictures, "Pictures");
        assert_ne!(row_value(&pictures, "Pictures"), row_value(&changed, "Pictures"));
        let selected = tap_row(&mut ui, &changed, "ScreenScraper");
        assert!(!selected.names_hint("x"));
        let enabled = tap_row(&mut ui, &selected, "ScreenScraper");
        let mut f = tap_hint(&mut ui, &enabled, "X");
        for password in [false, true] {
            assert_eq!(f.keys.len(), 45, "{}", f.text());
            assert!(f.hits.is_empty() && f.touch_gaps().is_empty());
            // Use the painted labels, so a misplaced map cannot pass by reporting its own coordinates.
            for row in ["1234567890", "qwertyuiop", "asdfghjkl-", "zxcvbnm_.@"] {
                for letter in row.chars() {
                    f = tap_label(&mut ui, &f, &letter.to_string());
                }
                let shown = if password { "••••••••••" } else { row };
                assert!(f.strings.iter().any(|(_, s)| s == shown), "{shown}: {}", f.text());
                f = tap_hint(&mut ui, &f, "L1");
            }
            if password {
                // An empty password stays in the editor without sending credentials.
                f = tap_label(&mut ui, &f, "Sign in");
                assert!(f.text().contains("password"));
            }
            for label in ["Shift", "H", "i", "?123", "!", "abc", "Space", "Delete"] {
                f = tap_label(&mut ui, &f, label);
            }
            let shown = if password { "•••" } else { "Hi!" };
            assert!(f.strings.iter().any(|(_, s)| s == shown), "{shown}: {}", f.text());
            if !password {
                f = tap_label(&mut ui, &f, "Next");
                assert!(f.text().contains("password"));
            }
        }
        for _ in 0..4 {
            f = tap_hint(&mut ui, &f, "B");
        }
        assert!(f.keys.is_empty());
        assert_eq!(f.focused().as_deref(), Some("ScreenScraper"));
    }
}

#[test]
fn setup_add_games_by_touch() {
    for profile in [&ANDROID_ODIN, &ANDROID_SQUARE_LARGE] {
        let card = Card::new(profile);
        // A short first row, then more systems than fit even on the square display.
        let cfg = card.path().join("es_systems.cfg");
        let mut xml = std::fs::read_to_string(&cfg).unwrap();
        let end = xml.find("</systemList>").unwrap();
        for id in ["atari2600", "atari7800", "lynx", "pce", "ngp", "amiga", "saturn", "mame", "dos"] {
            let path = card.path().join("roms").join(id);
            std::fs::create_dir_all(&path).unwrap();
            xml.insert_str(end, &format!("<system><name>{id}</name><path>{}</path><extension>.zip</extension></system>", path.display()));
        }
        std::fs::write(cfg, xml).unwrap();
        let mut ui = Ui::start(&card, profile, true, 1, &[]);
        let mut f = open_settings(&mut ui, "Games", "Add games");
        assert_eq!(swipe(&mut ui, &f, 0).list, f.list);
        let count = f.list.unwrap().1;
        assert!(count >= 5, "{}", f.text());
        for i in (1..count).chain([0]) {
            let r = f.hits.iter().find(|(_, k)| *k == i).unwrap_or_else(|| panic!("missing tile {i}: {}", f.text())).0;
            f = tap(&mut ui, &f, &r);
            assert_eq!(f.list, Some((i, count)), "{}", f.text());
            assert!(f.focus.iter().any(|a| inside(centre(&r), a)));
        }
        f = tap_row(&mut ui, &f, "All systems");
        assert!(f.text().contains("All systems"));
        f = tap_row(&mut ui, &f, "All systems");
        assert!(f.text().contains("Fewer systems"), "{}", f.text());
        assert_eq!(f.list, Some((3, count + 9)));
        for i in 4..13 {
            if !f.hits.iter().any(|(_, k)| *k == i) {
                f = swipe(&mut ui, &f, 1);
            }
            let r = f.hits.iter().find(|(_, k)| *k == i).unwrap_or_else(|| panic!("missing tile {i}: {}", f.text())).0;
            f = tap(&mut ui, &f, &r);
            assert_eq!(f.list, Some((i, count + 9)));
            assert!(f.touch_gaps().is_empty(), "{:?}", f.touch_gaps());
        }
        let up = swipe(&mut ui, &f, -1);
        assert!(up.list.unwrap().0 < 12);
        assert_eq!(tap_hint(&mut ui, &up, "B").at, "settings:List Games");
    }
}

/// Every page Settings opens in Android's handheld view can be used by touch alone. Each
/// category's rows, then each page, as it opens and with its last row in view: every row a button can reach has a touch
/// area on the screen, the areas belong to a list, and every key the bar names is a button. (The explorer's own walk asks the
/// same of every page below, `Explorer::explore`.)
#[test]
fn every_settings_page_of_android_s_handheld_view_can_be_used_by_touch() {
    every_settings_page_can_be_used_by_touch(&ANDROID_ODIN);
}

/// The same on a square 720x720 panel in large type, where most lists are longer than the screen and scroll.
#[test]
fn every_settings_page_of_a_small_square_android_handheld_can_be_used_by_touch() {
    every_settings_page_can_be_used_by_touch(&ANDROID_SQUARE_LARGE);
}

fn every_settings_page_can_be_used_by_touch(profile: &'static Profile) {
    let card = Card::new(profile);
    // Something to import, so that Import existing library has its rows.
    std::fs::write(card.path().join("roms/favourites.txt"), "gba/Goodboy Galaxy (World).gba\n").unwrap();
    let sd = card.path().join("volumes/1234-ABCD");
    std::fs::create_dir_all(&sd).unwrap();
    let env = [("POCKETUI_ANDROID_VOLUMES", sd.to_str().unwrap()), (pocket_ui::android_games::APPS_ENV, ANDROID_APPS), (pocket_ui::android_extras::STATUS_ENV, EXTRAS_PLAIN)];
    let mut ui = Ui::start(&card, profile, true, 1, &env);
    ui.settled(&["start"]).unwrap();
    let (mut gaps, mut pages) = (BTreeSet::new(), BTreeSet::new());
    let mut check = |f: &Frame| {
        pages.insert(f.at.clone());
        if f.at == "settings:Import existing library" {
            assert!(f.text().contains("Favourites (1)"), "something to import:\n{}", f.text());
        }
        gaps.extend(touch_gaps_on(f));
    };
    for category in ["Look", "Screen & sound", "Controls", "Playing", "Games", "Connections", "System", "Help & tools"] {
        let mut lists = vec![(None, open_category(&mut ui, category))];
        while let Some((parent, list)) = lists.pop() {
            if let Some(row) = parent {
                open_named(&mut ui, row);
            }
            check(&list);
            for name in walk_rows(&mut ui, &list) {
                if NOT_PRESSED.iter().any(|p| name.starts_with(p)) {
                    continue;
                }
                select_named(&mut ui, &name);
                let page = ui.settled(&["a"]).unwrap();
                if page.at == list.at {
                    // A stepped the row's value (the language, too): back to what it was.
                    if page.names_hint("left") {
                        ui.settled(&["left"]).unwrap();
                    }
                    continue;
                }
                check(&page);
                if page.at == "settings:Advanced" {
                    lists.push((Some("Advanced"), page.clone()));
                } else {
                    check(&ui.settled(&["up"]).unwrap());
                }
                for _ in 0..4 {
                    if ui.settled(&["b"]).unwrap().at == list.at {
                        break;
                    }
                }
                assert_eq!(ui.settled(&[]).unwrap().at, list.at, "back from {}", page.at);
            }
            if parent.is_some() {
                ui.settled(&["b"]).unwrap();
            }
        }
    }
    eprintln!("touch: {} pages: {pages:?}", pages.len());
    for page in ["Updates", "Artwork storage", "Save backup", "Android extras", "Android games", "Emulators", "Romm", "Achievements", "Web", "Pockets", "Curator", "About", "Buttons", "CozyExtras", "Import existing library", "Advanced"] {
        assert!(pages.iter().any(|p| p.starts_with(&format!("settings:{page}"))), "{page} was not reached: {pages:?}");
    }
    for step in ["look (settings)", "shelf systems (settings)", "how you like to play (settings)", "games (settings)", "extras (settings)", "welcome"] {
        assert!(pages.contains(&format!("setup:{step}")), "{step} was not reached: {pages:?}");
    }
    assert!(gaps.is_empty(), "{} places a finger can't use:\n{}", gaps.len(), gaps.iter().cloned().collect::<Vec<_>>().join("\n"));
}

/// Check the front page, including first-start steps opened from Settings.
/// Test buttons shows the physical pad itself.
fn touch_gaps_on(f: &Frame) -> Vec<String> {
    let covered = f.at.contains(" / ");
    if covered || !(f.at.starts_with("settings:") || f.at.starts_with("setup:")) || OWN_KEYS.contains(&page_of(&f.at)) {
        return Vec::new();
    }
    f.touch_gaps().into_iter().map(|g| format!("{}: {g}", f.at)).collect()
}

/// Settings v2: Settings → Screen & sound → Brightness and Volume change with Left/Right on the pad, like the quick settings.
#[test]
fn the_brightness_and_volume_rows_change_with_left_and_right() {
    let profile = RG35XX_PLUS;
    let card = Card::new(&profile);
    let mut ui = Ui::start(&card, &profile, true, 1, &[]);
    ui.settled(&["start"]).unwrap();
    open_category(&mut ui, "Screen & sound");
    for name in ["Brightness", "Volume"] {
        let before = select_named(&mut ui, name);
        assert!(before.names_hint("left"), "{name}: the hints offer Left/Right: {:?}", before.hints);
        let value = |f: &Frame| {
            let rect = f.controls().into_iter().find(|c| c.focused).unwrap().rect;
            f.strings.iter().filter(|(r, _)| inside(centre(r), &rect)).map(|(_, s)| s.clone()).collect::<Vec<_>>().join(" ")
        };
        let (was, mut now) = (value(&before), String::new());
        for key in ["left", "left", "right"] {
            let f = ui.settled(&[key]).unwrap();
            assert!(f.same_row(&before), "{name}: {key} keeps the row");
            now = value(&f);
        }
        assert_ne!(now, was, "{name}: two steps down and one up is another level: {was} → {now}");
        assert!(now.contains('%'), "{name}: a level in percent: {now}");
    }
}

/// Controller setup and Test buttons live directly in Controls beside Buttons (not buried in System › Advanced);
/// A opens Controller setup and B returns to Controls on its row; Advanced holds none of the moved rows; L1 from Controls
/// is Screen & sound, and B leaves Settings.
#[test]
fn controller_setup_is_a_row_of_controls_and_sound_and_b_comes_back_to_it() {
    let profile = RG35XX_PLUS;
    let card = Card::new(&profile);
    let mut ui = Ui::start(&card, &profile, true, 1, &[]);
    ui.settled(&["start"]).unwrap();
    let list = open_category(&mut ui, "Controls");
    let names = walk_rows(&mut ui, &list);
    assert_eq!(
        names[..5],
        ["Buttons", "Controller setup", "Test buttons", "Haptics", "Game rumble"],
        "Controls exposes Buttons, Controller setup and Test buttons directly: {names:?}"
    );
    // Buttons keeps its two rows; Controller setup is not inside Buttons.
    let buttons = open_named(&mut ui, "Buttons");
    assert!(!buttons.text().contains("Controller setup"), "{}", buttons.text());
    ui.settled(&["b"]).unwrap();
    assert_eq!(ui.settled(&["l1"]).unwrap().at, "settings:List Screen & sound", "L1: the category before");
    assert_eq!(ui.settled(&["r1"]).unwrap().at, "settings:List Controls", "R1: back");
    // Controller setup directly under Controls: A opens it, B returns to Controls on its row.
    let row = select_named(&mut ui, "Controller setup");
    let page = ui.settled(&["a"]).unwrap();
    assert_ne!(page.at, row.at, "A opens Controller setup");
    assert!(page.text().contains("Controller setup"), "{}", page.text());
    let back = ui.settled(&["b"]).unwrap();
    assert_eq!(back.at, row.at, "B comes back to Controls");
    assert_eq!(back.focused().as_deref(), Some("Controller setup"), "on its row");
    // Advanced no longer holds Controller setup, Test buttons, Shelf space or RomM.
    open_category(&mut ui, "System");
    let adv = open_named(&mut ui, "Advanced");
    let adv_rows = walk_rows(&mut ui, &adv);
    for moved in ["Controller setup", "Test buttons", "Shelf space", "RomM"] {
        assert!(!adv_rows.iter().any(|r| r == moved), "{moved} must not be in Advanced: {adv_rows:?}");
    }
    ui.settled(&["b"]).unwrap();
    assert!(leaves(&ui.settled(&["b"]).unwrap().at), "B leaves Settings");
}

/// One working network and one saved network outside its range. The helpers only read these stand-ins.
fn saved_wifi(card: &Card) {
    executable(&card.path().join("bin/nmcli"), r#"#!/bin/sh
base=$(dirname "$0")
printf '%s\n' "$*" >> "$base/nmcli.calls"
case "$*" in
  '-g GENERAL.STATE,GENERAL.CON-UUID,GENERAL.REASON device show wlan0')
    if [ -f "$base/disconnected" ]; then printf '30 (disconnected)\n--\n'; else printf '100 (connected)\nuuid-home\n'; fi ;;
  '-e no -g 802-11-wireless.ssid connection show uuid uuid-home') echo Home ;;
  '-w 2 device disconnect wlan0') : > "$base/disconnected" ;;
  '-t -f NAME,UUID,TYPE,ACTIVE,STATE connection show') printf 'Home:uuid-home:802-11-wireless:yes:activated\nOffice:uuid-office:802-11-wireless:no:\n' ;;
  '-g 802-11-wireless.ssid,802-11-wireless.hidden connection show uuid uuid-home') printf 'Home\nno\n' ;;
  '-g 802-11-wireless.ssid,802-11-wireless.hidden connection show uuid uuid-office') printf 'Office\nno\n' ;;
  *'wifi list'*) printf 'Home:78:WPA2:*\n' ;;
  *) exit 1 ;;
esac
"#);
    executable(&card.path().join("bin/iw"), "#!/bin/sh\nprintf 'country AT: DFS-ETSI\\n'\n");
    executable(&card.path().join("bin/ip"), "#!/bin/sh\nexit 0\n");
}

#[test]
fn rc03_first_start_saved_network_menu_b_returns_to_the_list_on_each_device() {
    for profile in rc03_profiles() {
        let card = Card::new(&profile);
        saved_wifi(&card);
        let mut ui = Ui::start(&card, &profile, false, 1, &[]);
        ui.settled(&["a"]).unwrap();
        // A scan is asynchronous: wait for the named network, not a fixed delay.
        let mut f = ui.settled(&[]).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while !f.text().contains("Office") && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
            f = ui.settled(&[]).unwrap();
        }
        let list = select_named(&mut ui, "Office");
        for _ in 0..2 {
            let menu = ui.settled(&["a"]).unwrap();
            assert!(menu.text().contains("Connect") && menu.text().contains("Forget"), "{}: {}", profile.name, menu.text());
            let back = ui.settled(&["b"]).unwrap();
            assert_eq!(back.at, list.at, "{}: B must close the menu before leaving Wi-Fi", profile.name);
            assert!(back.same_row(&list), "{}: back on the same network", profile.name);
        }
        let welcome = ui.settled(&["b"]).unwrap();
        assert!(welcome.at.contains("welcome"), "{}", welcome.at);
        let wifi = ui.settled(&["a"]).unwrap();
        assert!(!wifi.text().contains("Forget"), "returning to Wi-Fi has no stale menu");
    }
}

#[test]
fn rc03_add_games_grid_keeps_every_selected_tile_visible_on_each_device() {
    for profile in rc03_profiles() {
        let card = Card::new(&profile);
        // A real card offers more than one row. Empty systems count too, as in ROCKNIX's catalog.
        let cfg = card.path().join("es_systems.cfg");
        let mut xml = std::fs::read_to_string(&cfg).unwrap();
        let extra: String = pocket_ui::systems_grid::POPULAR.iter().filter(|id| !["gb", "gba", "snes"].contains(id)).map(|id| {
            format!("<system><name>{id}</name><fullname>{id}</fullname><path>{}/roms/{id}</path><extension>.zip</extension><command>true</command></system>\n", card.path().display())
        }).collect();
        xml = xml.replace("</systemList>", &format!("{extra}</systemList>"));
        std::fs::write(cfg, xml).unwrap();
        let mut ui = Ui::start(&card, &profile, true, 1, &[]);
        ui.settled(&["start"]).unwrap();
        open_category(&mut ui, "Games");
        let grid = open_named(&mut ui, "Add games");
        assert!(grid.at.contains("games"), "{}", grid.at);
        let mut names = BTreeSet::new();
        // Across every row and into the ways, then back through the grid's columns.
        for key in ["down", "down", "down", "down", "up", "up", "up", "right", "down", "down", "left", "up"] {
            let f = ui.settled(&[key]).unwrap();
            let name = f.focused().unwrap_or_else(|| panic!("{}: {key} leaves no visible focus:\n{}", profile.name, f.text()));
            names.insert(name);
        }
        assert!(names.len() >= 4, "walk must reach several different tile rows");
    }
}

#[test]
fn rc03_performance_fan_rows_only_offer_arrows_when_they_can_change() {
    for profile in rc03_profiles() {
        let card = Card::new(&profile);
        let mut ui = Ui::start(&card, &profile, true, 1, &[]);
        ui.settled(&["start"]).unwrap();
        open_category(&mut ui, "System");
        open_named(&mut ui, "Advanced");
        // Without a fan the page is Performance and has no fan rows at all (three dead "No fan" rows).
        let fan = profile.device != RG35XX_PLUS.device;
        let page = open_named(&mut ui, if fan { "Performance & fan" } else { "Performance" });
        if !fan {
            for name in ["Games: fan", "Fan outside games", "Smooth fan", "No fan"] {
                assert!(!page.text().contains(name), "{}: {name} on a handheld without a fan:\n{}", profile.name, page.text());
            }
            continue;
        }
        for name in ["Games: fan", "Fan outside games", "Smooth fan"] {
            let before = select_named(&mut ui, name);
            let changeable = before.names_hint("left");
            assert_eq!(changeable, profile.device == "miniv2", "{}: {name}", profile.name);
            let rect = before.controls().into_iter().find(|c| c.focused).unwrap().rect;
            let arrows = before.strings.iter().any(|(r, s)| inside(centre(r), &rect) && s.contains('›'));
            assert_eq!(arrows, changeable, "{}: {name} must not look editable when it is read-only:\n{}", profile.name, before.text());
            let after = ui.settled(&["right"]).unwrap();
            assert!(after.same_row(&before), "Left/Right keep the row");
            let row_text = |f: &Frame| {
                let rect = f.controls().into_iter().find(|c| c.focused).unwrap().rect;
                f.strings.iter().filter(|(r, _)| inside(centre(r), &rect)).map(|(_, s)| s.clone()).collect::<Vec<_>>()
            };
            assert_eq!(row_text(&before) != row_text(&after), changeable, "{}: {name}", profile.name);
        }
    }
}

/// Retro's letters (0.3.2): whoever had Retro on gets Departure Mono, and Pixelify Sans, Retro's letters before, is one
/// step on Settings › Look › Style, kept in settings.json and there again after a restart; one step back is Departure.
#[test]
fn retro_letters_are_one_step_on_the_style_row_and_kept() {
    let profile = RG35XX_PLUS;
    let card = Card::new(&profile);
    // A player from 0.3.1 with Retro on: no "retro_letters" in the file yet.
    std::fs::write(card.path().join("template-data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","language":"en","font":"retro"}"#).unwrap();
    let row_text = |f: &Frame| {
        let rect = f.controls().into_iter().find(|c| c.focused).unwrap_or_else(|| panic!("no focus:\n{}", f.text())).rect;
        f.strings.iter().filter(|(r, _)| inside(centre(r), &rect)).map(|(_, s)| s.clone()).collect::<Vec<_>>().join(" ")
    };
    let open_style = |ui: &mut Ui| {
        ui.settled(&["start"]).unwrap();
        open_category(ui, "Look");
        select_named(ui, "Style")
    };
    // settings.json as written, its spaces left out ("retro_letters": "pixelify").
    let saved = |run: &str| std::fs::read_to_string(card.path().join(run).join("data/settings.json")).unwrap_or_default().replace([' ', '\n'], "");
    let mut ui = Ui::start(&card, &profile, true, 1, &[]);
    let style = open_style(&mut ui);
    assert!(row_text(&style).contains("Retro") && !row_text(&style).contains("Pixelify"), "Retro on means Departure Mono: {}", row_text(&style));
    let pixelify = ui.settled(&["right"]).unwrap();
    assert!(pixelify.same_row(&style), "Right keeps the Style row");
    assert!(row_text(&pixelify).contains("Retro Pixelify"), "one step on is Pixelify: {}", row_text(&pixelify));
    let until = Instant::now() + Duration::from_secs(5);
    while !saved("run-1").contains(r#""retro_letters":"pixelify""#) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(saved("run-1").contains(r#""retro_letters":"pixelify""#) && saved("run-1").contains(r#""font":"retro""#), "kept: {}", saved("run-1"));
    let departure = ui.settled(&["left"]).unwrap();
    assert!(row_text(&departure).contains("Retro") && !row_text(&departure).contains("Pixelify"), "one step back is Departure Mono: {}", row_text(&departure));
    ui.settled(&["right"]).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while !saved("run-1").contains(r#""retro_letters":"pixelify""#) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(ui);
    // The next start reads the choice back.
    std::fs::create_dir_all(card.path().join("run-2/data")).unwrap();
    std::fs::write(card.path().join("run-2/data/settings.json"), saved("run-1")).unwrap();
    let mut ui = Ui::start(&card, &profile, false, 2, &[]);
    let again = open_style(&mut ui);
    assert!(row_text(&again).contains("Retro Pixelify"), "Pixelify after a restart: {}", row_text(&again));
}

#[test]
fn rc03_starter_pack_left_right_keep_the_focused_game() {
    let profile = RG35XX_PLUS;
    let card = Card::new(&profile);
    let mut ui = Ui::start(&card, &profile, true, 1, &[]);
    ui.settled(&["start"]).unwrap();
    open_category(&mut ui, "Games");
    open_named(&mut ui, "Box art & downloads");
    open_named(&mut ui, "Starter pack");
    let before = ui.settled(&["down"]).unwrap();
    for key in ["left", "right"] {
        let after = ui.settled(&[key]).unwrap();
        assert!(after.same_row(&before), "{key} on a game row without a choice must keep its focus");
    }
}

#[test]
fn extras_rows_are_reachable_and_b_returns_from_starter_and_to_games_in_each_language() {
    let profiles = vec![Profile { text_size: "large", ..RG35XX_PLUS }];
    #[cfg(feature = "brick")]
    let profiles = { let mut p = profiles; p.push(Profile { text_size: "large", ..BRICK }); p };
    for profile in profiles {
        for (lang, games, starter, extras) in [("en", "Games", "Starter pack", "Box art & downloads"), ("de", "Spiele", "Startpaket", "Cover & Downloads"), ("es", "Juegos", "Pack inicial", "Carátulas y descargas")] {
            let card = Card::new(&profile);
            let mut ui = Ui::start(&card, &profile, true, 1, &[("POCKETUI_LANG", lang)]);
            ui.settled(&["start"]).unwrap();
            open_category(&mut ui, "Games");
            let _ = games;
            let parent = select_named(&mut ui, extras);
            let mut page = ui.settled(&["a"]).unwrap();
            assert!(page.at.contains("extras"), "{} {lang}: {}", profile.name, page.at);
            let count = page.list.expect("Extras registers its full list").1;
            let mut visited = BTreeSet::new();
            for _ in 0..count {
                let (sel, total) = page.list.expect("Extras list");
                assert_eq!(count, total);
                assert!(page.focused().is_some(), "{} {lang}: selected row is visible:\n{}", profile.name, page.text());
                visited.insert(sel);
                page = ui.settled(&["down"]).unwrap();
            }
            assert_eq!(visited.len(), count, "every row is reached, also below the first scroll window");
            let row = select_named(&mut ui, starter);
            let pack = ui.settled(&["a"]).unwrap();
            assert!(pack.text().contains(starter), "{} {lang}: {}", profile.name, pack.text());
            let back = ui.settled(&["b"]).unwrap();
            assert_eq!(back.at, row.at);
            assert!(back.same_row(&row), "{} {lang}: B returns to the Starter pack row", profile.name);
            let games = ui.settled(&["b"]).unwrap();
            assert_eq!(games.at, parent.at);
            assert!(games.same_row(&parent), "{} {lang}: B returns to Extras in Games", profile.name);
        }
    }
}

/// 0.8 check video on the Brick (27.11.2026): Real spines/labels/box backs/manuals switched Off, then B on that row did
/// nothing, START neither, and the page had no way out but a restart (the hint bar said "B Back"). Every row of Box art &
/// downloads, ScreenScraper and the rows under it included, untouched and right after a switch: B goes back to the row it
/// was opened from, and START leaves the page too. No test pressed B anywhere but on the first row.
#[test]
fn b_leaves_box_art_and_downloads_from_every_row_also_after_a_switch() {
    let profiles = vec![RG35XX_PLUS];
    #[cfg(feature = "brick")]
    let profiles = { let mut p = profiles; p.push(BRICK); p };
    for profile in profiles {
        let card = Card::new(&profile);
        let mut ui = Ui::start(&card, &profile, true, 1, &[("POCKETUI_SCREENSCRAPER_ROW", "1")]);
        ui.settled(&["start"]).unwrap();
        open_category(&mut ui, "Games");
        let parent = select_named(&mut ui, "Box art & downloads");
        let page = ui.settled(&["a"]).unwrap();
        let count = page.list.expect("Box art & downloads registers its list").1;
        let mut saw_real_manuals = false;
        for row in 0..count {
            // Untouched, then (on the switch rows) right after Left switched it; Left changes the row's value and opens
            // nothing on the others.
            for (keys, how) in [(&[][..], "untouched"), (&["left"][..], "after Left")] {
                let mut f = ui.settled(&["a"]).unwrap();
                assert_eq!(f.at, page.at, "{}: A opens the page again", profile.name);
                for _ in 0..row { f = ui.settled(&["down"]).unwrap(); }
                let name = f.focused().unwrap_or_default();
                if name == "Real manuals" {
                    saw_real_manuals = true;
                }
                if !keys.is_empty() {
                    let before = f.text();
                    f = ui.settled(keys).unwrap();
                    assert_eq!(f.at, page.at, "{}: Left on “{name}” stays on the page", profile.name);
                    assert_eq!(f.focused().unwrap_or_default(), name, "{}: Left keeps the row", profile.name);
                    let switch = name == "Pictures" || name == "ScreenScraper" || name.starts_with("Real ");
                    assert!(!switch || f.text() != before, "{}: Left switched “{name}”", profile.name);
                }
                let back = ui.settled(&["b"]).unwrap();
                assert_eq!(back.at, parent.at, "{}: B on “{name}” ({how}) leaves Box art & downloads:\n{}", profile.name, back.text());
                assert!(back.same_row(&parent), "{}: back on its row from “{name}” ({how})", profile.name);
            }
            let mut f = ui.settled(&["a"]).unwrap();
            for _ in 0..row { f = ui.settled(&["down"]).unwrap(); }
            let name = f.focused().unwrap_or_default();
            let out = ui.settled(&["start"]).unwrap();
            assert_ne!(page_of(&out.at), page_of(&page.at), "{}: START on “{name}” leaves Box art & downloads", profile.name);
            // START goes where it goes on this page; B from there comes back to Box art & downloads' row in Settings.
            let mut g = out;
            for _ in 0..3 { if g.at == parent.at { break; } g = ui.settled(&["b"]).unwrap(); }
            assert_eq!(g.at, parent.at, "{}: after START on “{name}”, B comes back to Settings", profile.name);
            assert!(g.same_row(&parent), "{}: on Box art & downloads' row", profile.name);
        }
        assert!(saw_real_manuals, "{}: the ScreenScraper rows are on the page (Real manuals not reached in {count} rows)", profile.name);
    }
}

/// The same painters as the interactive walk, at a reproducible point with made-up state files.
fn rc03_snapshot(card: &Card, profile: Profile, state: &str, env: &[(&str, &str)]) -> (Frame, PathBuf) {
    let name = state.replace(':', "-");
    let png = card.path().join(format!("{name}.png"));
    let record = card.path().join(format!("{name}.nav"));
    let mut cmd = Command::new(ui_binary());
    cmd.args(["--snapshot", state]).arg(&png)
        .env("POCKETUI_MOCK", "1").env("POCKETUI_DEVICE", profile.device)
        .env("POCKETUI_LANG", "en").env("POCKETUI_NAV_PROBE", &record)
        .env("POCKETUI_DATA", card.path().join(format!("data-{name}")))
        .env("POCKETUI_ES_SYSTEMS", card.path().join("es_systems.cfg"))
        .envs(profile.extra_env.iter().copied()).envs(env.iter().copied());
    if let Some(stub) = &card.stub { cmd.env("WAYLAND_DISPLAY", &stub.path); }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
    let f = Frame::parse(&std::fs::read_to_string(record).unwrap());
    (f, png)
}

#[test]
fn ds_controls_actions_are_readable_on_the_focused_rows() {
    let mut profiles = vec![RG35XX_PLUS, ANDROID_ODIN];
    #[cfg(feature = "brick")] profiles.push(BRICK);
    for profile in profiles {
        let card = Card::new(&profile);
        for (lang, stylus, layout) in [("en", "Stylus mode", "Screen layout"), ("de", "Stiftmodus", "Bildschirmlayout")] {
            for (state, value) in [("controls:nds:7:stylus", stylus), ("controls:nds:8:layout", layout)] {
                let (f, _) = rc03_snapshot(&card, profile, state, &[("POCKETUI_LANG", lang)]);
                assert!(f.text().contains(value), "{} {lang} {state}: action must be readable:\n{}", profile.name, f.text());
                assert!(f.strings.iter().any(|(_, s)| s.contains(value) && !s.contains('…')), "whole action name, not an ellipsis");
                assert!(f.focused().is_some(), "{state}: focused button row");
            }
        }
    }
}

#[test]
fn rc03_retro_style_description_is_complete_on_the_first_start() {
    for profile in rc03_profiles() {
        let card = Card::new(&profile);
        let (f, _) = rc03_snapshot(&card, profile, "setup:first-look", &[("POCKETUI_FONT", "retro")]);
        let description = f.strings.iter().find(|(_, s)| s.starts_with("Pixel letters"));
        assert!(description.is_some_and(|(_, s)| s.ends_with('.') && !s.contains('…')), "{}: whole Retro description must be readable:\n{}", profile.name, f.text());
    }
}

#[test]
fn rc03_available_load_is_bright_even_when_another_pause_row_is_focused() {
    let profile = RG35XX_PLUS;
    let card = Card::new(&profile);
    let (f, png) = rc03_snapshot(&card, profile, "menu:pocket-core:0", &[]);
    let (rect, _) = f.strings.iter().find(|(_, s)| s == "Load").expect("Load painted");
    let decoder = png::Decoder::new(std::fs::File::open(png).unwrap());
    let mut reader = decoder.read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut pixels).unwrap();
    let stride = info.color_type.samples();
    let logical = pocket_ui::scaled_layout::logical_size((info.width, info.height));
    let rect = (rect.0 * info.width as i32 / logical.0 as i32, rect.1 * info.height as i32 / logical.1 as i32,
        rect.2 * info.width as i32 / logical.0 as i32, rect.3 * info.height as i32 / logical.1 as i32);
    // Read the painted letters at their recorded place, not a guessed screen coordinate.
    let bright = (rect.1.max(0)..rect.3.min(info.height as i32)).any(|y| {
        (rect.0.max(0)..rect.2.min(info.width as i32)).any(|x| {
            let at = (y as usize * info.width as usize + x as usize) * stride;
            pixels[at..at + 3].iter().all(|v| *v > 220)
        })
    });
    assert!(bright, "an available Load must use the active text colour while focus is elsewhere");
}

#[test]
fn rc03_connect_to_an_absent_saved_network_does_not_drop_working_wifi() {
    for profile in rc03_profiles() {
        let card = Card::new(&profile);
        saved_wifi(&card);
        let mut ui = Ui::start(&card, &profile, false, 1, &[]);
        ui.settled(&["a"]).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while !ui.settled(&[]).unwrap().text().contains("Office") && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        open_named(&mut ui, "Office");
        let mut f = ui.settled(&["a"]).unwrap();
        while f.at.contains("connecting") && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
            f = ui.settled(&[]).unwrap();
        }
        let calls = std::fs::read_to_string(card.path().join("bin/nmcli.calls")).unwrap();
        assert!(!card.path().join("bin/disconnected").exists(), "{}: selecting an absent saved network dropped Home:\n{calls}", profile.name);
        assert!(!calls.contains("connection up"), "an absent target must not start an activation");
        assert!(f.text().contains("out of range"), "{}: {}", profile.name, f.text());
    }
}

#[test]
fn rc03_a_hint_is_checked_after_the_remote_access_page_finishes_loading() {
    let profile = RG35XX_PLUS;
    let card = Card::new(&profile);
    executable(&card.path().join("bin/systemctl"), r#"#!/bin/sh
base=$(dirname "$0")
case "$*" in
  'is-active --quiet sshd')
    while [ ! -e "$base/remote-ready" ]; do sleep 0.01; done ;;
  'stop sshd') sleep 0.2 ;;
esac
exit 0
"#);
    // A pre-fix check presses A: keep every external command in the stand-in folder.
    executable(&card.path().join("bin/rm"), "#!/bin/sh\nexit 0\n");
    let mut ex = Explorer::new(&card, profile, true, Vec::new());
    // START lands on Look; L1 reaches Connections, then Remote access (SSH).
    let mut path = vec!["start".to_string(), "l1".to_string()];
    let mut f = ex.replay(&path).unwrap();
    for name in ["Remote access (SSH)"] {
        for _ in 0..MAX_WALK {
            if f.focused().as_deref() == Some(name) { break; }
            path.push("down".to_string());
            f = ex.press(&["down"]).unwrap();
        }
        assert_eq!(f.focused().as_deref(), Some(name));
        path.push("a".to_string());
        f = ex.press(&["a"]).unwrap();
    }
    assert!(f.text().contains("Looking at remote access"), "{}", f.text());
    assert!(!f.names_hint("a"), "the initial, offline Off state has no A yet");
    std::fs::write(card.path().join("bin/remote-ready"), "").unwrap();
    assert!(!ex.changes_again("a", &f, &path), "the loaded page now offers A: do not report that action against its old B-only hint bar");
}

/// 0.3.1: at 1024x768, Retro/Large/Spanish, Sleep & power drew its last rows under the hints.
/// Walk every row with the D-pad: its whole selection must stay on the page, above the actual hint text.
#[test]
fn textfit_031_sleep_rows_scroll_into_view_in_large_spanish() {
    let profiles = vec![Profile { name: "sleep-retro-large-es", text_size: "large", ..RG_DS_PLUS }];
    #[cfg(feature = "brick")]
    let profiles = { let mut all = profiles; all.push(Profile { name: "sleep-brick-retro-large-es", text_size: "large", ..BRICK }); all };
    for profile in profiles {
    let card = Card::new(&profile);
    let boxes = card.path().join("sleep.box");
    let mut ui = Ui::start(&card, &profile, true, 1,
        &[("POCKETUI_LANG", "es"), ("POCKETUI_RETRO", "cocoa"), ("POCKETUI_TEXT_BOXES", boxes.to_str().unwrap())]);
    ui.settled(&["start"]).unwrap();
    open_category(&mut ui, "System");
    let mut f = ui.settled(&[]).unwrap();
    for _ in 0..MAX_WALK {
        if f.focused().is_some_and(|name| name.starts_with("Suspensión")) { break; }
        f = ui.settled(&["down"]).unwrap();
    }
    assert!(f.focused().is_some_and(|name| name.starts_with("Suspensión")), "Sleep row offered");
    let mut f = ui.settled(&["a"]).unwrap();
    let total = f.list.expect("sleep list").1;
    let mut seen = BTreeSet::new();
    for _ in 0..total {
        let (selected, count) = f.list.expect("sleep list");
        assert_eq!(count, total);
        seen.insert(selected);
        let row = f.controls().into_iter().find(|c| c.focused)
            .unwrap_or_else(|| panic!("row {selected} has no visible focus:\n{}", f.text()));
        let hint_top = f.strings.iter().filter(|(_, s)| f.hints.iter().any(|(key, label)| key == s || label == s))
            .map(|(r, _)| r.1).min().expect("visible hints");
        assert!(row.rect.1 >= 0 && row.rect.3 < hint_top,
            "row {selected} is not fully above the hints: {:?}, hints at {hint_top}", row.rect);
        let faults = std::fs::read_to_string(&boxes).unwrap();
        assert!(faults.trim().is_empty(), "row {selected}: {faults}");
        f = ui.settled(&["down"]).unwrap();
    }
    assert_eq!(seen.len(), total, "every sleep row is reachable");
    assert_eq!(f.list.unwrap().0, 0, "Down wraps to the first row");
    }
}

/// 0.3.1 (rest): on a handheld nobody on the project has played on (the RG DS Plus, 1024x768) the welcome step has the "not
/// tested yet" paragraph, and Large text or a longer language put its last rows under the hint bar. Every row Down reaches is
/// whole above the hints, and nothing on the page runs into anything else.
#[test]
fn textfit_rest_031_first_start_rows_stay_above_the_hints_with_the_untested_hint() {
    for (size, lang) in [("large", "en"), ("large", "de"), ("large", "es"), ("normal", "es"), ("normal", "de")] {
        for style in ["off", "cocoa"] {
            let profile = Profile { name: "first-untested", text_size: size, ..RG_DS_PLUS };
            let card = Card::new(&profile);
            let boxes = card.path().join("first.box");
            let at = format!("{style} {size} {lang}");
            let mut ui = Ui::start(&card, &profile, false, 1,
                &[("POCKETUI_LANG", lang), ("POCKETUI_RETRO", style), ("POCKETUI_TEXT_BOXES", boxes.to_str().unwrap())]);
            let mut f = ui.settled(&[]).unwrap();
            let mut seen = BTreeSet::new();
            for _ in 0..4 {
                let row = f.controls().into_iter().find(|c| c.focused).unwrap_or_else(|| panic!("{at}: no focused row:\n{}", f.text()));
                // The hint bar's own words: not a row of the same name ("Language" is both), not the L2 key in the top corner.
                let rows = f.controls();
                let hint_top = f.strings.iter().filter(|(r, s)| r.1 > row.rect.1 && f.hints.iter().any(|(key, label)| key == s || label == s) && !rows.iter().any(|c| inside(centre(r), &c.rect)))
                    .map(|(r, _)| r.1).min().expect("visible hints");
                assert!(row.rect.1 >= 0 && row.rect.3 < hint_top, "{at}: row {:?} is not fully above the hints: {:?}, hints at {hint_top}", row.name, row.rect);
                seen.insert(row.name);
                let faults = std::fs::read_to_string(&boxes).unwrap_or_default();
                assert!(faults.trim().is_empty(), "{at}: {faults}");
                f = ui.settled(&["down"]).unwrap();
            }
            assert!(seen.len() >= 2, "{at}: Down reaches the welcome step's rows: {seen:?}");
        }
    }
}

/// A refresh can return the identical list before a separately queued capture.
/// Keep both assertions: X paints its loading state, then the same real result.
#[test]
fn tools_same_result_refresh_paints_loading_before_settling() {
    let card = Card::new(&RG35XX_PLUS);
    let mut ui = Ui::start(&card, &RG35XX_PLUS, true, 1, &[]);
    ui.settled(&["start"]).unwrap();
    open_category(&mut ui, "System");
    open_named(&mut ui, "Advanced");
    let before = open_named(&mut ui, "Tools");
    assert_eq!(before.at, "settings:Tools");
    ui.capture_delay = Duration::from_millis(50);
    for _ in 0..16 {
        let (after, seen) = ui.watched(&["x"]).unwrap();
        assert!(seen.iter().any(|f| f.busy && f.text().contains("Looking for tools")),
                "X must paint the loading state even when the scan returns the same list: {seen:?}");
        assert!(after.same(&before), "an unchanged tool list settles on the same result");
    }
}

/// A Syncthing that answers, with the GameCube & Wii row's two folders paused by someone else (or in the gap before pocket-ui
/// wrote its pause down: the same to the page). `curl` resumes a folder in the made-up config.xml and writes down what it was
/// asked; nothing reaches a network.
fn paused_syncthing(card: &Card) -> PathBuf {
    let root = card.path().join("sync-root");
    let cfg = root.join(".config/syncthing/config.xml");
    std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    let folder = |id: &str, paused: bool| format!("<folder id=\"{id}\" label=\"{id}\" path=\"/storage/{id}\"><paused>{paused}</paused></folder>\n");
    std::fs::write(&cfg, format!(
        "<configuration version=\"51\">\n{}{}{}<device id=\"MFZWI3D-BONSGYC-YLTMRWG-C43ENR5-QXGZDMM-FZWI3DP-BONSGYY-LTMRWAD\"></device>\n<gui enabled=\"true\" tls=\"true\"><address>127.0.0.1:8384</address><user>pocket</user><password>x</password><apikey>TestApiKeyNotSecret</apikey></gui>\n</configuration>\n",
        folder("pocket-saves", false), folder("pocket-gc-cards", true), folder("pocket-wii-saves", true))).unwrap();
    executable(&card.path().join("bin/curl"), &format!(r#"#!/bin/sh
for a; do url=$a; done
case "$url" in
  */rest/noauth/health) printf '{{"status":"OK"}}\n200' ;;
  */rest/config/folders)
    p_saves=false; p_gc=false; p_wii=false
    grep -q 'id="pocket-saves".*<paused>true<' '{cfg}' && p_saves=true
    grep -q 'id="pocket-gc-cards".*<paused>true<' '{cfg}' && p_gc=true
    grep -q 'id="pocket-wii-saves".*<paused>true<' '{cfg}' && p_wii=true
    printf '[{{"id":"pocket-saves","label":"pocket-saves","path":"/storage/pocket-saves","paused":%s}},{{"id":"pocket-gc-cards","label":"pocket-gc-cards","path":"/storage/pocket-gc-cards","paused":%s}},{{"id":"pocket-wii-saves","label":"pocket-wii-saves","path":"/storage/pocket-wii-saves","paused":%s}}]\n200' "$p_saves" "$p_gc" "$p_wii" ;;
  */rest/config/folders/*)
    id=${{url##*/}}
    case "$*" in *'"paused":false'*) ;; *) printf '\n400'; exit 0 ;; esac
    echo "$id" >> "$(dirname "$0")/resumed.log"
    sed -i "/id=\"$id\"/s/<paused>true</<paused>false</" '{cfg}'
    printf '\n200' ;;
  *) printf '\n404' ;;
esac
"#, cfg = cfg.display()));
    root
}

#[test]
fn sync_a_pause_not_by_pocket_ui_is_shown_x_resumes_both_folders_and_b_leaves() {
    // The line under the list wraps: its words, one space apart.
    let words = |f: &Frame| f.text().split_whitespace().collect::<Vec<_>>().join(" ");
    for profile in [RG35XX_PLUS, MINI_V2] {
        let card = Card::new(&profile);
        let root = paused_syncthing(&card);
        let mut ui = Ui::start(&card, &profile, true, 1, &[("POCKETUI_SYNC_ROOT", root.to_str().unwrap())]);
        ui.settled(&["start"]).unwrap();
        open_category(&mut ui, "Connections");
        let list = select_named(&mut ui, "Syncthing");
        ui.settled(&["a"]).unwrap();
        // The poller reads Syncthing on a thread: wait for its first report, not a fixed time. On the paused row: with the
        // Brick's millimetres on the Plus (`type_scale::density_for`) the list scrolls, and its last row starts below.
        let until = Instant::now() + Duration::from_secs(20);
        let mut f = select_named(&mut ui, "GameCube & Wii saves");
        while !f.text().contains("Paused") && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
            f = ui.settled(&[]).unwrap();
        }
        assert!(f.text().contains("Paused"), "{}: the paused row says so:\n{}", profile.name, f.text());
        // A row with nothing paused offers no Resume; the paused one does, and says it covers both folders.
        let saves = select_named(&mut ui, "Saves");
        assert!(!saves.names_hint("x"), "{}: nothing paused, no X: {:?}", profile.name, saves.hints);
        let paused = select_named(&mut ui, "GameCube & Wii saves");
        assert!(paused.hints.iter().any(|(k, w)| k == "X" && w == "Resume"), "{}: {:?}", profile.name, paused.hints);
        assert!(words(&paused).contains("Paused, not by pocket-ui. X resumes both folders"), "{}:\n{}", profile.name, paused.text());
        assert!(paused.names_hint("a"), "{}: the share switch stays", profile.name);
        // X: both folders resumed, and the page says so.
        let until = Instant::now() + Duration::from_secs(20);
        let mut f = ui.settled(&["x"]).unwrap();
        while !words(&f).contains("Both folders resumed") && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
            f = ui.settled(&[]).unwrap();
        }
        assert!(words(&f).contains("Both folders resumed. Syncing again"), "{}:\n{}", profile.name, f.text());
        assert!(!f.names_hint("x"), "{}: nothing left to resume: {:?}", profile.name, f.hints);
        let asked = std::fs::read_to_string(card.path().join("bin/resumed.log")).unwrap_or_default();
        assert_eq!(asked, "pocket-gc-cards\npocket-wii-saves\n", "{}", profile.name);
        // B leaves to Connections, on the Sync row.
        let back = ui.settled(&["b"]).unwrap();
        assert_eq!(back.at, list.at, "{}: B leaves Sync", profile.name);
        assert!(back.same_row(&list), "{}: back on the Sync row", profile.name);
    }
}

/// The existing Ports store's optional runtime must remain readable before any game is installed.
#[test]
fn portmaster_runtime_offer_states_fit_barlow_retro_dark_light_and_large_de_es() {
    #[cfg(feature = "brick")]
    let profile = Profile { name: "portmaster-brick", text_size: "large", ..BRICK };
    #[cfg(not(feature = "brick"))]
    let profile = Profile { name: "portmaster-1024", text_size: "large", ..RG_DS_PLUS };
    let card = Card::new(&profile);
    let boxes = card.path().join("portmaster.boxes");
    for appearance in ["dark", "light"] {
        for font in ["barlow", "retro"] {
            for lang in ["de", "es"] {
                for suffix in ["", "-checking", "-update", "-offline", "-download", "-error"] {
                    let state = format!("setup:ports-get{suffix}");
                    let name = state.replace(':', "-");
                    let data = card.path().join(format!("data-{name}"));
                    std::fs::create_dir_all(&data).unwrap();
                    std::fs::write(data.join("settings.json"), format!(r#"{{"onboarded":true,"appearance":"{appearance}","motion":"off","art":"off"}}"#)).unwrap();
                    let at = format!("{state} {appearance} {font} large {lang}");
                    let (frame, png) = rc03_snapshot(&card, profile, &state, &[
                        ("POCKETUI_LANG", lang), ("POCKETUI_FONT", font), ("POCKETUI_TEXT_SIZE", "large"),
                        ("POCKETUI_SNAPSHOT_SIZE", "1024x768"), ("POCKETUI_TEXT_BOXES", boxes.to_str().unwrap()),
                    ]);
                    if let Some(output) = std::env::var_os("POCKETUI_PORTMASTER_SHOTS") {
                        let output = PathBuf::from(output);
                        std::fs::create_dir_all(&output).unwrap();
                        std::fs::copy(&png, output.join(format!("{name}-{appearance}-{font}-{lang}.png"))).unwrap();
                    }
                    let faults = std::fs::read_to_string(&boxes).unwrap();
                    assert!(faults.trim().is_empty(), "{at}: unreadable text: {faults}");
                    let text = frame.text().split_whitespace().collect::<Vec<_>>().join(" ");
                    assert!(text.contains("PortMaster"), "{at}: the offer must name its download: {text}");
                    assert!(frame.names_hint("b"), "{at}: every state offers Back: {text}");
                    match suffix {
                        "" => assert!(text.contains("300 MB"), "{at}: show the one-time size: {text}"),
                        "-update" => assert!(text.contains(if lang == "de" { "aktualisieren" } else { "Actualizar" }), "{at}: {text}"),
                        "-offline" => {
                            assert!(text.contains(if lang == "de" { "WLAN" } else { "wifi" }), "{at}: explain offline: {text}");
                            assert!(!frame.names_hint("a"), "{at}: no offline download action");
                        }
                        "-download" => assert!(text.contains("70 / 300 MB"), "{at}: real byte progress: {text}"),
                        "-error" => assert!(text.contains(if lang == "de" { "Platz" } else { "espacio" }), "{at}: keep the failure reason: {text}"),
                        _ => assert!(!frame.names_hint("a"), "{at}: checking cannot download yet"),
                    }
                }
            }
        }
    }
}

#[test]
fn portmaster_runtime_offer_states_return_to_extras_and_reopen_ports() {
    #[cfg(feature = "brick")]
    let profile = BRICK;
    #[cfg(not(feature = "brick"))]
    let profile = RG_DS_PLUS;
    let card = Card::new(&profile);
    let env = [("POCKETUI_TEXT_SIZE", "large")];
    for suffix in ["", "-checking", "-update", "-offline", "-download", "-error"] {
        let state = format!("setup:ports-get{suffix}");
        let (before, _) = rc03_snapshot(&card, profile, &state, &env);
        assert!(before.names_hint("b"), "{state} names its way back");
        let (back, _) = rc03_snapshot(&card, profile, &format!("{state}:b"), &env);
        assert!(back.text().contains("Box art & downloads"), "{state}: B paints Box art & downloads: {}", back.text());
        assert!(back.strings.iter().any(|(_, text)| text == "PortMaster games"), "{state}: B keeps the complete PortMaster row label readable: {}", back.text());
        let (again, _) = rc03_snapshot(&card, profile, &format!("{state}:ba"), &env);
        assert!(again.text().contains("PortMaster games"), "{state}: reopening paints Ports: {}", again.text());
        assert!(again.names_hint("b"), "{state}: the reopened page still offers a way back");
    }
}

/// The Brick's power button (08.11.): Settings › System › Sleep & power › Short press is reached with the D-pad on a fresh card,
/// reads Sleep (the Brick's default from 0.4, also where no sleep.json is), Right makes it Screen off (a Change hint), and
/// that choice is kept on its own key; B goes back. In English at Normal and in Spanish at Large in Retro.
#[cfg(feature = "brick")]
#[test]
fn bricks_short_press_sleeps_by_default_and_screen_off_is_kept() {
    for (lang, size, retro, system, sleep_row, row, screen_off, sleep) in [
        ("en", "normal", None, "System", "Sleep", "Short press", "Screen off", "Sleep"),
        ("es", "large", Some("cocoa"), "Sistema", "Suspensión", "Pulsación corta", "Pantalla apagada", "Suspender"),
    ] {
        let profile = Profile { text_size: size, ..BRICK };
        let card = Card::new(&profile);
        let mut env = vec![("POCKETUI_LANG", lang)];
        if let Some(r) = retro { env.push(("POCKETUI_RETRO", r)); }
        let mut ui = Ui::start(&card, &profile, true, 1, &env);
        ui.settled(&["start"]).unwrap();
        open_category(&mut ui, "System");
        let _ = system;
        let mut f = ui.settled(&[]).unwrap();
        for _ in 0..MAX_WALK {
            if f.focused().is_some_and(|name| name.starts_with(sleep_row)) { break; }
            f = ui.settled(&["down"]).unwrap();
        }
        assert!(f.focused().is_some_and(|name| name.starts_with(sleep_row)), "{lang}: Sleep & power offered:\n{}", f.text());
        let mut f = ui.settled(&["a"]).unwrap();
        for _ in 0..MAX_WALK {
            if f.focused().is_some_and(|name| name.starts_with(row)) { break; }
            f = ui.settled(&["down"]).unwrap();
        }
        assert!(f.focused().is_some_and(|name| name.starts_with(row)), "{lang}: {row} reachable:\n{}", f.text());
        // The value is its own line (the arrows are buttons of their own); "Screen off after" is another row.
        let value = |f: &Frame, v: &str| f.text().lines().any(|l| l == v);
        assert!(value(&f, sleep) && !value(&f, screen_off), "{lang}: the default:\n{}", f.text());
        assert!(f.hints.len() >= 3, "{lang}: the row can be changed: {:?}", f.hints);
        let f = ui.settled(&["right"]).unwrap();
        assert!(value(&f, screen_off) && !value(&f, sleep), "{lang}: Right chose Screen off:\n{}", f.text());
        let f = ui.settled(&["b"]).unwrap();
        assert!(!f.text().contains(row), "{lang}: B went back:\n{}", f.text());
        let kept = std::fs::read_to_string(card.path().join("run-1/data/sleep.json")).unwrap();
        assert!(kept.split_whitespace().collect::<String>().contains(r#""power_button":"screen_off""#), "{lang}: {kept}");
    }
}

/// Both shortcut rows must be reachable from Settings and keep a changed action after restart.
#[cfg(feature = "brick")]
#[test]
fn bricks_fkeys_are_reachable_changeable_and_kept_after_restart() {
    let card = Card::new(&BRICK);
    let mut ui = Ui::start(&card, &BRICK, true, 1, &[]);
    ui.settled(&["start"]).unwrap();
    open_category(&mut ui, "Controls");
    let mut frame = open_named(&mut ui, "Lights & buttons");
    for (row, wanted) in [("F1 button", "Quick load"), ("F2 button", "Fast-forward")] {
        for _ in 0..MAX_WALK {
            if frame.focused().is_some_and(|s| s.starts_with(row)) { break; }
            frame = ui.settled(&["down"]).unwrap();
        }
        assert!(frame.focused().is_some_and(|s| s.starts_with(row)), "{row}: {}", frame.text());
        frame = ui.settled(&["right"]).unwrap();
        assert!(frame.text().lines().any(|s| s == wanted), "{row} must show its new action: {}", frame.text());
    }
    let saved = card.path().join("run-1/data/brick-keys.json");
    let keys: serde_json::Value = serde_json::from_slice(&std::fs::read(&saved).unwrap()).unwrap();
    assert_eq!(keys["f1"], "load");
    assert_eq!(keys["f2"], "fast_forward");
    drop(ui);
    std::fs::copy(saved, card.path().join("template-data/brick-keys.json")).unwrap();
    let mut ui = Ui::start(&card, &BRICK, true, 2, &[]);
    ui.settled(&["start"]).unwrap();
    open_category(&mut ui, "Controls");
    let frame = open_named(&mut ui, "Lights & buttons");
    assert!(frame.text().lines().any(|s| s == "Quick load"), "F1 action after restart: {}", frame.text());
    assert!(frame.text().lines().any(|s| s == "Fast-forward"), "F2 action after restart: {}", frame.text());
}

/// F1 on Settings opens Settings from the shelf at once and B comes back; F2 on Brightness shows the new level.
#[cfg(feature = "brick")]
#[test]
fn bricks_fkeys_open_settings_and_step_the_brightness() {
    let card = Card::new(&BRICK);
    std::fs::write(card.path().join("template-data/brick-keys.json"), r#"{"f1":"settings","f2":"brightness"}"#).unwrap();
    let mut ui = Ui::start(&card, &BRICK, true, 1, &[]);
    let shelf = ui.settled(&[]).unwrap();
    assert!(!shelf.text().lines().any(|s| s == "Settings"), "starts on the shelf:\n{}", shelf.text());
    let settings = ui.settled(&["start"]).unwrap();
    ui.settled(&["b"]).unwrap();
    let by_key = ui.settled(&["f1"]).unwrap();
    assert_eq!((by_key.focused(), by_key.text()), (settings.focused(), settings.text()), "F1 opens what START opens");
    let back = ui.settled(&["b"]).unwrap();
    assert_eq!(back.focused(), shelf.focused(), "B goes back to the shelf:\n{}", back.text());
    // The first press reads the level off the UI thread: its bar comes a frame later.
    let mut last = String::new();
    for press in ["first", "second"] {
        let mut frame = ui.press(&["f2"]).unwrap();
        let until = Instant::now() + test_clock::timeout(Duration::from_secs(5));
        last = loop {
            if let Some(level) = frame.text().lines().find(|l| l.ends_with('%') && **l != last) {
                break level.to_string();
            }
            assert!(Instant::now() < until, "the {press} press shows no new level (before: {last:?}):\n{}", frame.text());
            frame = ui.press(&[]).unwrap();
        };
    }
}

#[cfg(feature = "brick")]
#[test]
fn bricks_fn_switch_cycles_modes_saves_and_persists_after_restart() {
    let card = Card::new(&BRICK);
    let mut ui = Ui::start(&card, &BRICK, true, 1, &[]);
    ui.settled(&["start"]).unwrap();
    open_category(&mut ui, "Controls");
    let mut frame = open_named(&mut ui, "Lights & buttons");
    for _ in 0..MAX_WALK {
        if frame.focused().is_some_and(|s| s.starts_with("FN switch")) { break; }
        frame = ui.settled(&["down"]).unwrap();
    }
    assert!(frame.focused().is_some_and(|s| s.starts_with("FN switch")), "FN switch row missing: {}", frame.text());
    assert!(frame.text().lines().any(|s| s == "Mute"), "default FN switch is Mute: {}", frame.text());
    for (wanted_label, wanted_file) in [
        ("Fast-forward", "fast_forward"),
        ("Night light", "night_light"),
        ("LEDs off", "leds_off"),
        ("Nothing", "nothing"),
        ("Mute", "mute"),
        ("Night light", "night_light"),
    ] {
        // Step right once except when jumping from Mute to Night light (2 steps).
        if wanted_label == "Night light" && wanted_file == "night_light" && frame.text().lines().any(|s| s == "Mute") {
            frame = ui.settled(&["right"]).unwrap();
        }
        frame = ui.settled(&["right"]).unwrap();
        assert!(frame.text().lines().any(|s| s == wanted_label), "expected {wanted_label}: {}", frame.text());
        let saved = std::fs::read_to_string(card.path().join("run-1/data/brick-slider")).unwrap();
        assert_eq!(saved.trim(), wanted_file);
    }
    drop(ui);
    std::fs::copy(card.path().join("run-1/data/brick-slider"), card.path().join("template-data/brick-slider")).unwrap();
    let mut ui = Ui::start(&card, &BRICK, true, 2, &[]);
    ui.settled(&["start"]).unwrap();
    open_category(&mut ui, "Controls");
    let frame = open_named(&mut ui, "Lights & buttons");
    assert!(frame.text().lines().any(|s| s == "Night light"), "FN switch mode after restart: {}", frame.text());
}
/// Launching asks for a response paint even without a window. That paint must
/// not replace the explicitly captured input's feedback while its reader waits.
#[test]
fn launch_response_preserves_the_requested_frames_sound() {
    let card = Card::new(&RG35XX_PLUS);
    for run in 1..=5 {
        let mut ui = Ui::start(&card, &RG35XX_PLUS, true, run, &[("POCKETUI_TEST_PREPARE_MS", "100")]);
        if ui.settled(&[]).unwrap().at == "shelf:Home" {
            ui.settled(&["a"]).unwrap();
        }
        ui.capture_delay = Duration::from_millis(50);
        let frame = ui.press(&["a"]).unwrap();
        assert!(frame.feedback.as_ref().is_some_and(|s| s.contains("sound:")),
            "the requested launch frame retains its button sound despite an automatic response paint: {frame:?}");
    }
}

// ---- Ports & apps: Android games in Android's handheld view ----------------------------------------------------------

/// Android's list as `AppDrawer.list` writes it (`POCKETUI_ANDROID_APPS` stands in for it): a mail app, a game Android files
/// under games, a game it doesn't.
const ANDROID_APPS: &str = r#"[{"package":"com.example.mail","label":"Mail"},{"package":"com.example.racer","label":"Pixel Racer","game":true},{"package":"com.example.tower","label":"Tower Quest"}]"#;
/// The same apps with none Android files under games, and an emulator app it does (RetroArch: it plays other games).
const ANDROID_APPS_NO_GAME: &str = r#"[{"package":"com.example.mail","label":"Mail"},{"package":"com.example.racer","label":"Pixel Racer"},{"package":"com.retroarch.aarch64","label":"RetroArch","game":true}]"#;

/// The card of Android's handheld view with the Android games' system in es_systems.cfg (as `app_android.rs` writes it) for the
/// first run's data folder, and a Mobile view's launcher.json with other choices in it.
fn android_games_card() -> Card {
    let card = Card::new(&ANDROID_ODIN);
    // These journeys walk the Shelf Home carousel (`home_system` steps Left/Right across console cards).
    std::fs::write(
        card.path().join("template-data/settings.json"),
        r#"{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","motion":"off","art":"off","language":"en"}"#,
    ).unwrap();
    let es = card.path().join("es_systems.cfg");
    let data = card.path().join("run-1/data");
    std::fs::create_dir_all(&data).unwrap();
    let cfg = pocket_ui::android_games::with_es_entry(&std::fs::read_to_string(&es).unwrap(), &data.join(pocket_ui::android_games::FOLDER));
    std::fs::write(&es, cfg).unwrap();
    std::fs::write(data.join("launcher.json"), r#"{"light":true,"plays_with":{"psp":"org.ppsspp.ppsspp"}}"#).unwrap();
    card
}

/// Right on Home until the system card named `name` is in front (its name is the card's first line).
fn home_system(ui: &mut Ui, name: &str) -> Option<Frame> {
    let mut f = ui.settled(&[]).unwrap();
    for _ in 0..12 {
        let g = ui.settled(&["left"]).unwrap();
        if g.same(&f) {
            break;
        }
        f = g;
    }
    let mut seen = Vec::new();
    for _ in 0..12 {
        if f.text().lines().next() == Some(name) {
            return Some(f);
        }
        seen.push(f.text().lines().take(3).collect::<Vec<_>>().join(" / "));
        f = ui.settled(&["right"]).unwrap();
    }
    eprintln!("no {name} on Home: {seen:#?}");
    None
}

/// `home_system` until Android's first answer has put the shelf there (it comes on a thread after the first frame).
fn home_system_soon(ui: &mut Ui, name: &str) -> Option<Frame> {
    for _ in 0..20 {
        if let Some(f) = home_system(ui, name) {
            return Some(f);
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    None
}

/// 17.11.2026: "can we add Android games?"; 06.12.2026: ports and recompilations as Android apps stood only in Android's own
/// app list. The journey on the pad: a game Android files under games stands on Ports & apps by itself, Settings › Games ›
/// Ports & apps lists Android's apps by name, A puts another app there (into the Mobile view's launcher.json, the rest of it
/// kept) and takes the game off (remembered as off), A on the shelf starts the game as Android's app (no emulator of ours),
/// and when it ends the shelf is where it was and the game is in Recent games.
#[test]
fn an_android_game_stands_on_ports_and_apps_starts_its_app_after_the_scene_and_comes_back() {
    let card = android_games_card();
    let data = card.path().join("run-1/data");
    let mut ui = Ui::start(&card, &ANDROID_ODIN, true, 1, &[(pocket_ui::android_games::APPS_ENV, ANDROID_APPS)]);
    // A game that ends by itself at once: Android's app closed and the view is back.
    executable(&card.path().join("run-1/run-game"), "#!/bin/sh\nprintf '%s\\n' \"$1\" > \"$0.started.tmp\" && mv \"$0.started.tmp\" \"$0.started\"\nsleep 0.3\n");
    let shelf = home_system_soon(&mut ui, "Ports & apps").unwrap_or_else(|| panic!("a game Android files under games: Ports & apps on Home by itself:\n{}", ui.log()));
    assert!(shelf.text().contains("1 game"), "{}", shelf.text());
    ui.settled(&["start"]).unwrap();
    open_category(&mut ui, "Games");
    let row = select_named(&mut ui, "Ports & apps");
    assert!(row.text().contains("1 game"), "the row counts the game:\n{}", row.text());
    let page = ui.settled(&["a"]).unwrap();
    assert_eq!(page.at, "settings:Android games");
    assert!(page.text().contains("Installed games appear on the shelf by themselves."), "the page says how apps get there:\n{}", page.text());
    assert_eq!(walk_rows(&mut ui, &page), ["Mail", "Pixel Racer", "Tower Quest"], "Android's apps by name");
    let tower = select_named(&mut ui, "Tower Quest");
    assert!(tower.names_hint("a") && tower.names_hint("b"), "A and B hinted: {:?}", tower.hints);
    let marked = ui.settled(&["a"]).unwrap();
    assert!(marked.text().matches("On the shelf").count() == 2, "A put it on the shelf beside the game:\n{}", marked.text());
    select_named(&mut ui, "Pixel Racer");
    let off = ui.settled(&["a"]).unwrap();
    assert!(off.text().contains("Taken off") && off.text().matches("On the shelf").count() == 1, "A took the game off:\n{}", off.text());
    let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(data.join("launcher.json")).unwrap()).unwrap();
    assert_eq!(json["android_games"]["com.example.tower"], "Tower Quest", "the Mobile view's list: {json}");
    assert_eq!(json[pocket_ui::android_games::OFF_KEY], serde_json::json!(["com.example.racer"]), "taken off, remembered: {json}");
    assert_eq!((&json["light"], &json["plays_with"]["psp"]), (&serde_json::json!(true), &serde_json::json!("org.ppsspp.ppsspp")), "the rest of launcher.json stays");
    let list = ui.settled(&["b"]).unwrap();
    assert_eq!(list.focused().as_deref(), Some("Ports & apps"), "B back to its row");
    assert!(list.text().contains("1 game"), "the row counts it:\n{}", list.text());
    ui.settled(&["b"]).unwrap();
    let shelf = home_system_soon(&mut ui, "Ports & apps").unwrap_or_else(|| panic!("Ports & apps on Home:\n{}", ui.log()));
    assert!(!shelf.text().contains("android-app"), "Runs on names Android, not an id (Mini V2 18.11.):\n{}", shelf.text());
    let games = ui.settled(&["a"]).unwrap();
    assert!(games.text().contains("Tower Quest") && !games.text().contains("Pixel Racer"), "the shelf has the app put there, not the one taken off:\n{}", games.text());
    let started = card.path().join("run-1/run-game.started");
    ui.press(&["a"]).unwrap();
    ui.wait(|| std::fs::read_to_string(&started).is_ok_and(|s| s.contains('\n')), "A starts the game").unwrap();
    let said = std::fs::read_to_string(&started).unwrap();
    assert!(said.lines().next().unwrap_or_default().ends_with("com.example.tower.app"), "its file: {said}");
    // (The start's scene and its hold: `user_journeys::a_ports_and_apps_game_starts_after_the_insert_scene`; this card has
    // Motion off.)
    let log = std::fs::read_to_string(ui.run.join("ui.log")).unwrap();
    let launch = log.lines().find(|l| l.starts_with("launch android ")).unwrap_or_else(|| panic!("a launch line:\n{}", ui.log()));
    assert!(launch.contains("(emulator android-app, core )"), "Android starts it, no emulator of ours: {launch}");
    let mut back = ui.settled(&[]).unwrap();
    for _ in 0..60 {
        if back.at == games.at && back.focused() == games.focused() { break; }
        std::thread::sleep(Duration::from_millis(100));
        back = ui.settled(&[]).unwrap();
    }
    assert_eq!(back.at, games.at, "back where it was: {}", ui.log());
    assert!(back.text().contains("Tower Quest") && back.focused() == games.focused(), "on the same game:\n{}", back.text());
    let recents = std::fs::read_to_string(data.join("recents.json")).unwrap_or_default();
    assert!(recents.contains("com.example.tower.app"), "the game is in Recent games (Continue): {recents}");
}

/// Players who don't use it see nothing new: no app Android files under games (an emulator it does is no game of the shelf),
/// no Ports & apps on Home.
#[test]
fn without_a_game_app_there_is_no_ports_and_apps_shelf() {
    let card = android_games_card();
    let mut ui = Ui::start(&card, &ANDROID_ODIN, true, 1, &[(pocket_ui::android_games::APPS_ENV, ANDROID_APPS_NO_GAME)]);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(home_system(&mut ui, "Ports & apps").is_none(), "no game app: no shelf:\n{}", ui.log());
    assert!(!card.path().join("run-1/data").join(pocket_ui::android_games::FOLDER).join("com.retroarch.aarch64.app").exists(), "no emulator on it");
    // Android's list was read (not just late): the page lists the emulator, which Android files under games, off the shelf.
    ui.settled(&["start"]).unwrap();
    open_category(&mut ui, "Games");
    select_named(&mut ui, "Ports & apps");
    let page = ui.settled(&["a"]).unwrap();
    let mut page = page;
    for _ in 0..20 {
        if page.text().contains("RetroArch") { break; }
        std::thread::sleep(Duration::from_millis(150));
        page = ui.settled(&[]).unwrap();
    }
    assert!(page.text().contains("RetroArch") && !page.text().contains("On the shelf"), "the emulator is listed, not on the shelf:\n{}", page.text());
    assert!(page.text().contains("Nothing on the shelf yet."), "{}", page.text());
}

/// The page in every language on the pad: its row in Games, the line that says how apps get on the shelf while none is there,
/// every app reached with Down and round again, A on one says it is on the shelf, B back to the row. Without any app Android
/// lists, the page says so and A offers nothing.
#[test]
fn the_ports_and_apps_page_by_the_pad_in_every_language_and_its_empty_states() {
    let languages = [
        ("en", "Ports & apps", "Nothing on the shelf yet.", "On the shelf", "Android lists no other apps"),
        ("de", "Ports & apps", "Noch nichts im Regal.", "Im Regal", "Android zeigt keine anderen Apps"),
        ("es", "Ports & apps", "Aún no hay nada en el estante.", "En el estante", "Android no muestra otras apps"),
        ("fr", "Ports & apps", "Rien sur l'étagère pour l'instant.", "Sur l'étagère", "Android ne montre aucune autre app"),
        ("it", "Ports & apps", "Ancora niente sullo scaffale.", "Sullo scaffale", "Android non mostra altre app"),
        ("pt", "Ports & apps", "Ainda não há nada na estante.", "Na estante", "O Android não mostra outros apps"),
    ];
    for (lang, row, empty, on, no_apps) in languages {
        for apps in [ANDROID_APPS_NO_GAME, "[]"] {
            let card = android_games_card();
            let mut ui = Ui::start(&card, &ANDROID_ODIN, true, 1, &[("POCKETUI_LANG", lang), (pocket_ui::android_games::APPS_ENV, apps)]);
            ui.settled(&["start"]).unwrap();
            open_category(&mut ui, "Games");
            let list = select_named(&mut ui, row);
            let page = ui.settled(&["a"]).unwrap();
            assert_eq!(page.at, "settings:Android games", "{lang}: A on {row} opens the page");
            if apps == "[]" {
                assert!(page.text().contains(no_apps), "{lang}: no apps, and what to do:\n{}", page.text());
                assert!(!page.names_hint("a") && page.names_hint("b"), "{lang}: only B: {:?}", page.hints);
            } else {
                assert!(page.text().contains(empty), "{lang}: nothing on the shelf yet, and how:\n{}", page.text());
                assert_eq!(walk_rows(&mut ui, &page).len(), 3, "{lang}: every app by the pad");
                let marked = ui.settled(&["a"]).unwrap();
                assert!(marked.text().contains(on), "{lang}: A put it on the shelf:\n{}", marked.text());
                assert!(!marked.text().contains(empty), "{lang}: the empty line is gone:\n{}", marked.text());
            }
            let back = ui.settled(&["b"]).unwrap();
            assert!(back.at == list.at && back.same_row(&list), "{lang}: B back to the {row} row");
        }
    }
}

/// What `Extras.status` says on a plain Android 14 handheld: nothing given, Shizuku not installed.
const EXTRAS_PLAIN: &str = r#"{"sdk":34,"package":"xyz.pocketui.app","secure":false,"shizuku":"missing","root":"","watch":false,"switches":{"heads_up":"off","animations":"off","awake":"off","bars":""}}"#;

/// Settings → System → Android extras on the pad in every language (26.11.2026, opt-in extras): its row in System, the level
/// Standard, Shizuku's first step with the code, every row by Down and round again, a switch without the grant says what it
/// needs and A changes nothing, B back to the row. With the grant the same switch is Off and A asks Android. Linux has no row.
#[test]
fn the_android_extras_page_by_the_pad_in_every_language() {
    let languages = [
        ("en", "Android extras", "Standard", "1. Get Shizuku", "Needs the grant", "Off"),
        ("de", "Android-Extras", "Standard", "1. Shizuku holen", "Braucht die Freigabe", "Aus"),
        ("es", "Extras de Android", "Estándar", "1. Obtén Shizuku", "Necesita el permiso", "Desactivado"),
        ("fr", "Extras Android", "Standard", "1. Obtiens Shizuku", "Autorisation requise", "Désactivé"),
        ("it", "Extra di Android", "Standard", "1. Scarica Shizuku", "Serve il permesso", "Spento"),
        ("pt", "Extras do Android", "Padrão", "1. Baixe o Shizuku", "Precisa da permissão", "Desligado"),
    ];
    for (lang, row, standard, step, needs, _off) in languages {
        let card = Card::new(&ANDROID_ODIN);
        let mut ui = Ui::start(&card, &ANDROID_ODIN, true, 1, &[("POCKETUI_LANG", lang), (pocket_ui::android_extras::STATUS_ENV, EXTRAS_PLAIN)]);
        ui.settled(&["start"]).unwrap();
        open_category(&mut ui, "System");
        let list = select_named(&mut ui, row);
        let page = ui.settled(&["a"]).unwrap();
        assert_eq!(page.at, "settings:Android extras", "{lang}: A on {row} opens the page");
        let page = ui.settled(&[]).unwrap();
        assert!(page.text().contains(standard), "{lang}: the level:\n{}", page.text());
        assert_eq!(walk_rows(&mut ui, &page).len(), 8, "{lang}: every row by the pad (no bars row on Android 14)");
        let shizuku = ui.settled(&["down"]).unwrap();
        assert!(shizuku.text().contains(step), "{lang}: Shizuku's first step under the list:\n{}", shizuku.text());
        assert!(shizuku.names_hint("a"), "{lang}: A gets Shizuku: {:?}", shizuku.hints);
        let mut f = shizuku;
        for _ in 0..4 {
            f = ui.settled(&["down"]).unwrap();
        }
        assert!(f.text().contains(needs), "{lang}: No pop-up notifications without the grant:\n{}", f.text());
        assert!(!f.names_hint("a"), "{lang}: no A where A changes nothing: {:?}", f.hints);
        let same = ui.settled(&["a"]).unwrap();
        assert!(same.at == f.at && same.text().contains(needs), "{lang}: A changed nothing:\n{}", same.text());
        let back = ui.settled(&["b"]).unwrap();
        assert!(back.at == list.at && back.same_row(&list), "{lang}: B back to the {row} row");
    }
    // With the grant the switches are Off and A is offered (the press goes to Android, which the desktop isn't).
    let granted = EXTRAS_PLAIN.replace(r#""secure":false"#, r#""secure":true"#);
    let card = Card::new(&ANDROID_ODIN);
    let mut ui = Ui::start(&card, &ANDROID_ODIN, true, 1, &[(pocket_ui::android_extras::STATUS_ENV, granted.as_str())]);
    ui.settled(&["start"]).unwrap();
    open_category(&mut ui, "System");
    select_named(&mut ui, "Android extras");
    ui.settled(&["a"]).unwrap();
    let level = ui.settled(&[]).unwrap();
    assert!(level.text().contains("ADB grant"), "the level with the grant:\n{}", level.text());
    let row = select_named(&mut ui, "No pop-up notifications");
    assert!(row.text().contains(languages[0].5) && row.names_hint("a"), "with the grant: Off and A:\n{}", row.text());
    // Linux: no such row (neither in System nor in System › Advanced).
    let card = Card::new(&RG35XX_PLUS);
    let mut ui = Ui::start(&card, &RG35XX_PLUS, true, 1, &[]);
    ui.settled(&["start"]).unwrap();
    let system = open_category(&mut ui, "System");
    assert!(!walk_rows(&mut ui, &system).iter().any(|r| r == "Android extras"), "no Android extras on Linux");
    let adv = open_named(&mut ui, "Advanced");
    assert!(!walk_rows(&mut ui, &adv).iter().any(|r| r == "Android extras"), "no Android extras in Advanced on Linux");
}

/// Settings → Games → RomM on the pad in every language, at 640x480 (the smallest screen) and in Android's handheld view:
/// its row sits near the top of Games (right after Shelf space), what it says while nothing is paired, its three rows by
/// Down and round again, A on Server opens the keyboard with its heading, B leaves the keyboard, then the page, back on
/// the RomM row in Games.
#[test]
fn the_romm_page_by_the_pad_in_every_language() {
    let languages = [
        ("en", "Not paired", "RomM server", "Pair with QR code"),
        ("de", "Nicht gekoppelt", "RomM-Server", "Mit QR-Code koppeln"),
        ("es", "Sin vincular", "Servidor de RomM", "Vincular con código QR"),
        ("fr", "Non associé", "Serveur RomM", "Associer par QR code"),
        ("it", "Non associato", "Server RomM", "Associa con QR code"),
        ("pt", "Não pareado", "Servidor RomM", "Parear com QR code"),
    ];
    for (profile, langs) in [(&RG35XX_PLUS, &languages[..]), (&ANDROID_ODIN, &languages[..1])] {
        for (lang, unpaired, heading, qr) in langs {
            let card = Card::new(profile);
            let mut ui = Ui::start(&card, profile, true, 1, &[("POCKETUI_LANG", lang)]);
            ui.settled(&["start"]).unwrap();
            open_category(&mut ui, "Games");
            let list = select_named(&mut ui, "RomM");
            let page = ui.settled(&["a"]).unwrap();
            assert_eq!(page.at, "settings:Romm", "{lang}: A on RomM opens the page");
            assert!(page.text().contains(unpaired), "{lang}: says it is not paired:\n{}", page.text());
            let rows = walk_rows(&mut ui, &page);
            assert_eq!(rows.len(), 3, "{lang}: Server and both ways to pair by the pad: {rows:?}");
            assert!(rows.iter().any(|r| r == qr), "{lang}: {qr} is a row: {rows:?}");
            assert!(page.names_hint("a") && page.names_hint("b"), "{lang}: A and B in the bar: {:?}", page.hints);
            let typing = ui.settled(&["a"]).unwrap();
            assert!(typing.text().contains(heading), "{lang}: A on Server opens the keyboard:\n{}", typing.text());
            let back = ui.settled(&["b"]).unwrap();
            assert!(back.text().contains(unpaired), "{lang}: B on an empty field leaves the keyboard:\n{}", back.text());
            let out = ui.settled(&["b"]).unwrap();
            assert!(out.at == list.at && out.same_row(&list), "{lang}: B back to the RomM row in Games: {}", out.at);
        }
    }
}

/// START -> X opens Shortcuts consistently from any Settings category list or Advanced, and B returns to the exact
/// opening row on both Linux and Android.
#[test]
fn start_then_x_opens_shortcuts_and_b_returns_to_exact_opening_row() {
    for (profile, expected_pause) in [(&RG35XX_PLUS, "MENU"), (&ANDROID_ODIN, "BACK")] {
        let card = Card::new(profile);
        let mut ui = Ui::start(&card, profile, true, 1, &[]);
        let look = ui.settled(&["start"]).unwrap();
        assert!(look.names_hint("x"), "{}: Settings list hints X for Shortcuts: {:?}", profile.name, look.hints);
        let theme = select_named(&mut ui, "Theme");
        let sc = ui.settled(&["x"]).unwrap();
        assert_eq!(sc.at, "settings:Shortcuts", "{}: START -> X opens Shortcuts", profile.name);
        let sc_words = sc.text().split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(sc_words.contains("Shortcuts") && sc_words.contains(expected_pause), "{}: {sc_words}", profile.name);
        assert!(sc_words.contains("Open Settings. Press X there for Shortcuts"), "{}: {sc_words}", profile.name);
        let back = ui.settled(&["b"]).unwrap();
        assert_eq!(back.at, theme.at, "{}: B returns to Look", profile.name);
        assert_eq!(back.focused().as_deref(), Some("Theme"), "{}: B lands back on Theme", profile.name);

        // Also works inside System › Advanced and returns to the exact row there.
        open_category(&mut ui, "System");
        let adv = open_named(&mut ui, "Advanced");
        assert!(adv.names_hint("x"), "{}: Advanced hints X for Shortcuts: {:?}", profile.name, adv.hints);
        let boot = select_named(&mut ui, "Console boot screen");
        let sc_adv = ui.settled(&["x"]).unwrap();
        assert_eq!(sc_adv.at, "settings:Shortcuts", "{}: X in Advanced opens Shortcuts", profile.name);
        let back_adv = ui.settled(&["b"]).unwrap();
        assert_eq!(back_adv.at, boot.at, "{}: B returns to Advanced", profile.name);
        assert_eq!(back_adv.focused().as_deref(), Some("Console boot screen"), "{}: B lands back on Console boot screen", profile.name);
    }
}

/// Android puts Shelf space and RomM at the top of Games, exposes Hidden games directly under Games (never silently
/// behind System › Storage), and B returns cleanly to Games › Hidden games; Linux keeps System › Storage.
#[test]
fn android_hidden_games_lives_in_games_and_b_returns_to_its_row() {
    // Android: Games leads with Shelf space & RomM and contains Hidden games; System has no Storage.
    let card = Card::new(&ANDROID_ODIN);
    let mut ui = Ui::start(&card, &ANDROID_ODIN, true, 1, &[]);
    ui.settled(&["start"]).unwrap();
    let games = open_category(&mut ui, "Games");
    let rows = walk_rows(&mut ui, &games);
    assert_eq!(rows[..2], ["Shelf space", "RomM"], "Android Games starts with Shelf space and RomM: {rows:?}");
    assert!(rows.len() <= 10, "Android Games stays within the 10-row cap: {rows:?}");
    assert!(rows.iter().any(|r| r == "Hidden games"), "Android Games exposes Hidden games: {rows:?}");
    let hidden_row = select_named(&mut ui, "Hidden games");
    let page = ui.settled(&["a"]).unwrap();
    assert_eq!(page.at, "settings:Hidden games", "A opens Hidden games on Android: {}", page.at);
    let back = ui.settled(&["b"]).unwrap();
    assert_eq!(back.at, hidden_row.at, "B returns to Games");
    assert_eq!(back.focused().as_deref(), Some("Hidden games"), "B returns to the Hidden games row");
    let system = open_category(&mut ui, "System");
    let sys_rows = walk_rows(&mut ui, &system);
    assert!(!sys_rows.iter().any(|r| r == "Storage"), "Android System hides Linux Storage: {sys_rows:?}");

    // Linux: Games also leads with Shelf space & RomM, and System keeps Storage with B returning to Storage.
    let linux_card = Card::new(&RG35XX_PLUS);
    let mut lui = Ui::start(&linux_card, &RG35XX_PLUS, true, 1, &[]);
    lui.settled(&["start"]).unwrap();
    let lgames = open_category(&mut lui, "Games");
    let lrows = walk_rows(&mut lui, &lgames);
    assert_eq!(lrows[..2], ["Shelf space", "RomM"], "Linux Games starts with Shelf space and RomM: {lrows:?}");
    assert!(!lrows.iter().any(|r| r == "Hidden games"), "Linux keeps hidden games inside Storage: {lrows:?}");
    open_category(&mut lui, "System");
    let storage_row = select_named(&mut lui, "Storage");
    let spage = lui.settled(&["a"]).unwrap();
    assert_eq!(spage.at, "settings:Storage", "A opens Storage on Linux: {}", spage.at);
    let sback = lui.settled(&["b"]).unwrap();
    assert_eq!(sback.at, storage_row.at, "B returns to System");
    assert_eq!(sback.focused().as_deref(), Some("Storage"), "B returns to the Storage row");
}
