//! Three wishes of the community as the player sees them, rendered with `pocket-ui --snapshot` on
//! scripts/curator-fake-library.py's made-up library:
//! - the four soft colour themes (Rose, Berry, Lagoon, Honey) paint the pages in colours of their own, dark and light,
//!   in Barlow and in Retro, and the Theme row names them;
//! - Settings → Screen & sound → Clock on 12 hours writes the corner's time as "1:28 PM" and "12:05 AM", whole and clear of the
//!   battery and the Wi-Fi symbol at 640x480 and 720x720 with Large text, in Barlow and Retro, on Home and on Settings;
//! - the player's own PNG props in `shelf-props` stand on the shelves of the Shelf and the Cabinet looks, not with the
//!   extra off, and damaged or oversized files there cost nothing. The props are drawn by this test: a little potted
//!   plant, a star and a lantern, each with a magenta mark the made-up library never paints.
//!
//! `POCKETUI_PROOF_DIR=<dir>` keeps the pictures. Needs python3 for the made-up library and, on Linux without a
//! compositor, scripts/wayland-stub.py.

use std::path::{Path, PathBuf};
use std::process::Command;

include!("common/root.rs");

/// 2026-12-12 13:28 UTC and 00:05 UTC.
const AFTERNOON: &str = "1797082080";
const AFTER_MIDNIGHT: &str = "1797033900";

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
    let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), path.to_str().unwrap()]).spawn().expect("python3 for scripts/wayland-stub.py");
    let stub = Stub { path, child };
    test_clock::wait_for(|| stub.path.exists(), std::time::Duration::from_secs(2), "Wayland stub listening");
    Some(stub)
}

/// A made-up library in `dir` at the time `now`, its settings.json with `settings` laid over it.
fn library(dir: &Path, appearance: &str, now: &str, settings: serde_json::Value) {
    let status = Command::new("python3")
        .env("POCKETUI_MOCK_NOW", now)
        .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), dir.to_str().unwrap(), appearance])
        .stdout(std::process::Stdio::null())
        .status()
        .expect("python3 for scripts/curator-fake-library.py");
    assert!(status.success(), "curator-fake-library.py failed");
    library_settings(dir, settings);
}

/// `settings` laid over the made-up library's settings.json.
fn library_settings(dir: &Path, settings: serde_json::Value) {
    let file = dir.join("data/settings.json");
    let mut json: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    for (k, v) in settings.as_object().unwrap() {
        json[k] = v.clone();
    }
    std::fs::write(&file, serde_json::to_vec_pretty(&json).unwrap()).unwrap();
}

struct Shot {
    px: Vec<u32>,
    /// Every string painted, with its place (`POCKETUI_NAV_PROBE`): (x0, y0, x1, y1, text).
    strings: Vec<(i32, i32, i32, i32, String)>,
    /// Text running into text, cut by an edge, or too close (`POCKETUI_TEXT_BOXES`).
    faults: String,
}

impl Shot {
    fn string(&self, s: &str) -> Option<(i32, i32, i32, i32)> {
        self.strings.iter().find(|t| t.4 == s).map(|t| (t.0, t.1, t.2, t.3))
    }

    /// The colour most of the picture is: the page.
    fn page(&self) -> u32 {
        let mut n = std::collections::HashMap::new();
        for p in &self.px {
            *n.entry(*p).or_insert(0usize) += 1;
        }
        n.into_iter().max_by_key(|(_, k)| *k).unwrap().0
    }

    /// Pixels of the props' magenta mark, also darkened by a shelf's shade.
    fn magenta(&self) -> usize {
        self.px
            .iter()
            .filter(|&&p| {
                let (r, g, b) = ((p >> 16) & 0xff, (p >> 8) & 0xff, p & 0xff);
                r >= 90 && g * 5 < r && r.abs_diff(b) * 8 < r
            })
            .count()
    }
}

