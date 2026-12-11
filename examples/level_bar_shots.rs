//! The level bar over a game: volume and brightness side by side, as pocket-core's HUD draws them (`soft_hud`, the
//! same pixels at the same places as the GL overlay), in every style and in Retro's themes, on a 640x480 screen (the
//! H700 handhelds) and the Brick's 1024x768. The picture under it is a made-up game scene.
//!
//!     cargo run --release --example level_bar_shots -- <out dir>
//!
//! One PNG per style and screen: `bars-<style>-<w>x<h>.png`, volume on the left, brightness on the right.
//! `bars-before-640x480.png` puts the old H700 pair beside each other for comparison: ROCKNIX's compact text box for
//! the volume (drawn here in its size and place, black with white monospace letters) and the bar for the brightness.

use std::path::{Path, PathBuf};

use pocket_ui::font_style::{self, FontStyle, RetroLetters};
use pocket_ui::gfx::Canvas;
use pocket_ui::osd::Data;
use pocket_ui::retro::{self, Colours};
use pocket_ui::soft_hud::SoftHud;
use pocket_ui::text::{Face, Text};

const GAP: usize = 16;

/// A made-up game scene: a sky, hills, a checkered floor and a few blocks, busy enough to show the bar's edges.
fn game(w: usize, h: usize) -> Vec<u32> {
    let mut px = vec![0u32; w * h];
    for y in 0..h {
        for x in 0..w {
            let fy = y as f32 / h as f32;
            let hill = 0.55 + 0.08 * ((x as f32 / w as f32) * 9.0).sin();
            px[y * w + x] = if fy < hill {
                let t = fy / hill;
                let r = (90.0 + 80.0 * t) as u32;
                let g = (150.0 + 60.0 * t) as u32;
                (r << 16) | (g << 8) | 235
            } else if fy < 0.7 {
                0x3c8c3c
            } else if ((x * 8 / w) + (y * 8 / h)) % 2 == 0 {
                0xc89650
            } else {
                0xa0703c
            };
        }
    }
    for (bx, by, c) in [(0.2, 0.08, 0xffd23c), (0.7, 0.12, 0xe04848), (0.45, 0.45, 0xf0f0f0)] {
        let (x0, y0, s) = ((bx * w as f32) as usize, (by * h as f32) as usize, h / 10);
        for y in y0..(y0 + s).min(h) {
            for x in x0..(x0 + s).min(w) {
                px[y * w + x] = c;
            }
        }
    }
    px
}

fn bar_over_game(hud: &mut SoftHud, d: &Data, w: usize, h: usize) -> Vec<u32> {
    let mut px = game(w, h);
    let texts = [String::new(), String::new(), String::new(), d.to_wire()];
    hud.paint(&texts, &mut px, w, h);
    px
}

/// ROCKNIX's compact game box (`mako_osd`'s game mode: 176x42, padding 6, monospace 16, top centre, black, radius 10).
fn rocknix_box_over_game(text: &mut Text, label: &str, w: usize, h: usize) -> Vec<u32> {
    let mut px = game(w, h);
    let (bw, bh) = (176, 42);
    let (x, y) = ((w as i32 - bw) / 2, 10);
    {
        let mut c = Canvas::new(&mut px, w as u32, h as u32);
        c.round_rect(x, y, bw, bh, 10, 0x000000);
        let _mono = font_style::for_this_thread(FontStyle::Retro, RetroLetters::Departure);
        let tw = text.width(Face::Body, 16, label);
        text.draw(&mut c, Face::Body, 16, x + (bw - tw) / 2, y + bh / 2 + 6, 0xffffff, label);
    }
    px
}

fn save(path: &Path, left: &[u32], right: &[u32], w: usize, h: usize) {
    let sw = 2 * w + GAP;
    let mut rgb = vec![0x20u8; sw * h * 3];
    for (off, img) in [(0usize, left), (w + GAP, right)] {
        for y in 0..h {
            for x in 0..w {
                let p = img[y * w + x];
                let i = (y * sw + off + x) * 3;
                rgb[i..i + 3].copy_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8]);
            }
        }
    }
    let file = std::fs::File::create(path).expect("create output");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), sw as u32, h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut wr| wr.write_image_data(&rgb)).expect("write png");
    println!("{}", path.display());
}

fn main() {
    let out = std::env::args().nth(1).map(PathBuf::from).unwrap_or_else(|| {
        std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default()
    });
    std::fs::create_dir_all(&out).expect("out dir");
    let (volume, brightness) = (Data::percent("Volume", 45), Data::percent("Brightness", 60));
    let styles = [
        ("modern", FontStyle::Barlow, RetroLetters::Departure, Colours::Cocoa),
        ("retro-cocoa", FontStyle::Retro, RetroLetters::Departure, Colours::Cocoa),
        ("retro-pixelify-pea", FontStyle::Retro, RetroLetters::Pixelify, Colours::Pea),
        ("retro-90s", FontStyle::Retro, RetroLetters::Departure, Colours::Nineties),
    ];
    for (name, style, letters, colours) in styles {
        font_style::set(style);
        font_style::set_retro_letters(letters);
        retro::set_colours(colours);
        for (w, h) in [(640usize, 480usize), (1024, 768)] {
            let mut hud = SoftHud::new();
            let left = bar_over_game(&mut hud, &volume, w, h);
            let right = bar_over_game(&mut hud, &brightness, w, h);
            save(&out.join(format!("bars-{name}-{w}x{h}.png")), &left, &right, w, h);
        }
    }
    font_style::set(FontStyle::Barlow);
    let mut text = Text::builtin();
    let before = rocknix_box_over_game(&mut text, "Volume: 45%", 640, 480);
    let right = bar_over_game(&mut SoftHud::new(), &brightness, 640, 480);
    save(&out.join("bars-before-640x480.png"), &before, &right, 640, 480);
}
