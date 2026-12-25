//! Shelf space in the Cabinet layout: console shelves show only their shelved games, empty consoles stay hidden
//! until a game comes out of the Crate, browsing starts cleanly at index 0 and reaches every shelved game without
//! getting stuck, the Crate opens and swaps cleanly from Cabinet, and switching layouts or returning from a game
//! keeps shelf membership consistent.

#[path = "common/executable.rs"]
mod fixture_executable;

use std::io::Write;
use std::os::fd::FromRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

include!("common/root.rs");

#[derive(Debug, Default)]
struct Record {
    where_at: Option<String>,
    list: Option<(usize, usize)>,
    /// Each touch row: x0, y0, x1, y1, row.
    hits: Vec<[i32; 5]>,
}

impl Record {
    fn of(text: &str) -> Self {
        let mut r = Self::default();
        for line in text.lines() {
            if let Some(w) = line.strip_prefix("@where\t") {
                r.where_at = Some(w.to_string());
            } else if let Some(rest) = line.strip_prefix("@hit\t") {
                let v: Vec<i32> = rest.split('\t').filter_map(|n| n.parse().ok()).collect();
                if let [x0, y0, x1, y1, i] = v[..] {
                    r.hits.push([x0, y0, x1, y1, i]);
                }
            } else if let Some(rest) = line.strip_prefix("@list\t") {
                let mut cols = rest.split('\t');
                if let (Some(a), Some(b)) = (cols.next(), cols.next()) {
                    if let (Ok(sel), Ok(len)) = (a.parse(), b.parse()) {
                        r.list = Some((sel, len));
                    }
                }
            }
        }
        r
    }
}

struct Stub {
    path: PathBuf,
    child: Child,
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
    let child = Command::new("python3")
        .args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), path.to_str().unwrap()])
        .spawn()
        .expect("python3 for scripts/wayland-stub.py");
    let stub = Stub { path, child };
    test_clock::wait_for(|| stub.path.exists(), Duration::from_secs(2), "Wayland stub listening");
    Some(stub)
}

struct CabinetDriver {
    tmp: PathBuf,
    _dir: tempfile::TempDir,
    _stub: Option<Stub>,
    child: Child,
    nav: PathBuf,
}

impl Drop for CabinetDriver {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl CabinetDriver {
    fn start(name: &str, prepare: impl FnOnce(&Path)) -> Self {
        let dir = tempfile::Builder::new().prefix(&format!("pocketui-cab-shelf-space-{name}-")).tempdir().unwrap();
        let tmp = dir.path().to_path_buf();
        let data = tmp.join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(
            data.join("settings.json"),
            r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"cabinet"}"#,
        )
        .unwrap();
        std::fs::write(
            data.join("curator.json"),
            r#"{"lens":false,"stickers":false,"history":false,"just_play":false}"#,
        )
        .unwrap();
        fixture_executable::publish(
            &tmp.join("run-game"),
            "#!/bin/sh\nprintf 'started\\n' > \"$0.started\"\nsleep 0.15\nexit 0\n",
        )
        .unwrap();
        std::fs::write(tmp.join("wakealarm"), "+3600").unwrap();

        prepare(&tmp);

