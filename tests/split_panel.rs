//! Split's picture panel on every screen: the console over a system's game count, a game's cover big, in the RG35XX
//! Plus's share of the screen (640x480, laid out at 1280x960). Found on the Brick's photos (0.6): on 1024x768 the panel
//! gave up all 312 lines it lacked to 1080, a 108-line strip with a 60-pixel cover and no console at all; the Smart Pro's
//! 1280x720 had a 60-line strip. No test looked at the pictures, only at the words.
//!
//! The `shelf:` snapshots print where the panel and the console stand (`split-panel`, `split-console`, in the canvas'
//! pixels); the cover is found in the picture by its colour. Needs python3 on Linux without a compositor
//! (scripts/wayland-stub.py), as tests/lived_in_shelf.rs.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

include!("common/root.rs");
include!("common/shelf_library.rs");

/// The screens Split is shown on, with the device each is (the Brick build takes its type from it). The Plus first: the
/// share the others are measured against.
const SCREENS: [(&str, &str); 6] =
    [("640x480", "rg35xx-plus"), ("1024x768", "brick"), ("1280x720", "smartpro"), ("1280x960", ""), ("1240x1080", "miniv2"), ("1920x1080", "")];

/// The cover's colour: nothing else on the page has it.
const COVER: [u8; 3] = [255, 0, 255];

struct Seen {
    /// (x, y, w, h) of the panel and of the console (w 0: none), and the canvas they are measured on.
    panel: [i32; 4],
    console: [i32; 4],
    canvas: (i32, i32),
}

fn field(line: &str, key: &str) -> i32 {
    line.split_whitespace().find_map(|p| p.strip_prefix(&format!("{key}="))).and_then(|v| v.parse().ok()).unwrap_or_else(|| panic!("{key} in {line}"))
}

fn seen(stdout: &str) -> Seen {
    let panel = stdout.lines().find(|l| l.starts_with("split-panel ")).unwrap_or_else(|| panic!("no split-panel line: {stdout}"));
    let console = stdout.lines().find(|l| l.starts_with("split-console ")).unwrap();
    let canvas = panel.split_whitespace().find_map(|p| p.strip_prefix("canvas=")).unwrap();
    let (cw, ch) = canvas.split_once('x').unwrap();
    let four = |l: &str| [field(l, "x"), field(l, "y"), field(l, "w"), field(l, "h")];
    Seen { panel: four(panel), console: four(console), canvas: (cw.parse().unwrap(), ch.parse().unwrap()) }
}

/// The library of tests/common/shelf_library.rs in Split, with a cover of [`COVER`] for every PlayStation game.
fn split_library(dir: &Path) -> PathBuf {
    let lib = library_in(dir, None, "split");
    let covers = lib.join("data/covers/psx");
    std::fs::create_dir_all(&covers).unwrap();
    let mut png = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png, 400, 400);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&COVER.repeat(400 * 400)).unwrap();
    }
    for entry in std::fs::read_dir(lib.join("roms/psx")).unwrap() {
        let stem = entry.unwrap().path().file_stem().unwrap().to_string_lossy().into_owned();
        std::fs::write(covers.join(format!("{stem}.png")), &png).unwrap();
    }
    lib
}

/// pocket-ui `--snapshot <state>` at `size` as `device`: its stdout and the picture (width, height, RGB).
fn shot(lib: &Path, stub: &Option<Stub>, size: &str, device: &str, state: &str) -> (String, (i32, i32, Vec<u8>)) {
    shot_with(lib, stub, size, device, state, &[])
}

