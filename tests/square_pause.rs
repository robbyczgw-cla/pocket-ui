//! The pause menu on the 720x720 square (the RG Rotate, the RG CubeXX; `pause_page::square_main`). The landscape
//! arrangement stood there as it was: the rows at the top left, the paused game in a window half the screen wide in the
//! middle of the height, its line under it and an empty band down to the hints (a hand test on the RG Rotate, 01.12.2026:
//! the room was badly used). On the square the window stands beside the rows, square as the picture is (the whole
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
    let (m, boxes, _) = render(bin, socket, tmp, frame, None, device, state, text, look, lang);
    (m, boxes)
}

/// `marks`, with pocket-core's rectangle of the game in `frame` (`POCKETUI_SNAPSHOT_GAME_RECT`; None: the whole
/// picture, a raw game frame), and the picture painted (its path).
#[allow(clippy::too_many_arguments)]
fn render(bin: &Path, socket: &Path, tmp: &Path, frame: &Path, rect: Option<&str>, device: &str, state: &str, text: &str, look: &str, lang: &str) -> (HashMap<String, [i32; 4]>, String, PathBuf) {
    let stem = frame.file_stem().unwrap().to_string_lossy();
    let name = format!("{device}-{stem}-{}-{text}-{look}-{lang}", state.replace([':', '/', '='], "-"));
    let (png, boxes) = (tmp.join(format!("{name}.png")), tmp.join(format!("{name}.box")));
    let mut cmd = Command::new(bin);
    if let Some(rect) = rect {
        cmd.env("POCKETUI_SNAPSHOT_GAME_RECT", rect);
    }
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
    (marks, std::fs::read_to_string(&boxes).unwrap_or_else(|e| panic!("{name}: no text-box record: {e}")), png)
}

/// A game's own frame `w` x `h` as a core gives it: no black anywhere (a gradient), so black inside the window is a bar.
fn game_frame(dir: &Path, name: &str, w: u32, h: u32) -> PathBuf {
    let path = dir.join(format!("{name}.png"));
    let mut px = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            px.extend([40 + (x * 200 / w) as u8, 40 + (y * 200 / h) as u8, 160]);
        }
    }
    let mut enc = png::Encoder::new(std::fs::File::create(&path).unwrap(), w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&px).unwrap();
    path
}