        let stub = wayland(&tmp);
        let nav = tmp.join("nav.txt");
        let log = std::fs::File::create(tmp.join("ui.log")).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        cmd.args(["--test-driver", tmp.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1")
            .env("POCKETUI_LANG", "en")
            .env("POCKETUI_TEXT_SIZE", "normal")
            .env("POCKETUI_SNAPSHOT_SIZE", "1280x720")
            .env("POCKETUI_VISIBLE_TEXT", tmp.join("frame.txt"))
            .env("POCKETUI_NAV_PROBE", &nav)
            .env("POCKETUI_DATA", &data)
            .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
            .env("POCKETUI_RTC_ALARM", tmp.join("wakealarm"))
            .env("POCKETUI_SUSPEND_CMD", "false")
            .env("POCKETUI_POWEROFF_CMD", "false")
            .env("POCKETUI_NO_AUTOSUSPEND", "1")
            .env("POCKETUI_NO_HISTORY", "1")
            .env_remove("SWAYSOCK")
            .stdout(log.try_clone().unwrap())
            .stderr(log);
        if let Some(s) = &stub {
            cmd.env("WAYLAND_DISPLAY", &s.path);
        }
        unsafe {
            use std::os::unix::process::CommandExt;
            cmd.pre_exec(|| if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) });
        }
        let child = cmd.spawn().unwrap();
        let mut driver = Self { tmp, _dir: dir, _stub: stub, child, nav };
        driver.wait(|d| d.tmp.join("ui.in").exists());
        driver
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.tmp.join("ui.log")).unwrap_or_default()
    }

    fn wait(&mut self, mut condition: impl FnMut(&mut Self) -> bool) {
        let until = Instant::now() + test_clock::timeout(Duration::from_secs(30));
        while Instant::now() < until {
            if condition(self) {
                return;
            }
            if let Some(status) = self.child.try_wait().unwrap() {
                panic!("UI exited ({status}): {}", self.log());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if condition(self) {
            return;
        }
        panic!(
            "timed out; visible text:\n{}\nUI log:\n{}",
            std::fs::read_to_string(self.tmp.join("frame.txt")).unwrap_or_default(),
            self.log()
        );
    }

    fn send(&mut self, commands: &str) {
        let path = std::ffi::CString::new(self.tmp.join("ui.in").to_str().unwrap()).unwrap();
        let mut fd = -1;
        self.wait(|_| {
            fd = unsafe { libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
            fd >= 0
        });
        let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
        writeln!(file, "{commands}").unwrap();
    }

    fn frame(&mut self) -> (String, Record) {
        let png = self.tmp.join("frame.png");
        let _ = std::fs::remove_file(&png);
        let _ = std::fs::remove_file(&self.nav);
        self.send("frame");
        self.wait(|_| std::fs::read(&png).is_ok_and(|b| b.ends_with(&[b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82])));
        let nav = self.nav.clone();
        self.wait(|_| std::fs::read_to_string(&nav).is_ok_and(|s| s.ends_with("@end\n")));
        let text = std::fs::read_to_string(self.tmp.join("frame.txt")).unwrap();
        let rec = Record::of(&std::fs::read_to_string(&self.nav).unwrap());
        (text, rec)
    }

    fn sees(&mut self, expected: &str) -> (String, Record) {
        let mut out = (String::new(), Record::of(""));
        self.wait(|d| {
            out = d.frame();
            out.0.contains(expected)
        });
        out
    }

    fn wait_state(&mut self, ok: impl Fn(&str, &Record) -> bool) -> (String, Record) {
        let mut out = (String::new(), Record::of(""));
        self.wait(|d| {
            out = d.frame();
            ok(&out.0, &out.1)
        });
        out
    }

    fn switch_layout(&mut self, target_name: &str) {
        self.send("start");
        self.sees("Layout");
        self.send("a");
        self.sees("Choose a look");
        for _ in 0..4 {
            let (f, _) = self.frame();
            if f.lines().any(|l| l == target_name) {
                break;
            }
            self.send("right");
        }
        self.wait_state(|t, _| t.lines().any(|l| l == target_name));
        self.send("a");
        self.sees("Layout");
        self.send("b");
    }
}

/// Builds a 4-system library (12 games each = 48 games total) with 10 recently played games:
/// 0 on GB, 4 non-contiguous on GBA (indices 3, 5, 8, 11), 0 on NES, 6 non-contiguous on SNES (1, 4, 6, 7, 9, 10).
fn four_system_library(tmp: &Path) {
    let systems = [
        ("gb", "Game Boy", "gb", "Pocket GB"),
        ("gba", "Game Boy Advance", "gba", "Pocket GBA"),
        ("nes", "Nintendo Entertainment System", "nes", "Pocket NES"),
        ("snes", "Super Nintendo", "sfc", "Pocket SNES"),
    ];
    let mut cfg = String::from("<?xml version=\"1.0\"?>\n<systemList>\n");
    for (id, full, ext, prefix) in systems {
        let dir = tmp.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..12 {
            std::fs::write(dir.join(format!("{prefix} {i:02} (USA).{ext}")), "x").unwrap();
        }
        cfg += &format!(
            "  <system><name>{id}</name><fullname>{full}</fullname><path>{}</path><extension>.{ext}</extension><command>true</command></system>\n",
            dir.display()
        );
    }
    cfg += "</systemList>\n";
    std::fs::write(tmp.join("es_systems.cfg"), cfg).unwrap();

    // 10 recently played games across GBA (4) and SNES (6); GB and NES have 0.
    let recent_specs: &[(&str, &str, &str, usize, u64)] = &[
        ("gba", "Pocket GBA", "gba", 8, 1_700_000_100),
        ("snes", "Pocket SNES", "sfc", 6, 1_700_000_090),
        ("gba", "Pocket GBA", "gba", 3, 1_700_000_080),
        ("snes", "Pocket SNES", "sfc", 1, 1_700_000_070),
        ("gba", "Pocket GBA", "gba", 11, 1_700_000_060),
        ("snes", "Pocket SNES", "sfc", 10, 1_700_000_050),
        ("snes", "Pocket SNES", "sfc", 4, 1_700_000_040),
        ("gba", "Pocket GBA", "gba", 5, 1_700_000_030),
        ("snes", "Pocket SNES", "sfc", 9, 1_700_000_020),
        ("snes", "Pocket SNES", "sfc", 7, 1_700_000_010),
    ];
    let recents: Vec<serde_json::Value> = recent_specs
        .iter()
        .map(|&(sys, prefix, ext, idx, ts)| {
            let file = tmp.join(sys).join(format!("{prefix} {idx:02} (USA).{ext}"));
            serde_json::json!({
                "system": sys,
                "name": format!("{prefix} {idx:02}"),
                "path": file.to_string_lossy(),
                "last_played": ts,
                "play_secs": 300
            })
        })
        .collect();
    std::fs::write(tmp.join("data/recents.json"), serde_json::to_string(&recents).unwrap()).unwrap();
}

/// Reproduces the multi-system Cabinet + Shelf space = 10 recent games scenario:
/// consoles with 0 shelved games stay hidden, every visible console starts cleanly at index 0 with exact length
/// and browses every shelved game without getting stuck at an arbitrary offset, and the Crate is accessible from
/// Cabinet to swap in a game from a boxed-up console.
#[test]
fn cabinet_shelf_space_shows_exact_shelved_games_from_start_and_opens_crate() {
    let mut d = CabinetDriver::start("main", four_system_library);
    // Cabinet starts on Continue with the newest recent game.
    let (f, _) = d.sees("Pocket GBA 08");
    assert!(f.contains("Continue"), "expected Continue shelf first: {f}");

    // Turn on Settings -> Games -> Shelf space = 10 -> The games I played last.
    d.send("start");
    d.sees("Layout");
    d.send("r1\nr1\nr1\nr1");
    d.sees("Against the backlog.");
    d.send("right");
    d.sees("Which games go on the shelf?");
    d.send("a");
    d.wait(|d| std::fs::read_to_string(d.tmp.join("data/shelf_space.json")).unwrap_or_default().contains(r#""limit":10"#));
    d.send("b");
    let (f, _) = d.sees("Continue");
    assert!(!f.contains("No games yet"), "Cabinet must stay populated: {f}");

    // Down from Continue skips Game Boy (0 shelved games) and lands cleanly at index 0 of GBA's 4 shelved games.
    d.send("down");
    let (f, rec) = d.wait_state(|t, r| t.contains("Game Boy Advance") && r.list == Some((0, 4)));
    assert!(f.contains("Pocket GBA 03"), "GBA must start cleanly at its first shelved game, not an arbitrary offset: {f}");
    assert_eq!(rec.list, Some((0, 4)), "GBA shelf must expose exactly its 4 shelved games");

    // Left at index 0 stays at the beginning of the shelf.
    d.send("left");
    let (f, rec) = d.frame();
    assert!(f.contains("Pocket GBA 03") && rec.list == Some((0, 4)), "left at start stays at index 0: {rec:?}\n{f}");

    // Walk across every shelved GBA game in order; none of the 8 boxed GBA games appear and nothing blocks navigation.
    for (idx, title) in [(1, "Pocket GBA 05"), (2, "Pocket GBA 08"), (3, "Pocket GBA 11")] {
        d.send("right");
        let (f, rec) = d.wait_state(|t, r| t.contains(title) && r.list == Some((idx, 4)));
        assert_eq!(rec.list, Some((idx, 4)), "expected GBA slot {idx}/4 for {title}: {f}");
    }
    // Right past the end stays on the last shelved GBA game.
    d.send("right");
    let (f, rec) = d.frame();
    assert!(f.contains("Pocket GBA 11") && rec.list == Some((3, 4)), "right at end stays at index 3: {rec:?}\n{f}");

    // Walk back left all the way to index 0.
    for (idx, title) in [(2, "Pocket GBA 08"), (1, "Pocket GBA 05"), (0, "Pocket GBA 03")] {
        d.send("left");
        let (f, rec) = d.wait_state(|t, r| t.contains(title) && r.list == Some((idx, 4)));
        assert_eq!(rec.list, Some((idx, 4)), "walking back left to {title}: {f}");
    }

    // Down from GBA skips NES (0 shelved games) and lands cleanly at index 0 of SNES's 6 shelved games.
    d.send("down");
    let (f, _rec) = d.wait_state(|t, r| t.contains("Super Nintendo") && r.list == Some((0, 6)));
    assert!(f.contains("Pocket SNES 01"), "SNES must start cleanly at its first shelved game: {f}");
    for (idx, title) in [
        (1, "Pocket SNES 04"),
        (2, "Pocket SNES 06"),
        (3, "Pocket SNES 07"),
        (4, "Pocket SNES 09"),
        (5, "Pocket SNES 10"),
    ] {
        d.send("right");
        let (f, rec) = d.wait_state(|t, r| t.contains(title) && r.list == Some((idx, 6)));
        assert_eq!(rec.list, Some((idx, 6)), "expected SNES slot {idx}/6 for {title}: {f}");
    }
    // Down past SNES stays on SNES (no empty hidden systems below).
    d.send("down");
    let (f, rec) = d.frame();
    assert!(f.contains("Super Nintendo") && rec.list == Some((5, 6)), "no hidden shelf below SNES: {rec:?}\n{f}");

    // Up back to Continue, walk right to Crate, open Screen::Crate, browse it, swap a boxed GB game onto the shelf,
    // and verify Game Boy now appears as a 1-game console shelf in Cabinet.
    d.send("up\nup");
    d.sees("Continue");
    for _ in 0..15 {
        let (f, _) = d.frame();
        if f.contains("38 games in the crate, the shelf is full") {
            break;
        }
        d.send("right");
    }
    let (f, _) = d.sees("38 games in the crate, the shelf is full");
    assert!(f.contains("Crate"), "Crate must be reachable on Cabinet's Continue shelf: {f}");

    // Open Crate from Cabinet.
    d.send("a");
    let (f, rec) = d.wait_state(|t, r| r.where_at.as_deref() == Some("shelf:Crate") && t.contains("Pocket GB 00"));
    assert_eq!(rec.list, Some((0, 38)), "Crate lists all 38 boxed games: {f}");

    // Right inside Crate advances to Pocket GB 01 (must not jump back to Cabinet!).
    d.send("right");
    let (f, rec) = d.wait_state(|t, r| r.where_at.as_deref() == Some("shelf:Crate") && t.contains("Pocket GB 01"));
    assert_eq!(rec.list, Some((1, 38)), "Crate navigation works in Cabinet: {f}");

    // Swap Pocket GB 01 onto the shelf.
    d.send("a");
    d.sees("goes into the crate for Pocket GB 01");
    d.send("a");
    d.sees("Pocket GB 01 is on the shelf now");

    // B leaves Crate and returns cleanly to Cabinet on the Crate case.
    d.send("b");
    let (f, rec) = d.wait_state(|t, r| r.where_at.as_deref() == Some("shelf:Home") && t.contains("Crate"));
    assert!(!f.contains("No games yet"), "returning from Crate stays on Cabinet: {rec:?}\n{f}");

    // Down from Continue now shows Game Boy with its 1 newly shelved game.
    d.send("down");
    let (f, rec) = d.wait_state(|t, r| t.contains("Game Boy") && !t.contains("Game Boy Advance") && r.list == Some((0, 1)));
    assert!(f.contains("Pocket GB 01"), "newly shelved GB game appears cleanly on Game Boy shelf: {rec:?}\n{f}");
}

/// Edge cases with Shelf space active in Cabinet:
/// boxing the last game of a console (1 -> 0 shelved games), returning from a launched game, and switching layouts
/// Cabinet -> Shelf -> Easy -> Cabinet.
#[test]
fn cabinet_shelf_space_edge_cases_boxing_last_game_game_return_and_layout_switches() {
    let mut d = CabinetDriver::start("edges", |tmp| {
        four_system_library(tmp);
        // Pre-seed Shelf space = 5: 1 game on GB (Pocket GB 04) and 4 games on GBA (02, 05, 08, 11).
        let shelf = vec![
            tmp.join("gb/Pocket GB 04 (USA).gb").to_string_lossy().into_owned(),
            tmp.join("gba/Pocket GBA 02 (USA).gba").to_string_lossy().into_owned(),
            tmp.join("gba/Pocket GBA 05 (USA).gba").to_string_lossy().into_owned(),
            tmp.join("gba/Pocket GBA 08 (USA).gba").to_string_lossy().into_owned(),
            tmp.join("gba/Pocket GBA 11 (USA).gba").to_string_lossy().into_owned(),
        ];
        std::fs::write(
            tmp.join("data/shelf_space.json"),
            serde_json::json!({"limit": 5, "shelf": shelf}).to_string(),
        )
        .unwrap();
    });

    // Move to Game Boy (1 shelved game: Pocket GB 04) and verify single-game shelf.
    d.sees("Continue");
    d.send("down");
    let (f, _rec) = d.wait_state(|t, r| t.contains("Pocket GB 04") && r.list == Some((0, 1)));
    assert!(f.contains("Game Boy"), "expected Game Boy shelf with 1 game: {f}");

    // Open its card (X), enter Cozy extras (up + A), and choose "Into the crate", emptying the console's shelf (1 -> 0).
    d.send("x");
    d.sees("Cozy extras");
    d.send("up\na");
    d.sees("Your own touches, and tidying up.");
    // Cozy extras' page ends with Into the crate, Delete from the card and Hide from the shelf: Up from its first row
    // goes round to the last one, and the page scrolls with the selection.
    d.send("up\nup\nup");
    d.sees("Into the crate");
    d.send("a");
    let (f, _) = d.sees("Pocket GB 04 is in the crate now");
    assert!(!f.contains("No games yet"), "boxing the last game of a console must never show No games yet: {f}");

    // Next console shelf under Continue is now Game Boy Advance with 4 shelved games starting at Pocket GBA 02.
    d.send("down");
    let (f, _rec) = d.wait_state(|t, r| t.contains("Game Boy Advance") && r.list == Some((0, 4)));
    assert!(f.contains("Pocket GBA 02"), "GBA shelf starts cleanly at Pocket GBA 02: {f}");

    // Launch Pocket GBA 05 from Cabinet and wait for the stand-in game to exit cleanly back to Cabinet.
    d.send("right");
    d.wait_state(|t, r| t.contains("Pocket GBA 05") && r.list == Some((1, 4)));
    d.send("a");
    d.wait(|d| d.tmp.join("run-game.started").exists());
    // After exit, Cabinet returns cleanly on Pocket GBA 05 with all 4 shelved GBA games browsable.
    let (f, rec) = d.wait_state(|t, r| {
        r.where_at.as_deref() == Some("shelf:Games(1)") && t.contains("Pocket GBA 05") && r.list == Some((1, 4))
    });
    assert!(f.contains("Game Boy Advance"), "returned to GBA shelf after game exit: {rec:?}\n{f}");
    d.send("right");
    d.wait_state(|t, r| t.contains("Pocket GBA 08") && r.list == Some((2, 4)));

    // Switch Cabinet -> Shelf while on a console shelf: GBA still lists only its 4 shelved games.
    d.switch_layout("Shelf");
    let (f, rec) = d.wait_state(|t, r| t.contains("Pocket GBA 08") && r.list == Some((2, 4)));
    assert!(!f.contains("No games yet"), "Shelf keeps exact shelved GBA games: {rec:?}\n{f}");

    // Switch Shelf -> Easy: Easy lands directly on Home showing only the 4 shelved games (focused on Pocket GBA 05).
    d.switch_layout("Easy");
    let (f, _) = d.wait_state(|t, _| t.contains(" of 4") && t.contains("Game Boy Advance"));
    assert!(f.contains("2 of 4") && f.contains("Pocket GBA 05"), "Easy shows only the 4 shelved games: {f}");
    d.send("right\nright\nright\nright");
    let (f, _) = d.wait_state(|t, _| t.contains("2 of 4") && t.contains("Pocket GBA 05"));
    assert!(f.contains("2 of 4"), "Easy wraps around after the 4 shelved games: {f}");

    // Switch Easy -> Cabinet: Cabinet still shows exact shelved GBA games and Crate.
    d.switch_layout("Cabinet");
    d.sees("Continue");
    d.send("down");
    let (f, rec) = d.wait_state(|t, r| t.contains("Game Boy Advance") && r.list == Some((0, 4)));
    assert!(f.contains("Pocket GBA 02"), "returning to Cabinet keeps exact shelved GBA games from index 0: {rec:?}\n{f}");
}

/// The four-system library with Shelf space = 10 and the shelf full: the 10 games played last, in the order they were
/// played (newest first), so Pocket SNES 07, played longest ago, is the one offered to make room.
const FULL_SHELF: [(&str, &str, &str, usize); 10] = [
    ("gba", "Pocket GBA", "gba", 8),
    ("snes", "Pocket SNES", "sfc", 6),
    ("gba", "Pocket GBA", "gba", 3),
    ("snes", "Pocket SNES", "sfc", 1),
    ("gba", "Pocket GBA", "gba", 11),
    ("snes", "Pocket SNES", "sfc", 10),
    ("snes", "Pocket SNES", "sfc", 4),
    ("gba", "Pocket GBA", "gba", 5),
    ("snes", "Pocket SNES", "sfc", 9),
    ("snes", "Pocket SNES", "sfc", 7),
];

fn full_shelf_name(k: usize) -> String {
    let (_, prefix, _, idx) = FULL_SHELF[k];
    format!("{prefix} {idx:02}")
}

fn full_shelf_library(tmp: &Path) {
    four_system_library(tmp);
    let shelf: Vec<String> = FULL_SHELF
        .iter()
        .map(|&(sys, prefix, ext, idx)| tmp.join(sys).join(format!("{prefix} {idx:02} (USA).{ext}")).to_string_lossy().into_owned())
        .collect();
    std::fs::write(tmp.join("data/shelf_space.json"), serde_json::json!({"limit": 10, "shelf": shelf}).to_string()).unwrap();
}

fn saved_shelf(d: &CabinetDriver) -> serde_json::Value {
    let text = std::fs::read_to_string(d.tmp.join("data/shelf_space.json")).unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(&text).map(|v| v["shelf"].clone()).unwrap_or_default()
}

impl CabinetDriver {
    /// From Cabinet's Continue shelf right to the Crate case, and into the crate (Pocket GB 00 selected).
    fn open_crate(&mut self) {
        self.sees("Continue");
        for _ in 0..15 {
            let (f, _) = self.frame();
            if f.contains("38 games in the crate, the shelf is full") {
                break;
            }
            self.send("right");
        }
        self.sees("38 games in the crate, the shelf is full");
        self.send("a");
        self.wait_state(|t, r| r.where_at.as_deref() == Some("shelf:Crate") && t.contains("Pocket GB 00") && r.list == Some((0, 38)));
    }

    /// The last frame's size in pixels (its PNG's header): touch commands are fractions of it.
    fn frame_size(&self) -> (f32, f32) {
        let png = std::fs::read(self.tmp.join("frame.png")).unwrap();
        let n = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as f32;
        (n(16), n(20))
    }
}

/// Shelf space switched Off in Settings opened (START) over the crate while its swap picker is open: the crate is no
/// screen any more. Settings closes onto Home, the picker is gone, and the remembered shelf stays exactly as it was.
#[test]
fn shelf_space_off_from_the_crate_closes_the_swap_picker_and_returns_home() {
    let mut d = CabinetDriver::start("off-in-crate", full_shelf_library);
    let before = saved_shelf(&d);
    d.open_crate();
    d.send("a");
    d.sees(&format!("{} goes into the crate for Pocket GB 00", full_shelf_name(9)));

    // START over the open picker: Settings -> Games -> Shelf space, Left from 10 is Off.
    d.send("start");
    d.sees("Layout");
    d.send("r1\nr1\nr1\nr1");
    d.sees("Against the backlog.");
    d.send("left");
    d.wait(|d| std::fs::read_to_string(d.tmp.join("data/shelf_space.json")).unwrap_or_default().contains(r#""limit":null"#));
    d.send("b");
    let (f, rec) = d.wait_state(|_, r| r.where_at.as_deref().is_some_and(|w| w.starts_with("shelf:")));
    assert_eq!(rec.where_at.as_deref(), Some("shelf:Home"), "Shelf space Off leaves the crate for Home: {f}");
    assert!(!f.contains("goes into the crate for") && !f.contains("games in the crate"), "no picker and no Crate case left: {f}");
    assert!(f.contains("Continue"), "Home opens on its first shelf: {f}");

    // A, B and directions on Home never reach a picker that should be gone: the remembered shelf is untouched.
    d.send("b\nleft\nright");
    let (f, rec) = d.frame();
    assert_eq!(rec.where_at.as_deref(), Some("shelf:Home"), "{f}");
    assert_eq!(saved_shelf(&d), before, "the remembered shelf must not change once Shelf space is Off");
}

/// A game from the crate found with the search opened over the crate (SELECT): after the game the player is back in
/// the crate with that game selected, never on Home.
#[test]
fn a_crated_game_from_search_opened_in_the_crate_returns_to_the_crate() {
    let mut d = CabinetDriver::start("search-from-crate", |tmp| {
        full_shelf_library(tmp);
        std::fs::write(tmp.join("data/search.json"), r#"{"list":["Pocket GB 07"]}"#).unwrap();
    });
    d.open_crate();
    d.send("select");
    d.sees("Recent searches");
    // START to the list (the recent search), A types it again, A on its first result plays it.
    d.send("start\na");
    d.wait_state(|t, _| t.contains("Pocket GB 07") && !t.contains("Recent searches"));
    d.send("a");
    d.wait(|d| d.tmp.join("run-game.started").exists());
    d.wait(|d| d.log().contains("game exited"));
    let (f, rec) = d.wait_state(|_, r| r.where_at.as_deref().is_some_and(|w| w.starts_with("shelf:")));
    assert_eq!(rec.where_at.as_deref(), Some("shelf:Crate"), "back in the crate the game was found from: {f}");
    let (f, rec) = d.wait_state(|t, r| t.contains("Pocket GB 07") && r.list.is_some());
    assert_eq!(rec.list, Some((7, 38)), "the played game stays selected in the crate: {f}");
    // B from there leaves the crate as usual.
    d.send("b");
    d.wait_state(|_, r| r.where_at.as_deref() == Some("shelf:Home"));
}

/// The crate's swap picker on a touch screen: a tap on a shelf case picks it, a tap on the picked one swaps, and a
/// swipe along the shelf moves the pick case by case.
#[test]
fn the_crate_swap_picker_follows_taps_and_swipes() {
    let mut d = CabinetDriver::start("picker-touch", full_shelf_library);
    d.open_crate();
    d.send("a");
    let (f, rec) = d.sees(&format!("{} goes into the crate for Pocket GB 00", full_shelf_name(9)));
    assert_eq!(rec.list, Some((9, 10)), "the picker registers the shelf as the list on screen: {f}");
    let (w, h) = d.frame_size();
    let center = |hit: &[i32; 5]| ((hit[0] + hit[2]) as f32 / 2.0 / w, (hit[1] + hit[3]) as f32 / 2.0 / h);

    // A tap on another case of the shelf picks it.
    let hit = *rec.hits.iter().find(|h| h[4] == 8).unwrap_or_else(|| panic!("shelf case 8 has no touch area: {:?}", rec.hits));
    let (x, y) = center(&hit);
    d.send(&format!("tap {x:.4} {y:.4}"));
    let (f, rec) = d.wait_state(|t, r| t.contains(&format!("{} goes into the crate for", full_shelf_name(8))) && r.list == Some((8, 10)));
    assert_eq!(rec.list, Some((8, 10)), "{f}");

    // A swipe with the finger to the right by one and a half cases: the pick moves one case left; back to the left, one
    // case right again.
    let pitch = rec.hits.iter().map(|h| h[2] - h[0]).sum::<i32>() as f32 / rec.hits.len().max(1) as f32;
    let dx = 1.5 * pitch / w;
    d.send(&format!("swipe 0.5 {y:.4} {:.4} {y:.4}", 0.5 + dx));
    let (f, rec) = d.wait_state(|t, r| t.contains(&format!("{} goes into the crate for", full_shelf_name(7))) && r.list == Some((7, 10)));
    assert_eq!(rec.list, Some((7, 10)), "{f}");
    d.send(&format!("swipe 0.5 {y:.4} {:.4} {y:.4}", 0.5 - dx));
    let (f, rec) = d.wait_state(|t, r| t.contains(&format!("{} goes into the crate for", full_shelf_name(8))) && r.list == Some((8, 10)));
    assert_eq!(rec.list, Some((8, 10)), "{f}");

    // A tap on the picked case swaps it with the game from the crate.
    let hit = *rec.hits.iter().find(|h| h[4] == 8).unwrap();
    let (x, y) = center(&hit);
    d.send(&format!("tap {x:.4} {y:.4}"));
    d.sees("Pocket GB 00 is on the shelf now");
    let shelf = saved_shelf(&d);
    let names: Vec<String> = shelf.as_array().unwrap().iter().map(|p| p.as_str().unwrap().to_string()).collect();
    assert!(names[8].ends_with("Pocket GB 00 (USA).gb"), "the tapped case's place went to the crate's game: {names:?}");
}