/// [`shot`] with more of the environment.
fn shot_with(lib: &Path, stub: &Option<Stub>, size: &str, device: &str, state: &str, envs: &[(&str, &str)]) -> (String, (i32, i32, Vec<u8>)) {
    let png = lib.join(format!("{size}-{}.png", state.replace(':', "_")));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    if let Some(s) = stub {
        cmd.env("WAYLAND_DISPLAY", &s.1);
    }
    if !device.is_empty() {
        cmd.env("POCKETUI_DEVICE", device);
    }
    let out = cmd
        .args(["--snapshot", state, png.to_str().unwrap()])
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_LANG", "en")
        .env("POCKETUI_TEXT_SIZE", "normal")
        // A file there: the games route to pocket-core, as on a device.
        .env("POCKETUI_HOST_BIN", "/bin/sh")
        .env("POCKETUI_SNAPSHOT_SIZE", size)
        .env("POCKETUI_ES_SYSTEMS", lib.join("es_systems.cfg"))
        .env("POCKETUI_DATA", lib.join("data"))
        .envs(envs.iter().copied())
        .output()
        .expect("run pocket-ui");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success() && png.exists(), "{state} at {size}: {}", String::from_utf8_lossy(&out.stderr));
    // `SPLIT_SHOTS=<dir>` keeps the pictures.
    if let Some(dir) = std::env::var_os("SPLIT_SHOTS") {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::copy(&png, Path::new(&dir).join(png.file_name().unwrap()));
    }
    let decoder = png::Decoder::new(std::fs::File::open(&png).unwrap());
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgb);
    (stdout, (info.width as i32, info.height as i32, buf[..info.buffer_size()].to_vec()))
}

/// The box around the cover's pixels (x0, y0, x1, y1), in the picture's pixels.
fn cover_box((w, h, rgb): &(i32, i32, Vec<u8>)) -> Option<(i32, i32, i32, i32)> {
    let mut b: Option<(i32, i32, i32, i32)> = None;
    for y in 0..*h {
        for x in 0..*w {
            let i = ((y * w + x) * 3) as usize;
            let p = &rgb[i..i + 3];
            if p[0] > 230 && p[1] < 30 && p[2] > 230 {
                b = Some(b.map_or((x, y, x + 1, y + 1), |(x0, y0, x1, y1)| (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1))));
            }
        }
    }
    b
}

