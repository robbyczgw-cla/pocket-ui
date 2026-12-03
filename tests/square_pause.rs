//! The pause menu on the 720x720 square (the RG Rotate, the RG CubeXX; `pause_page::square_main`). The landscape
//! arrangement stood there as it was: the rows at the top left, the paused game in a window half the screen wide in the
//! middle of the height, its line under it and an empty band down to the hints (the owner on the RG Rotate, 01.12.2026:
//! "Platzausnutzung weird?"). On the square the window stands beside the rows, square as the picture is (the whole
//! screen), about half the width, and the same on every row that shows it; the rows' type is much larger than the
//! room's 1.3 (the owner's choice B on the 0.8.2 video, 02.12.2026: the picture huge, the rows almost too small;
//! `pause_page::square_split`). Rendered with the real
//! binary (`POCKETUI_SHARES` marks), over a picture of the whole square screen with a GBA game in it. Every other screen
//! keeps its arrangement (tests/brick_proportions.rs). Needs python3 and, on Linux without a compositor,
//! scripts/wayland-stub.py.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

include!("common/root.rs");

struct Stub(Child);
impl Drop for Stub {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The square screen's picture as pocket-core takes it: 720x720, a 3:2 game three times its size across the middle.
fn square_frame(dir: &Path) -> PathBuf {
    let path = dir.join("frame.png");
    let (w, h) = (720u32, 720u32);
    let mut px = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            let game = (120..600).contains(&y);
            px.extend(if game { [(x * 255 / w) as u8, ((y - 120) * 255 / 480) as u8, 160] } else { [0, 0, 0] });
        }
    }
    let mut enc = png::Encoder::new(std::fs::File::create(&path).unwrap(), w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&px).unwrap();
    path
}

