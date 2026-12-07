//! The pause menu's Picture page as pocket-ui paints it (`--snapshot picture-<console>`), the preview's place read from its
//! marks (`pocket_ui::shares`, `POCKETUI_SHARES`). Photos of 04.12.2026 on the Mini V2: under a Dreamcast game's
//! six rows and four lines of explanation the preview was a strip about 80 px high whose 1:1 part looked cut off; under
//! the GBA's four rows the band was taller but the whole screen tiny. No test saw it: the old checks held only with
//! larger text, and a picture that shrinks never overlaps anything.
//!
//! Now, on the handhelds' screens with Normal and Large text, the whole screen takes at least a quarter of the height and
//! 120 of the screen's pixels (it was 8 %), the 1:1
//! loupe is a square of a third of it at least, and both are the same for a console with four rows (GBA) and one with
//! six and more (N64 and Dreamcast with Resolution and Widescreen). Needs python3 on Linux without a compositor
//! (scripts/wayland-stub.py), as tests/brick_proportions.rs.

#![allow(dead_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

include!("common/root.rs");
include!("common/shelf_library.rs");

/// The handhelds' screens: the H700s, the RG CubeXX's square, the Brick, the Mini V2, the Smart Pro, a 1080p one.
const SCREENS: [&str; 6] = ["640x480", "720x720", "1024x768", "1240x1080", "1280x720", "1920x1080"];

/// The marks of `--snapshot <state>` at `size`: name → ([x, y, w, h], canvas height).
fn marks(lib: &Path, stub: &Option<Stub>, size: &str, state: &str, text: &str) -> HashMap<String, ([i32; 4], i32)> {
    shot(lib, stub, size, state, text, &[]).0.into_iter().map(|(k, (r, (_, h)))| (k, (r, h))).collect()
}

/// `--snapshot <state> <png> <extra…>` at `size` (`extra`: the picture of the paused game behind the menu, then the game's
/// own frame for the preview): its marks, name → ([x, y, w, h], (canvas width, height)), and the picture as written.
fn shot(lib: &Path, stub: &Option<Stub>, size: &str, state: &str, text: &str, extra: &[&Path]) -> (HashMap<String, ([i32; 4], (i32, i32))>, pocket_ui::image::Image) {
    let png = lib.join(format!("{size}-{}-{text}.png", state.replace([':', '='], "_")));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    if let Some(s) = stub {
        cmd.env("WAYLAND_DISPLAY", &s.1);
    }
    let out = cmd
        .args(["--snapshot", state, png.to_str().unwrap()])
        .args(extra)
        .env("POCKETUI_SHARES", "1")
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_LANG", "en")
        .env("POCKETUI_TEXT_SIZE", text)
        .env("POCKETUI_SNAPSHOT_SIZE", size)
        .env("POCKETUI_ES_SYSTEMS", lib.join("es_systems.cfg"))
        .env("POCKETUI_DATA", lib.join("data"))
        .output()
        .expect("run pocket-ui");
    assert!(out.status.success() && png.exists(), "{state} at {size}: {}", String::from_utf8_lossy(&out.stderr));
    // `PICTURE_SHOTS=<dir>` keeps the pictures.
    if let Some(dir) = std::env::var_os("PICTURE_SHOTS") {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::copy(&png, Path::new(&dir).join(png.file_name().unwrap()));
    }
    let image = pocket_ui::image::load_png(&png).expect("the snapshot's picture");
    let _ = std::fs::remove_file(&png);
    let marks = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.strip_prefix("share "))
        .map(|l| {
            let mut it = l.split_whitespace();
            let name = it.next().unwrap().to_string();
            let f: HashMap<&str, &str> = it.filter_map(|p| p.split_once('=')).collect();
            let n = |k: &str| f[k].parse::<i32>().unwrap();
            let (cw, ch) = f["canvas"].split_once('x').unwrap();
            (name, ([n("x"), n("y"), n("w"), n("h")], (cw.parse().unwrap(), ch.parse().unwrap())))
        })
        .collect();
    (marks, image)
}

