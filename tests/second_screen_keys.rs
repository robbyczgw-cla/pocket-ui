//! The search's touch keyboard on the lower screen (`src/touch_keys.rs`, `src/app_lower_keys.rs`, docs/DUAL-SCREEN.md):
//! while the search is typed above, its keys are on the lower touch screen and the list above has the whole screen. The
//! keys are played through the same touch path a finger takes (`App::lower_keys_touch`) on the made-up library, at the
//! Duo's lower panel (1280x960) and a 16:9 one (1920x1080), in Retro and Barlow, Normal and Large: taps type, Delete,
//! Clear and the `123` layer work, the list follows each key, Done and B give the lower screen back to its own view, a
//! touch Android takes back types nothing and holds no key, and every key is a thumb's size (9 mm high, 48 dp wide).
//! The text painter's record must show nothing cut off or overlapping.
//!
//! Needs python3 for the made-up library and, on Linux without a compositor, scripts/wayland-stub.py.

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
    let child = Command::new("python3")
        .args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), path.to_str().unwrap()])
        .spawn()
        .expect("python3 for scripts/wayland-stub.py");
    let stub = Stub { path, child };
    test_clock::wait_for(|| stub.path.exists(), std::time::Duration::from_secs(120), "Wayland stub listening");
    Some(stub)
}

fn library() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let status = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), tmp.path().to_str().unwrap(), "dark"])
        .stdout(std::process::Stdio::null())
        .status()
        .expect("python3 for scripts/curator-fake-library.py");
    assert!(status.success());
    tmp
}

/// The Duo's lower panel and a 16:9 one, with the densities Android reports for them, and their pixels a millimetre.
const PANELS: [(&str, &str, f32); 2] = [("1280x960", "355.6,355.6,360", 355.6 / 25.4), ("1920x1080", "398.0,398.0,400", 398.0 / 25.4)];

/// 48 dp in millimetres (a dp is 1/160 inch).
const DP48_MM: f32 = 48.0 / 160.0 * 25.4;

struct Shot {
    /// What the run printed: `share` marks and the `lower keys:` lines.
    out: String,
    seen: String,
    problems: String,
}

impl Shot {
    /// Where the run painted `name` (`POCKETUI_SHARES`): x, y, w, h in the canvas's units.
    fn mark(&self, name: &str) -> Option<[i32; 4]> {
        self.out.lines().find_map(|l| {
            let mut f = l.split_whitespace();
            (f.next() == Some("share") && f.next() == Some(name)).then(|| {
                let v: Vec<i32> = f.take(4).filter_map(|kv| kv.split_once('=')?.1.parse().ok()).collect();
                [v[0], v[1], v[2], v[3]]
            })
        })
    }

    /// The search as the run left it: the last `lower keys: text …` line.
    fn state(&self) -> &str {
        self.out.lines().filter(|l| l.starts_with("lower keys: text")).last().unwrap_or_else(|| panic!("no state line:\n{}", self.out))
    }

    /// The query typed, from the state line.
    fn text(&self) -> String {
        let s = self.state();
        let start = s.find("text \"").expect("text") + 6;
        s[start..start + s[start..].find('"').expect("closing quote")].to_string()
    }

    /// The games found, from the state line.
    fn games(&self) -> usize {
        self.state().split("games ").nth(1).and_then(|r| r.split(' ').next()).and_then(|n| n.parse().ok()).expect("games")
    }
}