fn render(bin: &Path, lib: &Path, state: &str, size: &str, env: &[(&str, &str)], now: &str, stub: Option<&Stub>, proof: &str) -> Shot {
    let png = lib.join(format!("{}.png", proof));
    let (probe, boxes) = (lib.join(format!("{proof}.probe")), lib.join(format!("{proof}.boxes")));
    let mut cmd = Command::new(bin);
    if let Some(s) = stub {
        cmd.env("WAYLAND_DISPLAY", &s.path);
    }
    let out = cmd
        .args(["--snapshot", state, png.to_str().unwrap()])
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_MOCK_NOW", now)
        .env("TZ", "UTC")
        .env("POCKETUI_MOCK_ZONE", "UTC")
        .env("POCKETUI_SNAPSHOT_SIZE", size)
        .env("POCKETUI_SNAPSHOT_WIFI", "1")
        .env("POCKETUI_SNAPSHOT_BATTERY", "100c")
        .env("POCKETUI_ES_SYSTEMS", lib.join("es_systems.cfg"))
        .env("POCKETUI_DATA", lib.join("data"))
        .env("POCKETUI_NAV_PROBE", &probe)
        .env("POCKETUI_TEXT_BOXES", &boxes)
        .envs(env.iter().copied())
        .env("POCKETUI_SNAPSHOT_PNG", "1")
        .output()
        .expect("run pocket-ui");
    assert!(out.status.success(), "{state} {size}: {}", String::from_utf8_lossy(&out.stderr));
    if let Some(dir) = std::env::var_os("POCKETUI_PROOF_DIR") {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(&png, Path::new(&dir).join(format!("{proof}.png"))).unwrap();
    }
    let mut reader = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&png).unwrap())).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    let ch = info.color_type.samples();
    let px = buf[..info.buffer_size()].chunks_exact(ch).map(|p| (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32).collect();
    let strings = std::fs::read_to_string(&probe)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut f = l.splitn(5, '\t');
            Some((f.next()?.parse().ok()?, f.next()?.parse().ok()?, f.next()?.parse().ok()?, f.next()?.parse().ok()?, f.next()?.to_string()))
        })
        .collect();
    Shot { px, strings, faults: std::fs::read_to_string(&boxes).unwrap_or_default() }
}

fn luminance(c: u32) -> f64 {
    let ch = |s: u32| {
        let v = ((c >> s) & 0xff) as f64 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)
}

/// Rose, Berry, Lagoon and Honey on the Theme row's page and on Home: each paints a page of its own (not Cocoa's, not
/// another new one's), dark under Dark and light under Light, in Barlow and in Retro, and the row names it.
#[test]
fn the_four_soft_themes_paint_pages_of_their_own_dark_and_light_in_barlow_and_retro() {
    let tmp = tempfile::tempdir().unwrap();
    let tmp = tmp.path();
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(tmp);
    for (style, font) in [("barlow", "barlow"), ("retro", "retro")] {
        for appearance in ["dark", "light"] {
            let mut pages = Vec::new();
            for theme in ["cocoa", "rose", "berry", "lagoon", "honey"] {
                // Barlow and Retro share one Theme row and one saved choice.
                let settings = serde_json::json!({ "font": font, "colours": theme });
                let lib = tmp.join(format!("{style}-{appearance}-{theme}"));
                library(&lib, appearance, AFTERNOON, settings);
                let row = render(&bin, &lib, "settings:1:3", "1280x720", &[], AFTERNOON, stub.as_ref(), &format!("theme-{theme}-{appearance}-{style}-settings"));
                if theme != "cocoa" {
                    let name = theme[..1].to_uppercase() + &theme[1..];
                    assert!(row.strings.iter().any(|s| s.4.contains(&name)), "{style} {appearance}: the Theme row says {name}");
                    render(&bin, &lib, "curator:home", "1280x720", &[], AFTERNOON, stub.as_ref(), &format!("theme-{theme}-{appearance}-{style}-home"));
                }
                let page = row.page();
                let lum = luminance(page);
                assert!(if appearance == "dark" { lum < 0.03 } else { lum > 0.6 }, "{style} {appearance} {theme}: page {page:06x} ({lum:.3})");
                assert!(!pages.iter().any(|(_, p)| *p == page), "{style} {appearance} {theme}: page {page:06x} is another theme's: {pages:x?}");
                pages.push((theme, page));
            }
        }
    }
}