#[test]
fn the_picture_preview_is_large_and_the_same_for_four_rows_and_for_six() {
    let tmp = tempfile::Builder::new().prefix("pui-picture-").tempdir().unwrap();
    let stub = wayland(tmp.path());
    let lib = library_in(&tmp.path().join("lib"), None, "shelf");
    let mut bad = Vec::new();
    for size in SCREENS {
        for text in ["normal", "large"] {
            let mut seen: Vec<(&str, [i32; 4], [i32; 4])> = Vec::new();
            // The GBA's four rows; the N64's and the Dreamcast's six and seven on the Mini V2 (Resolution, Widescreen). All
            // three on the Mini V2: its type is the Brick's millimetres at 1240x1080 (`type_scale::density_for`), an unknown
            // handheld's the design's.
            for state in ["picture-gba:0:device=miniv2", "picture-n64:0:device=miniv2", "picture-dc:0:device=miniv2"] {
                let m = marks(&lib, &stub, size, state, text);
                let what = format!("{state} {size} {text}");
                let (Some(&(whole, ch)), Some(&(detail, _))) = (m.get("picture-whole"), m.get("picture-detail")) else {
                    bad.push(format!("{what}: no preview painted ({:?})", m.keys().collect::<Vec<_>>()));
                    continue;
                };
                println!("{what}: whole {whole:?} ({:.0} % of {ch}), 1:1 {detail:?}", whole[3] as f32 * 100.0 / ch as f32);
                // A quarter of the height and 120 of the screen's pixels at least (640x480 and 720x720 are laid out at twice their size).
                let screen_h: i32 = size.split_once('x').unwrap().1.parse().unwrap();
                if whole[3] * 100 < ch * 25 || whole[3] * screen_h / ch < 120 {
                    bad.push(format!("{what}: the whole screen is {} of {ch} px high ({:.0} %)", whole[3], whole[3] as f32 * 100.0 / ch as f32));
                }
                if detail[2] != detail[3] || detail[3] * 3 < whole[3] {
                    bad.push(format!("{what}: the 1:1 part is {}x{} beside a whole screen {} high, not a square of a third", detail[2], detail[3], whole[3]));
                }
                seen.push((state, whole, detail));
            }
            for w in seen.windows(2) {
                if (w[0].1, w[0].2) != (w[1].1, w[1].2) {
                    bad.push(format!("{size} {text}: {} {:?} {:?} but {} {:?} {:?}", w[0].0, w[0].1, w[0].2, w[1].0, w[1].1, w[1].2));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} problems:\n{}", bad.len(), bad.join("\n"));
}

/// A picture `w` x `h` of one colour, as a PNG.
fn solid_png(path: &Path, w: u32, h: u32, rgb: [u8; 3]) {
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let px: Vec<u8> = (0..w * h).flat_map(|_| rgb).collect();
    enc.write_header().and_then(|mut wr| wr.write_image_data(&px)).unwrap();
}

/// RG Rotate 05.12.2026 (720x720, Android's handheld view): on the Picture page a strip of the paused game, darkened,
/// showed beside the preview, so the page read as two pictures side by side. The preview is the game's picture on this
/// page; the paused game behind the menu (white here, a grey once darkened) shows nowhere beside it, on every screen in
/// Normal and Large. Why no test saw it: the preview's tests rendered without a game behind the menu (a black page).
#[test]
fn the_picture_page_shows_the_game_once_in_its_preview_not_again_beside_it() {
    let tmp = tempfile::Builder::new().prefix("pui-picture-").tempdir().unwrap();
    let stub = wayland(tmp.path());
    let lib = library_in(&tmp.path().join("lib"), None, "shelf");
    let (behind, game) = (tmp.path().join("behind.png"), tmp.path().join("game.png"));
    solid_png(&behind, 320, 240, [255, 255, 255]);
    solid_png(&game, 240, 160, [40, 120, 200]);
    let mut bad = Vec::new();
    let mut checked = 0;
    for size in SCREENS {
        for text in ["normal", "large"] {
            let what = format!("{size} {text}");
            let (m, img) = shot(&lib, &stub, size, "picture-gba:0", text, &[&behind, &game]);
            let (Some(&(whole, (cw, ch))), Some(&(detail, _))) = (m.get("picture-whole"), m.get("picture-detail")) else {
                bad.push(format!("{what}: no preview painted"));
                continue;
            };
            // The band the preview stands in, from the whole picture's top to its bottom (the loupe ends there too), left
            // of the whole picture's panel and right of the loupe's frame (8 design pixels clear of their rims), in the
            // picture's pixels (640x480 and 720x720 are laid out at twice their size).
            let (sx, sy) = (img.w as f32 / cw as f32, img.h as f32 / ch as f32);
            let (top, bottom) = ((whole[1] as f32 * sy) as u32, ((whole[1] + whole[3]) as f32 * sy) as u32);
            let left = ((whole[0] - 16).max(0) as f32 * sx) as u32;
            let right = (((detail[0] + detail[2] + 20) as f32 * sx).ceil() as u32).min(img.w);
            let mut game_px = 0;
            let mut first = None;
            for y in top..bottom.min(img.h) {
                for x in (0..left).chain(right..img.w) {
                    let p = img.px[(y * img.w + x) as usize];
                    let lit = [(p >> 16) & 0xff, (p >> 8) & 0xff, p & 0xff].into_iter().max().unwrap();
                    checked += 1;
                    if lit > 8 {
                        game_px += 1;
                        first.get_or_insert((x, y, p & 0xffffff));
                    }
                }
            }
            if game_px > 0 {
                bad.push(format!("{what}: {game_px} pixels of the paused game beside the preview (first {first:?}; preview {whole:?}, 1:1 {detail:?} of {cw}x{ch})"));
            }
            // And the game is there, in the preview: its blue fills most of the whole picture's panel (a blank preview
            // with its marks would pass the check above).
            let (x0, x1) = ((whole[0] as f32 * sx) as u32, (((whole[0] + whole[2]) as f32 * sx) as u32).min(img.w));
            let (mut blue, mut all) = (0, 0);
            for y in top..bottom.min(img.h) {
                for x in x0..x1 {
                    let p = img.px[(y * img.w + x) as usize];
                    let (r, g, b) = ((p >> 16) & 0xff, (p >> 8) & 0xff, p & 0xff);
                    all += 1;
                    blue += usize::from(b > 150 && b > r + 80 && b > g + 30);
                }
            }
            if blue * 3 < all {
                bad.push(format!("{what}: the preview shows little of the game ({blue} of {all} pixels its blue)"));
            }
            // The page before it, Options, keeps the paused game behind it, darkened: only the Picture page goes without.
            let (_, options) = shot(&lib, &stub, size, "options", text, &[&behind, &game]);
            let lit = options.px.iter().filter(|p| [(**p >> 16) & 0xff, (**p >> 8) & 0xff, **p & 0xff].into_iter().max().unwrap() > 8).count();
            if lit * 2 < options.px.len() {
                bad.push(format!("{what}: Options shows no paused game behind it ({lit} of {} pixels lit)", options.px.len()));
            }
        }
    }
    assert!(checked > 0, "no room beside the preview was looked at");
    assert!(bad.is_empty(), "{} problems:\n{}", bad.len(), bad.join("\n"));
}