#[test]
fn the_panel_shows_the_console_and_a_big_cover_in_the_plus_share_of_every_screen() {
    let tmp = tempfile::Builder::new().prefix("pui-split-").tempdir().unwrap();
    let stub = wayland(tmp.path());
    let lib = split_library(&tmp.path().join("lib"));
    // Per screen: the panel's and the console's share of the canvas' height, the cover's of the picture's.
    let mut plus: Option<(f32, f32, f32)> = None;
    let mut bad = Vec::new();
    for (size, device) in SCREENS {
        let (out, _) = shot(&lib, &stub, size, device, "shelf:snes:split");
        let s = seen(&out);
        let ch = s.canvas.1 as f32;
        let (panel, console) = (s.panel[3] as f32 / ch, s.console[3] as f32 / ch);
        if s.console[2] == 0 {
            bad.push(format!("{size}: no console over the game count"));
        }
        // The console stays in the panel.
        if s.console[2] > 0 && (s.console[1] < s.panel[1] || s.console[1] + s.console[3] > s.panel[1] + s.panel[3]) {
            bad.push(format!("{size}: the console {:?} leaves the panel {:?}", s.console, s.panel));
        }
        let (game_out, picture) = shot(&lib, &stub, size, device, "shelf:psx:split:games:0");
        let g = seen(&game_out);
        let Some((x0, y0, x1, y1)) = cover_box(&picture) else {
            bad.push(format!("{size}: no cover"));
            continue;
        };
        let cover = (y1 - y0) as f32 / picture.1 as f32;
        // The cover stands inside the panel (canvas to picture: the H700 panels' half).
        let k = picture.1 as f32 / g.canvas.1 as f32;
        let p = g.panel.map(|v| (v as f32 * k).round() as i32);
        if x0 < p[0] || y0 < p[1] || x1 > p[0] + p[2] || y1 > p[1] + p[3] {
            bad.push(format!("{size}: the cover {:?} leaves the panel {p:?}", (x0, y0, x1, y1)));
        }
        let (pp, pc, pv) = *plus.get_or_insert((panel, console, cover));
        println!("{size}: panel {:.3} of the height (Plus {pp:.3}), console {console:.3} ({pc:.3}), cover {cover:.3} ({pv:.3})", panel);
        // Short screens keep the Plus's share; taller ones have more.
        if panel < pp * 0.95 || (s.canvas.1 < 960 && panel > pp * 1.05) {
            bad.push(format!("{size}: the panel is {panel:.3} of the height, the Plus's {pp:.3}"));
        }
        if console < pc * 0.7 {
            bad.push(format!("{size}: the console is {console:.3} of the height, the Plus's {pc:.3}"));
        }
        if cover < pv * 0.9 || cover < 0.2 {
            bad.push(format!("{size}: the cover is {cover:.3} of the height, the Plus's {pv:.3}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A waiting game's "Continue" stands at the end of its row in Split, and its name ends before it: long names on the small
/// screens, both text sizes, both letter styles. Measured from where the words' ink is (`POCKETUI_TEXT_BOXES`: `O` two
/// strings over each other, `T` two that touch).
#[test]
fn a_long_name_ends_before_its_rows_continue() {
    let tmp = tempfile::Builder::new().prefix("pui-split-word-").tempdir().unwrap();
    let stub = wayland(tmp.path());
    let lib = library_in(&tmp.path().join("lib"), None, "split");
    let recent = |system: &str, file: &str, hours: i64| {
        serde_json::json!({"system": system, "name": file.split(" (").next().unwrap(), "path": lib.join("roms").join(system).join(file),
            "last_played": 1_794_139_200 - 3600 * hours, "play_secs": 3600})
    };
    let recents = serde_json::json!([
        recent("snes", "Donkey Kong Country (USA) (Rev 2).sfc", 1), recent("snes", "Chrono Trigger (USA).sfc", 2),
        recent("megadrive", "Streets of Rage 2 (USA).md", 3), recent("nds", "Professor Layton and the Curious Village (USA).nds", 4),
    ]);
    std::fs::write(lib.join("data/recents.json"), recents.to_string()).unwrap();
    let mut bad = Vec::new();
    for (size, device) in [("1024x768", "brick"), ("640x480", "rg35xx-plus")] {
        for text in ["normal", "large"] {
            for font in ["retro", "barlow"] {
                let at = format!("{size}-{text}-{font}");
                let (png, seen, boxes) = (tmp.path().join(format!("{at}.png")), tmp.path().join(format!("{at}.txt")), tmp.path().join(format!("{at}.tsv")));
                let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
                if let Some(s) = &stub {
                    cmd.env("WAYLAND_DISPLAY", &s.1);
                }
                let out = cmd.args(["--snapshot", "home:3", png.to_str().unwrap()])
                    .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("POCKETUI_LANG", "en")
                    .env("POCKETUI_DEVICE", device).env("POCKETUI_SNAPSHOT_SIZE", size)
                    .env("POCKETUI_TEXT_SIZE", text).env("POCKETUI_FONT", font)
                    .env("POCKETUI_SNAPSHOT_FROZEN", "all").env("POCKETUI_HOST_BIN", "/bin/sh")
                    .env("POCKETUI_VISIBLE_TEXT", &seen).env("POCKETUI_TEXT_BOXES", &boxes)
                    .env("POCKETUI_ES_SYSTEMS", lib.join("es_systems.cfg")).env("POCKETUI_DATA", lib.join("data"))
                    .output().expect("run pocket-ui");
                assert!(out.status.success(), "{at}: {}", String::from_utf8_lossy(&out.stderr));
                if let Some(dir) = std::env::var_os("SPLIT_SHOTS") {
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::fs::copy(&png, Path::new(&dir).join(format!("word-{at}.png")));
                }
                let seen = std::fs::read_to_string(&seen).unwrap_or_default();
                // The rows are there to be measured: a name and the word beside it.
                let words = seen.lines().filter(|l| *l == "Continue").count();
                if words < 3 || !seen.contains("Donkey Kong") {
                    bad.push(format!("{at}: {words} rows say Continue: {seen:?}"));
                }
                let faults = std::fs::read_to_string(&boxes).unwrap_or_default();
                bad.extend(faults.lines().filter(|l| (l.starts_with('O') || l.starts_with('T')) && l.contains("Continue")).map(|l| format!("{at}: {l}")));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A game's cover in Split, about a third of the height on the 4:3 panels and the Smart Pro (it was a quarter, the panel
/// giving up every line the screen lacked to 1080), in both text sizes and styles; a name of three lines and the line under it stay
/// over the hints; a system keeps its lower panel, and with it the facts under its name.
#[test]
fn a_games_cover_is_a_third_of_the_height_and_its_words_stay_over_the_hints() {
    let tmp = tempfile::Builder::new().prefix("pui-split-cover-").tempdir().unwrap();
    let stub = wayland(tmp.path());
    let lib = split_library(&tmp.path().join("lib"));
    let long = "Professor Layton and the Curious Village of the Very Long Road Home (USA)";
    std::fs::write(lib.join(format!("roms/psx/{long}.chd")), b"\0").unwrap();
    std::fs::copy(lib.join("data/covers/psx/Crash Bandicoot (USA).png"), lib.join(format!("data/covers/psx/{long}.png"))).unwrap();
    let probe = tmp.path().join("placed.tsv");
    let mut bad = Vec::new();
    for (size, device) in [("640x480", "rg40xx-h"), ("960x720", "rg40xx-h"), ("1024x768", "brick"), ("1280x720", "smartpro")] {
        for (text, font) in [("normal", "barlow"), ("normal", "retro"), ("large", "barlow"), ("large", "retro")] {
            let at = format!("{size} {text} {font}");
            let envs = [("POCKETUI_TEXT_SIZE", text), ("POCKETUI_FONT", font), ("POCKETUI_NAV_PROBE", probe.to_str().unwrap())];
            let words = |state: &str| {
                let _ = std::fs::remove_file(&probe);
                let (out, picture) = shot_with(&lib, &stub, size, device, state, &envs);
                let words: Vec<(Vec<i32>, String)> = std::fs::read_to_string(&probe).unwrap().lines().filter(|l| !l.contains('‹')).filter_map(|l| {
                    let p: Vec<&str> = l.splitn(5, '\t').collect();
                    Some((p.iter().take(4).map(|v| v.parse().ok()).collect::<Option<Vec<i32>>>()?, p.get(4)?.to_string()))
                }).collect();
                (seen(&out), picture, words)
            };
            let row = (0..5).map(|i| words(&format!("shelf:psx:split:games:{i}"))).find(|(s, _, w)| w.iter().any(|(b, t)| b[0] >= s.panel[0] && t.starts_with("Professor")));
            let (s, picture, w) = row.unwrap_or_else(|| panic!("{at}: the long name's row"));
            let (_, y0, _, y1) = cover_box(&picture).unwrap_or_else(|| panic!("{at}: no cover"));
            let cover = (y1 - y0) as f32 / picture.1 as f32;
            // The words under the panel, and the hint bar's first key.
            let under: Vec<_> = w.iter().filter(|(b, _)| (b[0] - s.panel[0]).abs() < 12 && b[1] >= s.panel[1] + s.panel[3]).collect();
            let last = under.iter().find(|(_, t)| t == "Not played yet").unwrap_or_else(|| panic!("{at}: the line under the name: {w:?}"));
            let key = w.iter().find(|(_, t)| t == "Back").unwrap_or_else(|| panic!("{at}: the hints: {w:?}"));
            println!("{at}: the cover {cover:.3} of the height, {} lines under it, the last ends {} over the hints' letters", under.len(), key.0[1] - last.0[3]);
            if cover < 0.27 {
                bad.push(format!("{at}: the cover is {cover:.3} of the height"));
            }
            // The bar's edge and the air round its letters take about 20 of these.
            if last.0[3] + 28 > key.0[1] {
                bad.push(format!("{at}: {last:?} runs into the hints {key:?}"));
            }
            let (_, _, w) = words("shelf:snes:split");
            if !w.iter().any(|(_, t)| t == "Your games") {
                bad.push(format!("{at}: a system's facts lost \"Your games\": {w:?}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