/// `--snapshot <state>` on `device` at 720x720 over `frame`: the marks by name (x, y, w, h on the 1440x1440 layout) and
/// the text-box findings (strings that run into another, the hints or off the page).
fn marks(bin: &Path, socket: &Path, tmp: &Path, frame: &Path, device: &str, state: &str, text: &str, look: &str, lang: &str) -> (HashMap<String, [i32; 4]>, String) {
    let name = format!("{device}-{}-{text}-{look}-{lang}", state.replace([':', '/', '='], "-"));
    let (png, boxes) = (tmp.join(format!("{name}.png")), tmp.join(format!("{name}.box")));
    let mut cmd = Command::new(bin);
    if look == "retro" {
        cmd.env("POCKETUI_RETRO", "cocoa");
    }
    let out = cmd
        .args(["--snapshot", state, png.to_str().unwrap(), frame.to_str().unwrap()])
        .env("WAYLAND_DISPLAY", socket)
        .env("POCKETUI_DEVICE", device)
        .env("POCKETUI_SHARES", "1")
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_LANG", lang)
        .env("POCKETUI_TEXT_SIZE", text)
        .env("POCKETUI_SNAPSHOT_SIZE", "720x720")
        .env("POCKETUI_TEXT_BOXES", &boxes)
        .env("POCKETUI_DATA", tmp.join(format!("data-{name}")))
        .env("POCKETUI_SNAPSHOT_GAME", "gba|Advance Wars|Advance Wars (USA).gba")
        .output()
        .unwrap();
    assert!(out.status.success() && png.exists(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
    let marks = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.strip_prefix("share "))
        .map(|l| {
            let mut it = l.split_whitespace();
            let name = it.next().unwrap().to_string();
            let f: HashMap<&str, &str> = it.filter_map(|p| p.split_once('=')).collect();
            let n = |k: &str| f[k].parse::<i32>().unwrap();
            (name, [n("x"), n("y"), n("w"), n("h")])
        })
        .collect();
    (marks, std::fs::read_to_string(&boxes).unwrap_or_else(|e| panic!("{name}: no text-box record: {e}")))
}

#[test]
fn on_the_square_the_paused_game_stands_large_beside_the_rows() {
    let tmp = tempfile::tempdir().unwrap();
    let socket = tmp.path().join("wayland");
    let _stub = Stub(Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), socket.to_str().unwrap()]).spawn().unwrap());
    test_clock::wait_for(|| socket.exists(), std::time::Duration::from_secs(2), "Wayland stub");
    let bin = std::env::var_os("POCKETUI_NAV_BINARY").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui")));
    let frame = square_frame(tmp.path());
    let mut bad = Vec::new();
    for (device, text, look, lang) in [
        ("rgrotate", "large", "barlow", "en"),
        ("rgrotate", "normal", "barlow", "en"),
        ("rgrotate", "large", "retro", "en"),
        ("rgrotate", "large", "barlow", "de"),
        ("rgrotate", "large", "retro", "de"),
        ("rgrotate", "normal", "retro", "es"),
        ("rgcubexx", "normal", "barlow", "en"),
    ] {
        let what = format!("{device} {text} {look} {lang}");
        let mut seen = None;
        // Continue (row 0), Save (1), Load (2), Options (3), Save & quit (4): the same window on each.
        for state in ["menu:pocket-core", "menu:pocket-core:1", "menu:pocket-core:2", "menu:pocket-core:3", "menu:pocket-core:4", "slot-save:gba"] {
            let (m, boxes) = marks(&bin, &socket, tmp.path(), &frame, device, state, text, look, lang);
            let (Some(win), Some(rows)) = (m.get("pause-preview"), m.get("pause-rows")) else {
                bad.push(format!("{what} {state}: no window or no rows ({:?})", m.keys().collect::<Vec<_>>()));
                continue;
            };
            // About half the screen across (it was 720 of 1440 wide and 690 high, square pictures fitted into
            // that): more than half where the names leave it the room; where German or Spanish need more for the rows'
            // type, the window gives up some, never under 40 %. Square as the screen's picture is.
            let least = if lang == "en" { 1440 * 52 / 100 } else { 1440 * 40 / 100 };
            if win[2] < least || (win[2] - win[3]).abs() > 2 {
                bad.push(format!("{what} {state}: the window {win:?} is not a square of at least {least} px across"));
            }
            // The rows (five on these pages) taller than the 90 of the design's pill: their type is much larger.
            if rows[3] < 5 * 110 {
                bad.push(format!("{what} {state}: the rows {rows:?} are no taller than before (110 a row at least)"));
            }
            // Beside the rows, never over them; its top on the first row's (Retro: its window's, a frame above).
            if win[0] < rows[0] + rows[2] || (win[1] - rows[1]).abs() > 40 {
                bad.push(format!("{what} {state}: the window {win:?} is not beside the rows {rows:?}"));
            }
            match seen {
                None => seen = Some(*win),
                Some(s) if s != *win => bad.push(format!("{what} {state}: the window moved to {win:?} from {s:?}")),
                Some(_) => {}
            }
            // Its line, the slots and the rows clear of each other and of the hints.
            let runs: Vec<&str> = boxes.lines().filter(|l| ["O\t", "E\t", "V\t"].iter().any(|p| l.starts_with(p))).collect();
            if !runs.is_empty() {
                bad.push(format!("{what} {state}: {runs:#?}"));
            }
        }
    }
    // A PlayStation game's Disc row (no window there: its line stands in the window's place): the rows' column, and so
    // the window beside it, stays where it is whichever disc is in (Sol: the value's width moved the window).
    for lang in ["en", "es"] {
        let mut seen = None;
        for state in ["menu:pocket-core:0:disc=1/3", "menu:pocket-core:0:disc=10/12"] {
            let (m, boxes) = marks(&bin, &socket, tmp.path(), &frame, "rgrotate", state, "normal", "barlow", lang);
            let rows = m.get("pause-rows").copied();
            if rows.is_none() {
                bad.push(format!("{lang} {state}: no rows' column painted"));
            }
            match seen {
                None => seen = Some(rows),
                Some(s) if s != rows => bad.push(format!("{lang} {state}: the rows' column {rows:?}, before {s:?}")),
                Some(_) => {}
            }
            let runs: Vec<&str> = boxes.lines().filter(|l| ["O\t", "E\t", "V\t"].iter().any(|p| l.starts_with(p))).collect();
            if !runs.is_empty() {
                bad.push(format!("{lang} {state}: {runs:#?}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