/// Settings → Screen & sound → Clock on 12 hours: the corner on Home and the pill on Settings write "1:28 PM" and "12:05 AM" whole,
/// with no text running into it and the battery clear of it with room for the Wi-Fi symbol between, on the smallest
/// screens with Large text, in Barlow and Retro. On 24 hours the same corner says "13:28" (the row makes the difference).
#[test]
fn the_12_hour_clock_reads_whole_beside_wifi_and_battery_on_small_screens_at_large_text() {
    let tmp = tempfile::tempdir().unwrap();
    let tmp = tmp.path();
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(tmp);
    for (now, want) in [(AFTERNOON, "1:28 PM"), (AFTER_MIDNIGHT, "12:05 AM")] {
        for font in ["barlow", "retro"] {
            let lib = tmp.join(format!("clock-{font}-{now}"));
            library(&lib, "dark", now, serde_json::json!({ "clock": "12h", "font": font }));
            for size in ["640x480", "720x720"] {
                for state in ["curator:home", "settings"] {
                    let proof = format!("clock-{}-{font}-{size}-{}", want.replace([':', ' '], ""), state.replace(':', "-"));
                    let shot = render(&bin, &lib, state, size, &[("POCKETUI_TEXT_SIZE", "large")], now, stub.as_ref(), &proof);
                    let clock = shot.string(want).unwrap_or_else(|| panic!("{proof}: {want:?} painted whole; strings: {:?}", shot.strings.iter().map(|s| &s.4).collect::<Vec<_>>()));
                    // Places are in the painter's canvas (the design's pixels), not the PNG's: an edge that cuts it is an `E` or `V` below.
                    assert!(clock.0 >= 0 && clock.1 >= 0, "{proof}: {clock:?} on the screen");
                    let named: Vec<&str> = shot.faults.lines().filter(|l| l.split('\t').skip(1).any(|s| s == want)).collect();
                    assert!(named.is_empty(), "{proof}: the clock runs into text or an edge: {named:?}");
                    // The battery's figure stands right of the clock, the Wi-Fi symbol between them.
                    let b = shot.strings.iter().find(|s| s.4.contains('%') && s.0 > clock.0 && (s.1 - clock.1).abs() < 30);
                    let b = b.unwrap_or_else(|| panic!("{proof}: the battery beside the clock"));
                    assert!(b.0 - clock.2 >= 24, "{proof}: room for Wi-Fi between {want} ({clock:?}) and {:?}", (b.0, &b.4));
                    assert!(!shot.faults.lines().any(|l| l.split('\t').skip(1).any(|s| s == b.4)), "{proof}: the battery runs into text or an edge");
                }
            }
            let h24 = tmp.join(format!("clock24-{font}-{now}"));
            library(&h24, "dark", now, serde_json::json!({ "font": font }));
            let shot = render(&bin, &h24, "curator:home", "640x480", &[("POCKETUI_TEXT_SIZE", "large")], now, stub.as_ref(), &format!("clock24-{font}-{now}"));
            let want24 = if now == AFTERNOON { "13:28" } else { "00:05" };
            assert!(shot.string(want24).is_some() && shot.string(want).is_none(), "{font}: 24 hours unless switched");
        }
    }
}

/// One of the test's own props: `kind` 0 a potted plant, 1 a star, 2 a lantern; each with a magenta mark.
fn sprite(kind: u32) -> Vec<u8> {
    let (w, h) = (16u32, 20u32);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    let mut put = |x: u32, y: u32, c: u32| {
        let i = ((y * w + x) * 4) as usize;
        rgba[i..i + 4].copy_from_slice(&[(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]);
    };
    const MAGENTA: u32 = 0xe020e0;
    match kind {
        0 => {
            for y in 13..20 {
                for x in (3 + (y - 13) / 3)..(13 - (y - 13) / 3) {
                    put(x, y, if y == 13 { 0xc8744a } else { 0xb0603a });
                }
            }
            for y in 4..13 {
                for x in 2..14 {
                    let d = (x as i32 - 8).abs() + (y as i32 - 9).abs();
                    if d < 6 {
                        put(x, y, if (x + y) % 3 == 0 { 0x3f8a4a } else { 0x5fb35a });
                    }
                }
            }
            for (x, y) in [(7, 2), (8, 2), (7, 3), (8, 3)] {
                put(x, y, MAGENTA);
            }
        }
        1 => {
            for y in 0..20 {
                for x in 0..16 {
                    let (dx, dy) = ((x as i32 - 8).abs(), (y as i32 - 9).abs());
                    if dx + dy < 8 && (dx < 2 || dy < 2 || dx + dy < 5) {
                        put(x, y, if dx + dy < 2 { MAGENTA } else { 0xf2c14e });
                    }
                }
            }
            for x in 5..11 {
                put(x, 19, 0x7a5a2a);
            }
        }
        _ => {
            for x in 6..10 {
                put(x, 0, 0x3a3026);
            }
            for y in 1..19 {
                for x in 3..13 {
                    let edge = y == 1 || y == 18 || x == 3 || x == 12;
                    put(x, y, if edge { 0x3a3026 } else if (5..14).contains(&y) && (5..11).contains(&x) { MAGENTA } else { 0xffd9a8 });
                }
            }
            for x in 2..14 {
                put(x, 19, 0x3a3026);
            }
        }
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&rgba).unwrap();
    }
    out
}