/// The darkest pixel (sum of R, G, B) along a row of the snapshot `png` (720x720, half the 1440 layout's units), from
/// `x0` to `x1` at `y`, all in the layout's units.
fn darkest_in_row(png: &Path, x0: i32, x1: i32, y: i32) -> u32 {
    let dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(png).unwrap()));
    let mut reader = dec.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    let ch = info.color_type.samples();
    let (x0, x1, y) = (x0 / 2, x1 / 2, (y / 2) as usize);
    (x0..x1).map(|x| (0..3).map(|k| buf[(y * info.width as usize + x as usize) * ch + k] as u32).sum()).min().unwrap_or(0)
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
            // Beside the rows, never over them; its top on the first row's (Retro: its window's, a frame above), or the rows
            // in the middle of a window taller than they are (review 02.12.2026: a void under them beside a DS window).
            let centred = win[3] > rows[3] && ((win[1] + win[3] / 2) - (rows[1] + rows[3] / 2)).abs() <= 40;
            if win[0] < rows[0] + rows[2] || ((win[1] - rows[1]).abs() > 40 && !centred) {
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
    // the window beside it, stays where it is whichever disc is in (review: the value's width moved the window).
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

/// The owner's choice M1 (02.12.2026): the rows and the window are one block in the middle of the square's height (the
/// lower ~45 % stood empty under them), and the window has the game's shape from the core (pocket-core's rectangle of
/// the game, `preview::Shot::game`), not the screen's: a GBA game stood between black bars in a square window. The
/// same window on every row, an empty slot's too (no size jumping while stepping); every system's shape.
#[test]
fn on_the_square_the_window_has_the_games_shape_and_the_block_stands_in_the_middle() {
    let tmp = tempfile::tempdir().unwrap();
    let socket = tmp.path().join("wayland");
    let _stub = Stub(Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), socket.to_str().unwrap()]).spawn().unwrap());
    test_clock::wait_for(|| socket.exists(), std::time::Duration::from_secs(2), "Wayland stub");
    let bin = std::env::var_os("POCKETUI_NAV_BINARY").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui")));
    let mut bad = Vec::new();
    // (system, the game's frame, pocket-core's rectangle of the game in it): raw frames in each system's shape, and the
    // whole screen as pocket-core's shot is (a 3:2 game across the middle of 720x720, black above and below).
    let square = square_frame(tmp.path());
    let cases: Vec<(&str, PathBuf, Option<&str>, f32)> = vec![
        ("gb", game_frame(tmp.path(), "gb", 160, 144), None, 160.0 / 144.0),
        ("gba", game_frame(tmp.path(), "gba", 240, 160), None, 1.5),
        ("snes", game_frame(tmp.path(), "snes", 256, 224), None, 256.0 / 224.0),
        ("psx", game_frame(tmp.path(), "psx", 320, 240), None, 4.0 / 3.0),
        ("n64", game_frame(tmp.path(), "n64", 640, 480), None, 4.0 / 3.0),
        ("nds", game_frame(tmp.path(), "nds", 256, 384), None, 256.0 / 384.0),
        ("gba-screen", square.clone(), Some("0,120,720,480"), 1.5),
    ];
    for (look, text) in [("retro", "normal"), ("barlow", "large")] {
        for (system, frame, rect, shape) in &cases {
            let what = format!("{system} {look} {text}");
            let mut seen = None;
            // Continue (the live picture), Save and Load (empty slots in the snapshot's states), Options, Save & quit.
            for state in ["menu:pocket-core", "menu:pocket-core:1", "menu:pocket-core:2", "menu:pocket-core:3", "menu:pocket-core:4"] {
                let (m, boxes, png) = render(&bin, &socket, tmp.path(), frame, *rect, "rgrotate", state, text, look, "en");
                let (Some(win), Some(rows), Some(head), Some(hints)) = (m.get("pause-preview"), m.get("pause-rows"), m.get("header"), m.get("hints")) else {
                    bad.push(format!("{what} {state}: a mark is missing ({:?})", m.keys().collect::<Vec<_>>()));
                    continue;
                };
                // The game's shape (rounding: a pixel or two).
                let got = win[2] as f32 / win[3] as f32;
                if (got / shape - 1.0).abs() > 0.02 {
                    bad.push(format!("{what} {state}: the window {win:?} is {got:.3} across its height, the game {shape:.3}"));
                }
                // As large as the room beside the rows allows: its width or its height at the room's.
                if win[2] < 1440 * 40 / 100 && win[3] < 1440 * 55 / 100 {
                    bad.push(format!("{what} {state}: the window {win:?} is small"));
                }
                match seen {
                    None => seen = Some((*win, *rows)),
                    Some(s) if s != (*win, *rows) => bad.push(format!("{what} {state}: the window {win:?} or the rows {rows:?} moved from {s:?}")),
                    Some(_) => {}
                }
                // In the middle of the height: the room under the rows and the window (the window's line, about a tenth
                // of the screen, stands in it) no more than a sixth of the screen more than over them (it was about 45 %
                // of the screen under, 24 px over).
                let block_top = rows[1].min(win[1]);
                let block_bottom = (rows[1] + rows[3]).max(win[1] + win[3]);
                let (over, under) = (block_top - (head[1] + head[3]), hints[1] - block_bottom);
                if over < 0 || under < 0 || under - over > 1440 / 6 {
                    bad.push(format!("{what} {state}: {over} px over the rows and the window, {under} under (rows {rows:?}, window {win:?})"));
                }
                // The live picture fills the window: no black bars along its top and bottom rows.
                if state == "menu:pocket-core" {
                    for y in [win[1] + 6, win[1] + win[3] - 6] {
                        let dark = darkest_in_row(&png, win[0] + 6, win[0] + win[2] - 6, y);
                        if dark < 60 {
                            bad.push(format!("{what}: black in the window {win:?} at y {y} (a bar, darkest {dark})"));
                        }
                    }
                }
                let runs: Vec<&str> = boxes.lines().filter(|l| ["O\t", "E\t", "V\t"].iter().any(|p| l.starts_with(p))).collect();
                if !runs.is_empty() {
                    bad.push(format!("{what} {state}: {runs:#?}"));
                }
            }
        }
    }
    // Another emulator's picture (no rectangle from it): the screen's shape, as before, still in the middle.
    let (m, _, _) = render(&bin, &socket, tmp.path(), &square, Some("none"), "rgrotate", "menu:pocket-core", "normal", "retro", "en");
    match m.get("pause-preview") {
        Some(win) if (win[2] - win[3]).abs() <= 2 => {}
        other => bad.push(format!("no rectangle: the window {other:?} is not the screen's square")),
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