fn shot(tmp: &Path, stub: Option<&Stub>, state: &str, size: &str, envs: &[(&str, &str)]) -> Shot {
    let png = tmp.join("keys.png");
    let (boxes, visible) = (tmp.join("text.box"), tmp.join("visible.txt"));
    let _ = std::fs::remove_file(&boxes);
    let _ = std::fs::remove_file(&visible);
    let _ = std::fs::remove_file(&png);
    let bin = tmp.join("offline-bin");
    std::fs::create_dir_all(&bin).unwrap();
    fixture_executable::publish(&bin.join("curl"), "#!/bin/sh\nexit 7\n").unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    cmd.args(["--snapshot", &format!("{state}:device=rgdsplus"), png.to_str().unwrap()])
        .env("PATH", path)
        .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_LANG", "en")
        .env("POCKETUI_SNAPSHOT_SIZE", size)
        .env("POCKETUI_SHARES", "1")
        .env("POCKETUI_TEXT_BOXES", &boxes)
        .env("POCKETUI_VISIBLE_TEXT", &visible)
        .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
        .env("POCKETUI_DATA", tmp.join("data"));
    if let Some(s) = stub {
        cmd.env("WAYLAND_DISPLAY", &s.path);
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success() && png.exists(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
    // Proof pictures for a look by eye (`POCKETUI_KEYS_SHOTS=<dir>`).
    if let Some(dir) = std::env::var_os("POCKETUI_KEYS_SHOTS") {
        let name = format!("{}-{size}-{}.png", state.replace([':', ',', '=', ' '], "_"), envs.iter().map(|(_, v)| v.replace([',', '.'], "")).collect::<Vec<_>>().join("_"));
        let _ = std::fs::copy(&png, Path::new(&dir).join(name));
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("under 48 dp"), "{state} {size}: {stderr}");
    Shot {
        out: String::from_utf8_lossy(&out.stdout).into_owned(),
        seen: std::fs::read_to_string(&visible).unwrap_or_default(),
        problems: std::fs::read_to_string(&boxes).unwrap_or_default(),
    }
}

fn android(dpi: &str) -> Vec<(&'static str, String)> {
    vec![("POCKETUI_ANDROID_PROFILE", "1".into()), ("POCKETUI_ANDROID_SECOND_DISPLAY", dpi.into())]
}

fn envs<'a>(v: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
    v.iter().map(|(k, s)| (*k, s.as_str())).collect()
}

const KEYS: [&str; 8] = ["lower-key-q", "lower-key-shift", "lower-key-layer", "lower-key-space", "lower-key-delete", "lower-key-clear", "lower-key-done", "lower-keys-line"];

/// Taps type the search below and its list follows; Delete, Clear, `123`, Shift and the gamepad's cursor work; the keys
/// are a thumb's size on both panels in every look, inside the screen and apart; nothing is cut off.
#[test]
fn the_keys_below_type_the_search_at_every_size_and_look() {
    let tmp = library();
    let stub = wayland(tmp.path());
    for (size, dpi, mm) in PANELS {
        let (cw, ch): (i32, i32) = (size.split_once('x').unwrap().0.parse().unwrap(), size.split_once('x').unwrap().1.parse().unwrap());
        for (style, text) in [("retro", "normal"), ("barlow", "large"), ("retro", "large"), ("barlow", "normal")] {
            let at = format!("{size} {style} {text}");
            let mut e = android(dpi);
            e.push(if style == "retro" { ("POCKETUI_RETRO", "cocoa".into()) } else { ("POCKETUI_FONT", "barlow".into()) });
            e.push(("POCKETUI_TEXT_SIZE", text.into()));
            let e = envs(&e);
            // Letters, typed by touch: the list narrows with each key.
            let m = shot(tmp.path(), stub.as_ref(), "second:keys:snes:chrono:type=m", size, &e);
            let typed = shot(tmp.path(), stub.as_ref(), "second:keys:snes:chrono:type=mario", size, &e);
            assert_eq!(typed.text(), "mario", "{at}");
            assert!(typed.state().contains("below true") && typed.state().contains("focus Some(Keys)"), "{at}: {}", typed.state());
            assert!(typed.games() > 0 && typed.games() < m.games(), "{at}: the list follows each key: m {} mario {}", m.games(), typed.games());
            assert!(typed.seen.contains("mario") && typed.seen.contains(&format!("{} games", typed.games())), "{at}: the line shows the text and what it found\n{}", typed.seen);
            for word in ["Shift", "Space", "Delete", "Clear", "Done", "123"] {
                assert!(typed.seen.contains(word), "{at}: no {word} key\n{}", typed.seen);
            }
            assert!(typed.problems.trim().is_empty(), "{at}: {}", typed.problems);
            // Every key a thumb's size: 9 mm high, 48 dp wide; inside the screen and under the line of what is typed.
            let line = typed.mark("lower-keys-line").unwrap_or_else(|| panic!("{at}: no line"));
            for name in KEYS {
                let r = typed.mark(name).unwrap_or_else(|| panic!("{at}: no {name}"));
                assert!(r[0] >= 0 && r[1] >= 0 && r[0] + r[2] <= cw && r[1] + r[3] <= ch, "{at}: {name} off the screen {r:?}");
                if name != "lower-keys-line" {
                    assert!(r[3] as f32 >= 9.0 * mm - 1.0, "{at}: {name} {r:?} under 9 mm high ({:.0} px)", 9.0 * mm);
                    assert!(r[2] as f32 >= DP48_MM * mm - 1.0, "{at}: {name} {r:?} under 48 dp wide ({:.0} px)", DP48_MM * mm);
                    assert!(r[1] >= line[1] + line[3], "{at}: {name} {r:?} over the line {line:?}");
                }
            }
            // The digits: `123`, typed, and back.
            let digits = shot(tmp.path(), stub.as_ref(), "second:keys:snes:chrono:type=mario 64", size, &e);
            assert_eq!(digits.text(), "mario 64", "{at}");
            assert!(digits.state().contains("layer Digits") && digits.seen.contains("ABC") && digits.seen.contains('7') && !digits.seen.contains("Shift"), "{at}: the digits\n{}", digits.seen);
            assert!(digits.problems.trim().is_empty(), "{at}: {}", digits.problems);
            assert!(digits.mark("lower-key-1").is_some_and(|r| r[3] as f32 >= 9.0 * mm - 1.0), "{at}: the digit keys");
            // Shift: one capital, its keys show capitals.
            let shifted = shot(tmp.path(), stub.as_ref(), "second:keys:snes:chrono:type=Super ma,tap=shift", size, &e);
            assert_eq!(shifted.text(), "Super ma", "{at}");
            assert!(shifted.state().contains("shift true") && shifted.seen.contains('Q'), "{at}: Shift shows capitals\n{}", shifted.seen);
            assert!(shifted.problems.trim().is_empty(), "{at}: {}", shifted.problems);
        }
    }
}

/// Delete, Clear, Done and B, a touch taken back, the gamepad and the last time's query: the search as the keys above
/// would leave it, and the lower screen back to its own view once the keys go.
#[test]
fn the_keys_below_delete_clear_and_go_and_a_cancel_types_nothing() {
    let tmp = library();
    let stub = wayland(tmp.path());
    let (size, dpi, _) = PANELS[0];
    let e = android(dpi);
    let e = envs(&e);
    let deleted = shot(tmp.path(), stub.as_ref(), "second:keys:snes:chrono:type=mario,tap=delete", size, &e);
    assert_eq!(deleted.text(), "mari");
    let cleared = shot(tmp.path(), stub.as_ref(), "second:keys:snes:chrono:type=mario,tap=clear", size, &e);
    assert_eq!(cleared.text(), "");
    assert!(cleared.state().contains("below true") && cleared.seen.contains("Any game, by its name"), "Clear: the search stays, empty\n{}", cleared.seen);
    // Delete on nothing typed never closes the search (B does).
    let nothing = shot(tmp.path(), stub.as_ref(), "second:keys:snes:chrono:tap=delete,tap=delete", size, &e);
    assert!(nothing.state().contains("open true") && nothing.state().contains("below true"), "{}", nothing.state());
    // Sliding from q to w types w, where the finger is lifted.
    let slid = shot(tmp.path(), stub.as_ref(), "second:keys:snes:chrono:slide=q-w", size, &e);
    assert_eq!(slid.text(), "w");
    // A touch taken back (ACTION_CANCEL) types nothing and leaves no key pressed, even with a stale lift after it.
    let cancelled = shot(tmp.path(), stub.as_ref(), "second:keys:snes:chrono:type=mario,cancel=q-w", size, &e);
    assert_eq!(cancelled.text(), "mario", "a cancel types nothing");
    assert!(cancelled.out.contains("lower keys: cancelled, pressed None") && cancelled.state().ends_with("pressed None"), "{}", cancelled.out);
    // Done: to the list above; the keys go and the lower screen shows the shelf's game again (Game info).
    let done = shot(tmp.path(), stub.as_ref(), "second:keys:snes:chrono:type=mario,tap=done", size, &e);
    assert!(done.state().contains("focus Some(Results)") && done.state().contains("below false"), "{}", done.state());
    assert!(done.out.contains("lower keys: away"), "{}", done.out);
    assert!(done.seen.contains("Chrono Trigger") && !done.seen.contains("Space") && !done.seen.contains("Done"), "Done: the lower screen's own view\n{}", done.seen);
    // B on the gamepad: deletes, then closes the search; the lower screen's own view again.
    let closed = shot(tmp.path(), stub.as_ref(), "second:keys:snes:chrono:type=ma,pad=b,pad=b,pad=b", size, &e);
    assert!(closed.state().contains("open false") && closed.state().contains("below false"), "{}", closed.state());
    assert!(closed.seen.contains("Chrono Trigger") && !closed.seen.contains("Space"), "B: the lower screen's own view\n{}", closed.seen);
    // SELECT closes it at once with a query typed, from the keys below and from the list above.
    for moves in ["type=ma,pad=select", "type=ma,pad=start,pad=select"] {
        let closed = shot(tmp.path(), stub.as_ref(), &format!("second:keys:snes:chrono:{moves}"), size, &e);
        assert!(closed.state().contains("open false") && closed.state().contains("below false"), "{moves}: {}", closed.state());
        assert!(closed.seen.contains("Chrono Trigger") && !closed.seen.contains("Space"), "{moves}: the lower screen's own view\n{}", closed.seen);
    }
    // R2, the scope of a paired RomM, does nothing without one: the query and the keys stay.
    let scope = shot(tmp.path(), stub.as_ref(), "second:keys:snes:chrono:type=ma,pad=r2", size, &e);
    assert_eq!(scope.text(), "ma");
    assert!(scope.state().contains("open true") && scope.state().contains("below true"), "{}", scope.state());
    // The gamepad types on: its cursor is lit below, and up on the digit row shows the digits.
    let pad = shot(tmp.path(), stub.as_ref(), "second:keys:snes:chrono:type=ma,pad=up,pad=a", size, &e);
    assert_eq!(pad.text(), "ma1", "the gamepad's A types the key its cursor is on");
    assert!(pad.state().contains("layer Digits"), "{}", pad.state());
    // The last time's query: the first letter typed below replaces it.
    let kept = shot(tmp.path(), stub.as_ref(), "second:keys:snes:chrono:kept=zelda,tap=k", size, &e);
    assert_eq!(kept.text(), "k");
}

/// The screen above: with the keys below, the search's list has the whole screen and none of the keys; on one screen
/// the keys are above as before.
#[test]
fn the_list_above_keeps_the_whole_screen_while_the_keys_are_below() {
    let tmp = library();
    let stub = wayland(tmp.path());
    for size in ["1280x720", "1920x1080", "1280x960"] {
        let below = shot(tmp.path(), stub.as_ref(), "search:typing:mario:0:below", size, &[]);
        let one = shot(tmp.path(), stub.as_ref(), "search:typing:mario", size, &[]);
        assert!(below.problems.trim().is_empty() && one.problems.trim().is_empty(), "{size}: {} {}", below.problems, one.problems);
        assert!(one.seen.contains("Space"), "{size}: one screen keeps its keys above\n{}", one.seen);
        assert!(!below.seen.contains("Space"), "{size}: no keys above while they are below\n{}", below.seen);
        let rows = |s: &Shot| s.seen.lines().filter(|l| l.contains("Mario") || l.contains("mario")).count();
        assert!(rows(&below) > rows(&one), "{size}: the list shows more games without the keys ({} over {})\n{}", rows(&below), rows(&one), below.seen);
    }
}