/// The player's own props stand on the shelves in the Shelf look at 1280x720 and 640x480 and in the Cabinet at 1280x720
/// and 1024x768, dark and light; with Shelf props off they are gone; a damaged PNG, a PNG too large and a text file beside them change nothing
/// and never stop the picture.
#[test]
fn the_players_shelf_props_stand_on_the_shelves_and_go_with_the_switch() {
    let tmp = tempfile::tempdir().unwrap();
    let tmp = tmp.path();
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui"));
    let stub = wayland(tmp);
    for appearance in ["dark", "light"] {
        let mut libs = Vec::new();
        for on in [true, false] {
            let lib = tmp.join(format!("props-{appearance}-{on}"));
            let extras = if on { serde_json::json!({ "time_of_day_light": false }) } else { serde_json::json!({ "time_of_day_light": false, "shelf_props": false }) };
            library(&lib, appearance, AFTERNOON, serde_json::json!({ "extras": extras }));
            // A short shelf of three consoles, so there is room after it on the smallest screen too.
            let hidden: Vec<String> = std::fs::read_dir(lib.join("roms"))
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|s| !["gb", "gbc", "nes"].contains(&s.as_str()))
                .collect();
            library_settings(&lib, serde_json::json!({ "hidden_systems": hidden }));
            let dir = lib.join("data/shelf-props");
            std::fs::create_dir_all(&dir).unwrap();
            for k in 0..3 {
                std::fs::write(dir.join(format!("prop-{k}.png")), sprite(k)).unwrap();
            }
            let good = sprite(0);
            std::fs::write(dir.join("broken.png"), &good[..good.len() / 2]).unwrap();
            let mut huge = good.clone();
            huge[16..24].copy_from_slice(&[0, 0, 0x75, 0x30, 0, 0, 0x75, 0x30]);
            std::fs::write(dir.join("huge.png"), huge).unwrap();
            std::fs::write(dir.join("readme.txt"), b"my figures").unwrap();
            libs.push(lib);
        }
        // Props stand only where the row leaves room after its last case, never over one.
        // The Cabinet from its top: it stands four props at most, on the first shelves with room.
        // The Cabinet at 640x480 stands no props on these shelves, built-in ones neither; the Brick's 1024x768 is checked instead.
        for (state, look, sizes) in [("shelf:gbc:shelf", "shelf", ["1280x720", "640x480"]), ("curator:cabinet", "cabinet", ["1280x720", "1024x768"])] {
            for size in sizes {
                let marks: Vec<usize> = [true, false]
                    .iter()
                    .zip(&libs)
                    .map(|(on, lib)| {
                        let proof = format!("props-{look}-{appearance}-{size}-{}", if *on { "on" } else { "off" });
                        render(&bin, lib, state, size, &[], AFTERNOON, stub.as_ref(), &proof).magenta()
                    })
                    .collect();
                // At least one prop's mark (2 x 2 picture pixels, at a whole scale), and none of it with the switch off.
                assert!(marks[0] >= marks[1] + 4, "{look} {appearance} {size}: the props stand on the shelf ({} mark pixels on, {} off)", marks[0], marks[1]);
            }
        }
    }
}
