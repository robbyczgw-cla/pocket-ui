//! pocket-core's picture shaders on a real GLES 3 driver: every variant compiles and links, and what they draw at
//! 1240×1080 keeps the promises of `picture_fx` (whose CPU reference has its own unit tests). Runs on a headless
//! context (`headless_gl`, Mesa's llvmpipe on a Linux machine, whose GLSL ES compiler is as strict as the spec).
//! Without one the tests say so and pass; `POCKET_REQUIRE_GL=1` makes that a failure (a build machine without a GPU has llvmpipe).
#![cfg(target_os = "linux")]

use pocket_ui::libretro::{Frame, PIXEL_XRGB8888};
use pocket_ui::picture_fx as fx;
use pocket_ui::video::{Renderer, VideoSettings};

const W: u32 = 1240;
const H: u32 = 1080;

fn renderer() -> Option<(Renderer, pocket_ui::headless_gl::Headless)> {
    match pocket_ui::headless_gl::context() {
        Ok((gl, h)) => Some((Renderer::new(gl).expect("the plain variant compiles"), h)),
        Err(e) if std::env::var_os("POCKET_REQUIRE_GL").is_some() => panic!("no headless GLES 3: {e}"),
        Err(e) => {
            eprintln!("SKIPPED: no headless GLES 3 context ({e}); set POCKET_REQUIRE_GL=1 to fail instead");
            None
        }
    }
}

/// A frame of `w`×`h` from a colour function (0xRRGGBB).
fn frame(w: u32, h: u32, f: impl Fn(u32, u32) -> u32) -> Frame {
    let data = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| f(x, y).to_le_bytes()).collect();
    Frame { width: w, height: h, pitch: w as usize * 4, format: PIXEL_XRGB8888, data }
}

fn settings(pairs: &[(&str, &str)]) -> VideoSettings {
    let mut s = VideoSettings::default();
    for (k, v) in pairs {
        assert!(s.set(k, v));
    }
    s
}

/// Rendered RGBA, rows top to bottom, and a pixel's channel as 0..1.
struct Shot(Vec<u8>);
impl Shot {
    fn at(&self, x: u32, y: u32) -> [f32; 3] {
        let i = ((y * W + x) * 4) as usize;
        [0, 1, 2].map(|c| self.0[i + c] as f32 / 255.0)
    }
}

fn draw(r: &mut Renderer, system: &str, f: &Frame, aspect: f32, s: &VideoSettings) -> Shot {
    r.set_frame_source(system, &[]);
    r.upload(f);
    Shot(r.render_offscreen(W, H, aspect, s))
}

#[test]
fn every_variant_compiles_and_links() {
    let Some((mut r, h)) = renderer() else { return };
    let n = r.check_variants().unwrap_or_else(|e| panic!("on {}: {e}", h.renderer));
    assert_eq!(n, 3 * 8 + 3 * 2, "3 sharpnesses × 8 effects, and LCD grid + SimpleTex with GBA colours");
}

#[test]
fn sharp_and_crisp_at_whole_scales_show_the_pixels_as_they_are() {
    let Some((mut r, _h)) = renderer() else { return };
    // Game Boy 7×: every texel a 7×7 block of exactly its colour, Sharp and Crisp alike.
    let f = frame(160, 144, |x, y| ((x * 37 + y * 11) % 256 * 0x10101) ^ ((x * y) % 7 * 0x200010));
    for sharpness in ["sharp", "crisp"] {
        let shot = draw(&mut r, "gb", &f, 160.0 / 144.0, &settings(&[("sharpness", sharpness)]));
        for (tx, ty) in [(0, 0), (13, 7), (80, 72), (159, 143)] {
            let src = f.data[((ty * 160 + tx) * 4) as usize..][..3].to_vec(); // B, G, R
            for (dx, dy) in [(0, 0), (6, 0), (0, 6), (3, 3), (6, 6)] {
                let (x, y) = (60 + tx * 7 + dx, 36 + ty * 7 + dy);
                let i = ((y * W + x) * 4) as usize;
                let got = [shot.0[i + 2], shot.0[i + 1], shot.0[i]];
                for c in 0..3 {
                    assert!(got[c].abs_diff(src[c]) <= 1, "{sharpness} texel ({tx},{ty}) pixel ({x},{y}): {got:?} vs {src:?}");
                }
            }
        }
    }
}

#[test]
fn scanlines_keep_a_flat_picture_its_brightness_and_stay_even_at_fractional_scales() {
    let Some((mut r, _h)) = renderer() else { return };
    // PS1 320×240 at Aspect: 1240×930 from y 75, 3.875 output pixels a line, 31 pixels every 8 lines. A flat grey.
    let grey = 0x808080;
    let f = frame(320, 240, |_, _| grey);
    let want = fx::lin(128.0 / 255.0);
    for effect in ["scanlines", "crt"] {
        let shot = draw(&mut r, "psx", &f, 4.0 / 3.0, &settings(&[("scaling", "aspect"), ("effect", effect)]));
        // Light per 31-pixel block (eight lines) down two columns in the middle (a magenta and a green one of the
        // CRT's mask), in linear light; the first and last block left out (the picture's edges).
        let blocks: Vec<f32> = (1..29)
            .map(|b| (0..31).map(|i| (fx::lin(shot.at(620, 75 + b * 31 + i)[1]) + fx::lin(shot.at(621, 75 + b * 31 + i)[1])) / 2.0).sum::<f32>() / 31.0)
            .collect();
        for (i, l) in blocks.iter().enumerate() {
            // Within 4 % (8-bit rounding of thin dark gaps, and the CRT's mask and glow): even lines, the grey kept.
            assert!((l / want - 1.0).abs() < 0.04, "{effect}: block {i} gives {l}, the grey is {want}");
        }
        let spread = blocks.iter().cloned().fold(0.0, f32::max) - blocks.iter().cloned().fold(9.0, f32::min);
        assert!(spread / want < 0.01, "{effect}: blocks differ by {spread}");
        // And lines are there: the middle of a line is brighter than the gap between two.
        let column: Vec<f32> = (540..549).map(|y| shot.at(620, y)[1]).collect();
        let (hi, lo) = (column.iter().cloned().fold(0.0, f32::max), column.iter().cloned().fold(9.0, f32::min));
        assert!(hi - lo > 0.15, "{effect}: no visible lines in {column:?}");
    }
}

#[test]
fn scanlines_on_the_gpu_match_the_reference() {
    let Some((mut r, _h)) = renderer() else { return };
    // SNES 256×224 at Integer: 4 pixels a line. Alternating line colours, so both beams of a pixel matter.
    let rows = [0x202020u32, 0xc0c0c0, 0x606060, 0xffffff];
    let f = frame(256, 224, |_, y| rows[(y % 4) as usize]);
    let shot = draw(&mut r, "snes", &f, 4.0 / 3.0, &settings(&[("effect", "scanlines")]));
    let px = 4.0;
    for y in 92 + 40..92 + 72 {
        // Line-space position of this row's centre; lines from the picture's top at y 92.
        let ly = (y - 92) as f32 / px + 0.5 / px - 0.5;
        let k0 = ly.floor();
        let v = |k: f32| (rows[(k as i32).rem_euclid(4) as usize] & 0xff) as f32 / 255.0;
        let want = fx::enc(fx::scanline(ly, v(k0), v(k0 + 1.0), px));
        let got = shot.at(600, y)[1];
        assert!((got - want).abs() <= 2.0 / 255.0, "row {y}: GPU {got}, reference {want}");
    }
}

#[test]
fn the_lcd_grid_darkens_the_start_of_each_pixel_and_keeps_its_middle() {
    let Some((mut r, _h)) = renderer() else { return };
    // GBA 240×160 at Integer: 5×, picture at (20, 140). A flat colour.
    let f = frame(240, 160, |_, _| 0x80c060);
    let plain = draw(&mut r, "gba", &f, 1.5, &settings(&[]));
    let grid = draw(&mut r, "gba", &f, 1.5, &settings(&[("effect", "grid")]));
    let (x0, y0) = (20 + 50 * 5, 140 + 40 * 5);
    let g = |dx: u32, dy: u32| fx::lin(grid.at(x0 + dx, y0 + dy)[1]);
    let p = fx::lin(plain.at(x0 + 2, y0 + 2)[1]);
    // The gap (first column and row of each texel) is darker; the cell's middle a little brighter (the gain).
    assert!(g(0, 2) < 0.6 * p && g(2, 0) < 0.6 * p, "gap {} {} vs {p}", g(0, 2), g(2, 0));
    assert!((g(2, 2) / p - fx::LCD_GAIN).abs() < 0.03, "cell {} vs {p}", g(2, 2));
    assert_eq!(g(3, 3), g(2, 2), "the cell is flat");
    // GBA colours: white stays nearly white, a middle grey gets darker.
    let gray = frame(240, 160, |x, _| if x < 120 { 0xffffff } else { 0x808080 });
    let off = draw(&mut r, "gba", &gray, 1.5, &settings(&[("effect", "grid")]));
    let on = draw(&mut r, "gba", &gray, 1.5, &settings(&[("effect", "grid"), ("lcd_colour", "on")]));
    let (w, m) = ((20 + 10 * 5 + 2, 302), (20 + 200 * 5 + 2, 302));
    assert!(on.at(w.0, w.1)[1] > 0.95 && on.at(m.0, m.1)[1] < off.at(m.0, m.1)[1] - 0.05, "{:?} {:?}", on.at(w.0, w.1), on.at(m.0, m.1));
    // Not on other consoles, and not while the emulator corrects colours itself.
    let gbc = draw(&mut r, "gbc", &gray, 1.5, &settings(&[("effect", "grid"), ("lcd_colour", "on")]));
    let plain_gbc = draw(&mut r, "gbc", &gray, 1.5, &settings(&[("effect", "grid")]));
    assert_eq!(gbc.at(m.0, m.1), plain_gbc.at(m.0, m.1));
    let mut core = settings(&[("effect", "grid"), ("lcd_colour", "on")]);
    core.core_colour = true;
    let stepped_back = draw(&mut r, "gba", &gray, 1.5, &core);
    assert_eq!(stepped_back.at(m.0, m.1), off.at(m.0, m.1));
}

#[test]
fn simpletex_matches_reference_keeps_brightness_avoids_moire_and_combines_with_gba_colours() {
    let Some((mut r, _h)) = renderer() else { return };
    // 1. GBA 240×160 at 1240×1080 Integer (5×, picture at (20, 140)): GPU matches CPU reference bit-accurately.
    let colour = 0x80c060u32;
    let src_rgb = [0x80 as f32 / 255.0, 0xc0 as f32 / 255.0, 0x60 as f32 / 255.0];
    let f = frame(240, 160, |_, _| colour);
    let plain = draw(&mut r, "gba", &f, 1.5, &settings(&[("sharpness", "crisp")]));
    let grid = draw(&mut r, "gba", &f, 1.5, &settings(&[("sharpness", "sharp"), ("effect", "grid")]));
    let st = draw(&mut r, "gba", &f, 1.5, &settings(&[("sharpness", "crisp"), ("effect", "simpletex")]));

    let (x0, y0) = (20u32, 140u32);
    let lin_src = src_rgb.map(fx::lin);
    let mut cell_values = Vec::new();
    for dy in 0..10u32 {
        for dx in 0..10u32 {
            let (px, py) = (50 * 5 + dx, 40 * 5 + dy);
            let cx = fx::lcd_gap_cover((px as f32 + 0.5) / 5.0, 5.0, fx::SIMPLETEX_GAP);
            let cy = fx::lcd_gap_cover((py as f32 + 0.5) / 5.0, 5.0, fx::SIMPLETEX_GAP);
            let want = fx::simpletex_apply(lin_src, cx, cy, 5.0, [px as f32 + 0.5, py as f32 + 0.5]).map(fx::enc);
            let got = st.at(x0 + px, y0 + py);
            for ch in 0..3 {
                assert!((got[ch] - want[ch]).abs() <= 2.0 / 255.0, "pixel ({px},{py}) ch {ch}: GPU {} vs ref {}", got[ch], want[ch]);
            }
            if dx % 5 >= 1 && dy % 5 >= 1 {
                cell_values.push(got[1]);
            }
        }
    }
    // Procedural micro-texture varies gently inside flat cells (Clean and LCD grid are completely flat inside cells).
    let cell_hi = cell_values.iter().cloned().fold(0.0f32, f32::max);
    let cell_lo = cell_values.iter().cloned().fold(9.0f32, f32::min);
    assert!(cell_hi - cell_lo > 0.015 && cell_hi - cell_lo < 0.12, "subtle interior paper grain expected: {cell_lo}..{cell_hi}");

    // 2. Non-darkening brightness on 1920×1080 Aspect (1620×1080 = 6.75× fractional scale) with zero Moiré beating.
    let (fw, fh) = (1920u32, 1080u32);
    let render_1080 = |r: &mut Renderer, system: &str, f: &Frame, s: &VideoSettings| -> Vec<u8> {
        r.set_frame_source(system, &[]);
        r.upload(f);
        r.render_offscreen(fw, fh, 1.5, s)
    };
    let at_1080 = |buf: &[u8], x: u32, y: u32| -> [f32; 3] {
        let i = ((y * fw + x) * 4) as usize;
        [0, 1, 2].map(|c| buf[i + c] as f32 / 255.0)
    };
    let flat_grey = frame(240, 160, |_, _| 0x909090);
    let clean_1080 = render_1080(&mut r, "gba", &flat_grey, &settings(&[("scaling", "aspect"), ("sharpness", "crisp")]));
    let grid_1080 = render_1080(&mut r, "gba", &flat_grey, &settings(&[("scaling", "aspect"), ("sharpness", "sharp"), ("effect", "grid")]));
    let st_1080 = render_1080(&mut r, "gba", &flat_grey, &settings(&[("scaling", "aspect"), ("sharpness", "crisp"), ("effect", "simpletex")]));
    // Picture at Aspect on 1920×1080 is 1620×1080 at x=150..1770, y=0..1080 (27 output px per 4 game texels).
    let mean_lin = |buf: &[u8]| -> f32 {
        let mut s = 0.0f64;
        let mut n = 0usize;
        for y in 200..470u32 {
            for x in 420..690u32 {
                s += fx::lin(at_1080(buf, x, y)[1]) as f64;
                n += 1;
            }
        }
        (s / n as f64) as f32
    };
    let (l_clean, l_grid, l_st) = (mean_lin(&clean_1080), mean_lin(&grid_1080), mean_lin(&st_1080));
    assert!((l_st / l_clean - 1.0).abs() < 0.025, "SimpleTex must keep Clean's brightness at 6.75x (clean={l_clean}, simpletex={l_st})");
    assert!(l_st > l_grid * 1.12, "SimpleTex must stay clearly brighter than LCD grid (simpletex={l_st}, grid={l_grid})");
    // 27-pixel block means across the fractional 6.75x width must stay uniform (no Moiré bands).
    let blocks: Vec<f32> = (0..16)
        .map(|b| {
            let mut s = 0.0f32;
            for y in 300..354u32 {
                for dx in 0..27u32 {
                    s += fx::lin(at_1080(&st_1080, 300 + b * 27 + dx, y)[1]);
                }
            }
            s / (54.0 * 27.0)
        })
        .collect();
    let spread = blocks.iter().cloned().fold(0.0f32, f32::max) - blocks.iter().cloned().fold(9.0f32, f32::min);
    assert!(spread / l_st < 0.015, "6.75x fractional SimpleTex blocks beat by {:.2}% (Moiré)", spread / l_st * 100.0);

    // 3. Pure OLED black stays strictly black (no grey grain on black).
    let black = frame(240, 160, |_, _| 0x000000);
    let st_black = render_1080(&mut r, "gba", &black, &settings(&[("scaling", "aspect"), ("sharpness", "crisp"), ("effect", "simpletex")]));
    assert!(st_black.chunks_exact(4).all(|p| p[0] == 0 && p[1] == 0 && p[2] == 0), "black must remain pure OLED black");

    // 4. Combines seamlessly with GBA LCD colours, stays off on other consoles and when core_colour is on.
    let split = frame(240, 160, |x, _| if x < 120 { 0xffffff } else { 0x808080 });
    let off = draw(&mut r, "gba", &split, 1.5, &settings(&[("sharpness", "crisp"), ("effect", "simpletex")]));
    let on = draw(&mut r, "gba", &split, 1.5, &settings(&[("sharpness", "crisp"), ("effect", "simpletex"), ("lcd_colour", "on")]));
    let (w, m) = ((20 + 10 * 5 + 2, 302), (20 + 200 * 5 + 2, 302));
    assert!(on.at(w.0, w.1)[1] > 0.90 && on.at(m.0, m.1)[1] < off.at(m.0, m.1)[1] - 0.05, "{:?} {:?}", on.at(w.0, w.1), on.at(m.0, m.1));
    let gbc = draw(&mut r, "gbc", &split, 1.5, &settings(&[("sharpness", "crisp"), ("effect", "simpletex"), ("lcd_colour", "on")]));
    let plain_gbc = draw(&mut r, "gbc", &split, 1.5, &settings(&[("sharpness", "crisp"), ("effect", "simpletex")]));
    assert_eq!(gbc.at(m.0, m.1), plain_gbc.at(m.0, m.1));
    let mut core = settings(&[("sharpness", "crisp"), ("effect", "simpletex"), ("lcd_colour", "on")]);
    core.core_colour = true;
    let stepped_back = draw(&mut r, "gba", &split, 1.5, &core);
    assert_eq!(stepped_back.at(m.0, m.1), off.at(m.0, m.1));

    // Also verify SimpleTex works with Integer, Fullscreen, and Screen frame without error.
    for extra in [&[("scaling", "native")][..], &[("scaling", "fullscreen")], &[("scaling", "native"), ("frame", "wide")]] {
        let mut s = settings(&[("sharpness", "crisp"), ("effect", "simpletex"), ("lcd_colour", "on")]);
        for (k, v) in extra {
            assert!(s.set(k, v));
        }
        let out = render_1080(&mut r, "gba", &f, &s);
        assert!(out.chunks_exact(4).any(|p| p[1] > 100), "SimpleTex with {extra:?} must draw visible game pixels");
    }
    let _ = (plain, grid);
}

/// SimpleTex's paper grain is one lookup into a baked tile (`fx::simpletex_grain_tile`) per display pixel, not a hash
/// per pixel (32-bit integer multiplies stall small mobile GPUs): every pixel across two tile seams matches the CPU
/// reference, the picture repeats with the tile, and the grain's texture unit leaves the game's texture alone.
#[test]
fn simpletex_reads_its_grain_from_one_seamless_tile_and_leaves_the_game_texture_alone() {
    let Some((mut r, _h)) = renderer() else { return };
    // GBA 240×160 at 1240×1080 Integer: 5×, picture at (20, 140), 1200×800.
    let src = [0xb0 as f32 / 255.0, 0xa8 as f32 / 255.0, 0x90 as f32 / 255.0];
    let f = frame(240, 160, |_, _| 0xb0a890);
    let crisp = settings(&[("sharpness", "crisp")]);
    let simpletex = settings(&[("sharpness", "crisp"), ("effect", "simpletex")]);
    let clean_before = draw(&mut r, "gba", &f, 1.5, &crisp);
    let st = draw(&mut r, "gba", &f, 1.5, &simpletex);
    let (x0, y0, n) = (20u32, 140u32, fx::SIMPLETEX_GRAIN_SIZE as u32);
    let lin_src = src.map(fx::lin);
    for py in n - 10..2 * n + 10 {
        let cy = fx::lcd_gap_cover((py as f32 + 0.5) / 5.0, 5.0, fx::SIMPLETEX_GAP);
        for px in 0..2 * n + 10 {
            let cx = fx::lcd_gap_cover((px as f32 + 0.5) / 5.0, 5.0, fx::SIMPLETEX_GAP);
            let want = fx::simpletex_apply(lin_src, cx, cy, 5.0, [px as f32 + 0.5, py as f32 + 0.5]).map(fx::enc);
            let got = st.at(x0 + px, y0 + py);
            for ch in 0..3 {
                assert!((got[ch] - want[ch]).abs() <= 2.0 / 255.0, "pixel ({px},{py}) ch {ch}: GPU {} vs tile reference {}", got[ch], want[ch]);
            }
        }
    }
    // The grid repeats every 5 pixels, the grain every tile: the whole look repeats every 5 tiles (640 pixels), up to
    // one step of the grid's rounding.
    let near = |a: [f32; 3], b: [f32; 3]| (0..3).all(|ch| (a[ch] - b[ch]).abs() <= 1.5 / 255.0);
    for py in 0..160 {
        for px in 0..560 {
            let here = st.at(x0 + px, y0 + py);
            assert!(near(here, st.at(x0 + px + 5 * n, y0 + py)), "({px},{py}) vs one period right");
            assert!(near(here, st.at(x0 + px, y0 + py + 5 * n)), "({px},{py}) vs one period down");
        }
    }
    // Switching Looks back and forth keeps the game's texture on unit 0 and the grain on its own.
    let clean_after = draw(&mut r, "gba", &f, 1.5, &crisp);
    assert!(clean_before.0 == clean_after.0, "Clean changed after a SimpleTex frame");
    let other = frame(240, 160, |x, _| if x < 120 { 0x203040 } else { 0xf0e0d0 });
    let st_other = draw(&mut r, "gba", &other, 1.5, &simpletex);
    let clean_other = draw(&mut r, "gba", &other, 1.5, &crisp);
    assert!(st_other.at(x0 + 50, y0 + 300)[2] < 0.4 && st_other.at(x0 + 900, y0 + 300)[0] > 0.8, "SimpleTex must show the new frame");
    assert_eq!(clean_other.at(x0 + 52, y0 + 302), [0x20, 0x30, 0x40].map(|c| c as f32 / 255.0));
    assert!(draw(&mut r, "gba", &f, 1.5, &simpletex).0 == st.0, "SimpleTex drew differently the second time");
}

/// Trinitron's aperture grille picks each display column's colour by its position mod 3: exact R, G, B triads across
/// the whole width of the picture, far from the left edge too.
#[test]
fn trinitron_grille_columns_cycle_red_green_blue_across_the_whole_picture() {
    let Some((mut r, _h)) = renderer() else { return };
    // SNES 256×224 at Integer: 4×, picture at (108, 92), 1024×896.
    let f = frame(256, 224, |_, _| 0xc0c0c0);
    let shot = draw(&mut r, "snes", &f, 256.0 / 224.0, &settings(&[("sharpness", "crisp"), ("effect", "trinitron")]));
    let (x0, y0) = (108u32, 92u32);
    for y in [2u32, 402, 890] {
        for col in 0..1024u32 {
            let c = shot.at(x0 + col, y0 + y);
            let lead = (0..3).max_by(|a, b| c[*a].total_cmp(&c[*b])).unwrap();
            let rest = (0..3).filter(|ch| *ch != lead).map(|ch| c[ch]).fold(0.0f32, f32::max);
            assert!(lead == (col % 3) as usize && c[lead] > rest + 0.02, "column {col} row {y}: {c:?} should lead with channel {}", col % 3);
        }
    }
}

#[test]
fn the_crt_mask_alternates_by_column_and_stays_neutral() {
    let Some((mut r, _h)) = renderer() else { return };
    let f = frame(256, 224, |_, _| 0xc0c0c0);
    let shot = draw(&mut r, "snes", &f, 4.0 / 3.0, &settings(&[("effect", "crt")]));
    let (a, b) = (shot.at(600, 500), shot.at(601, 500));
    assert!(a[1] < a[0] && b[1] > b[0], "magenta then green: {a:?} {b:?}");
    let pair = [0, 1, 2].map(|c| (fx::lin(a[c]) + fx::lin(b[c])) / 2.0);
    assert!((pair[0] - pair[1]).abs() < 0.01 && (pair[1] - pair[2]).abs() < 0.01, "a pair is grey: {pair:?}");
}

#[test]
fn trinitron_matches_reference_stays_bright_adapts_scanlines_with_rgb_grille_and_halation() {
    let Some((mut r, _h)) = renderer() else { return };

    // 1. SNES 256×224 at Integer (4× vertical, 4× horizontal at 256:224, picture at (108, 92)):
    //    GPU output matches CPU reference bit-accurately across rows and 3-column RGB aperture grille columns.
    let rows = [0x242424u32, 0xb8b8b8, 0x606060, 0xf0f0f0];
    let f = frame(256, 224, |_, y| rows[(y % 4) as usize]);
    let shot = draw(&mut r, "snes", &f, 256.0 / 224.0, &settings(&[("sharpness", "crisp"), ("effect", "trinitron")]));
    let (x0, y0) = (108u32, 92u32);
    let px = 4.0f32;
    for y in 40..64u32 {
        let ly = (y as f32 + 0.5) / px - 0.5;
        let k0 = ly.floor();
        let row_lin = |k: f32| {
            let e = (rows[(k as i32).rem_euclid(4) as usize] & 0xff) as f32 / 255.0;
            [fx::lin(e); 3]
        };
        let (c0, c1) = (row_lin(k0), row_lin(k0 + 1.0));
        for col in 300..306u32 {
            let want = fx::trinitron_apply(ly, c0, c1, px, col, px).map(|v| fx::enc(v.clamp(0.0, 1.0)));
            let got = shot.at(x0 + col, y0 + y);
            for ch in 0..3 {
                assert!((got[ch] - want[ch]).abs() <= 2.0 / 255.0, "Trinitron ({col},{y}) ch {ch}: GPU {} vs ref {}", got[ch], want[ch]);
            }
        }
    }

    // 2. 1920×1080 Aspect (4:3 = 1440×1080 at x=240..1680, y=0..1080; 4.5× fractional 320×240):
    //    bright OLED output, zero Moiré beating, adaptive scanlines, neutral 3-column RGB aperture grille,
    //    subtle horizontal halation, and pure OLED black.
    let (fw, fh) = (1920u32, 1080u32);
    let render_1080 = |r: &mut Renderer, system: &str, f: &Frame, s: &VideoSettings| -> Vec<u8> {
        r.set_frame_source(system, &[]);
        r.upload(f);
        r.render_offscreen(fw, fh, 4.0 / 3.0, s)
    };
    let at_1080 = |buf: &[u8], x: u32, y: u32| -> [f32; 3] {
        let i = ((y * fw + x) * 4) as usize;
        [0, 1, 2].map(|c| buf[i + c] as f32 / 255.0)
    };
    let flat_grey = frame(320, 240, |_, _| 0x808080);
    let clean_1080 = render_1080(&mut r, "psx", &flat_grey, &settings(&[("scaling", "aspect"), ("sharpness", "crisp")]));
    let oldtv_1080 = render_1080(&mut r, "psx", &flat_grey, &settings(&[("scaling", "aspect"), ("sharpness", "crisp"), ("effect", "crt")]));
    let trin_1080 = render_1080(&mut r, "psx", &flat_grey, &settings(&[("scaling", "aspect"), ("sharpness", "crisp"), ("effect", "trinitron")]));

    // Mean linear and perceptual brightness over a multiple of 9 rows (2 lines) × 3 cols (1 RGB triad).
    let mean_lin_enc = |buf: &[u8]| -> (f32, f32) {
        let (mut sl, mut se, mut n) = (0.0f64, 0.0f64, 0usize);
        for y in 270..540u32 {
            for x in 600..870u32 {
                let p = at_1080(buf, x, y);
                let l = (fx::lin(p[0]) + fx::lin(p[1]) + fx::lin(p[2])) / 3.0;
                let e = (p[0] + p[1] + p[2]) / 3.0;
                sl += l as f64;
                se += e as f64;
                n += 1;
            }
        }
        ((sl / n as f64) as f32, (se / n as f64) as f32)
    };
    let ((l_clean, e_clean), (l_old, e_old), (l_trin, e_trin)) = (mean_lin_enc(&clean_1080), mean_lin_enc(&oldtv_1080), mean_lin_enc(&trin_1080));
    assert!(l_trin > l_old * 1.12, "Trinitron must stay clearly brighter than Old TV in linear light (trin={l_trin}, oldtv={l_old})");
    assert!(e_trin > e_old * 1.03, "Trinitron must stay perceptually brighter than Old TV (trin={e_trin}, oldtv={e_old})");
    assert!(e_trin > e_clean * 0.96, "Trinitron must stay bright on 1080p OLED (trin={e_trin}, clean={e_clean})");

    // Fractional 4.5× Moiré check: 9-pixel (2-line) blocks stay uniform within 1%.
    let blocks: Vec<f32> = (10..90u32)
        .map(|b| {
            let mut s = 0.0f32;
            for dy in 0..9u32 {
                for dx in 0..3u32 {
                    s += fx::lin(at_1080(&trin_1080, 600 + dx, b * 9 + dy)[1]);
                }
            }
            s / 27.0
        })
        .collect();
    let spread = blocks.iter().cloned().fold(0.0f32, f32::max) - blocks.iter().cloned().fold(9.0f32, f32::min);
    assert!(spread / l_trin < 0.01, "4.5x fractional Trinitron blocks beat by {:.2}% (Moiré)", spread / l_trin * 100.0);

    // 3-column vertical RGB Aperture Grille alternates R, G, B and averages exact neutral grey.
    // Picture left edge is x = 240, so x = 600 is col 360 (360 % 3 == 0 -> Red).
    let (mr, mg, mb) = (at_1080(&trin_1080, 600, 360), at_1080(&trin_1080, 601, 360), at_1080(&trin_1080, 602, 360));
    assert!(mr[0] > mr[1] && mg[1] > mg[0] && mb[2] > mb[0], "R, G, B aperture grille columns: {mr:?} {mg:?} {mb:?}");
    let triad = [0, 1, 2].map(|c| (fx::lin(mr[c]) + fx::lin(mg[c]) + fx::lin(mb[c])) / 3.0);
    assert!((triad[0] - triad[1]).abs() < 0.01 && (triad[1] - triad[2]).abs() < 0.01, "RGB triad must average neutral grey: {triad:?}");

    // Adaptive beam dynamics: dark region has deep scanline modulation, bright region blooms much wider.
    let split = frame(320, 240, |_, y| if y < 120 { 0x303030 } else { 0xe8e8e8 });
    let split_1080 = render_1080(&mut r, "psx", &split, &settings(&[("scaling", "aspect"), ("sharpness", "crisp"), ("effect", "trinitron")]));
    let col_ratio = |y0: u32, y1: u32| -> f32 {
        let vals: Vec<f32> = (y0..y1)
            .map(|y| (0..3u32).map(|dx| fx::lin(at_1080(&split_1080, 600 + dx, y)[1])).sum::<f32>() / 3.0)
            .collect();
        let hi = vals.iter().cloned().fold(0.0f32, f32::max);
        let lo = vals.iter().cloned().fold(9.0f32, f32::min);
        lo / hi
    };
    let (dark_ratio, bright_ratio) = (col_ratio(200, 236), col_ratio(700, 736));
    assert!(dark_ratio < 0.15, "dark lines must have deep scanline gaps: {dark_ratio}");
    assert!(bright_ratio > 0.55 && bright_ratio < 0.96, "bright lines must bloom wide yet keep subtle lines: {bright_ratio}");
    assert!(bright_ratio > dark_ratio * 3.0, "scanlines must adapt strongly to brightness (dark={dark_ratio}, bright={bright_ratio})");

    // Subtle horizontal phosphor halation: a bright vertical bar spills gently onto adjacent dark texels,
    // while far-away black remains pure #000000 OLED black.
    let bar = frame(320, 240, |x, _| if (150..170).contains(&x) { 0xffffff } else { 0x000000 });
    let bar_1080 = render_1080(&mut r, "psx", &bar, &settings(&[("scaling", "aspect"), ("sharpness", "crisp"), ("effect", "trinitron")]));
    let bar_clean = render_1080(&mut r, "psx", &bar, &settings(&[("scaling", "aspect"), ("sharpness", "crisp")]));
    // Picture left edge is x=240, 4.5 px/texel -> texel 170 starts at x = 240 + 170*4.5 = 1005; 2 px right (x = 1007)
    // is outside Clean's crisp edge yet receives Trinitron's subtle hugging horizontal phosphor glow.
    let halo_px = at_1080(&bar_1080, 1007, 542)[1];
    let clean_px = at_1080(&bar_clean, 1007, 542)[1];
    assert!(clean_px < 0.01 && halo_px > 0.04 && halo_px < 0.35, "subtle horizontal phosphor glow beside bright bar: clean={clean_px}, trinitron={halo_px}");
    // Far from the bar: strictly pure #000000 OLED black.
    assert_eq!(at_1080(&bar_1080, 300, 542), [0.0, 0.0, 0.0], "far black must remain pure OLED black");

    // All-black frame stays strictly [0, 0, 0] everywhere.
    let black = frame(320, 240, |_, _| 0x000000);
    let trin_black = render_1080(&mut r, "psx", &black, &settings(&[("scaling", "aspect"), ("sharpness", "crisp"), ("effect", "trinitron")]));
    assert!(trin_black.chunks_exact(4).all(|p| p[0] == 0 && p[1] == 0 && p[2] == 0), "black must remain pure OLED black");

    // Works cleanly with Integer, Fullscreen, Screen frame and TATE orientation.
    for extra in [&[("scaling", "native")][..], &[("scaling", "fullscreen")], &[("scaling", "native"), ("frame", "crt")], &[("orientation", "right")]] {
        let mut s = settings(&[("sharpness", "crisp"), ("effect", "trinitron")]);
        for (k, v) in extra {
            assert!(s.set(k, v));
        }
        let out = render_1080(&mut r, "snes", &flat_grey, &s);
        assert!(out.chunks_exact(4).any(|p| p[1] > 100), "Trinitron with {extra:?} must draw visible game pixels");
    }
}

#[test]
fn a_3d_core_rendering_at_twice_its_lines_gets_the_consoles_lines() {
    let Some((mut r, _h)) = renderer() else { return };
    use glow::HasContext;
    // N64 at 640×480 through the hardware path: 240 lines of 3.875 px at Aspect, not 480 of 1.94 (which fade out).
    let rgba: Vec<u8> = (0..640 * 480).flat_map(|_| [128u8, 128, 128, 255]).collect();
    r.set_frame_source("n64", &[]);
    unsafe {
        let gl = r.gl();
        let tex = gl.create_texture().unwrap();
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, 640, 480, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&rgba));
        r.copy_texture(tex, 640, 480, false);
        r.gl().delete_texture(tex);
    }
    let shot = Shot(r.render_offscreen(W, H, 4.0 / 3.0, &settings(&[("scaling", "aspect"), ("effect", "scanlines")])));
    let column: Vec<f32> = (540..549).map(|y| shot.at(620, y)[1]).collect();
    let (hi, lo) = (column.iter().cloned().fold(0.0, f32::max), column.iter().cloned().fold(9.0, f32::min));
    assert!(hi - lo > 0.15, "lines at the console's 240: {column:?}");
}

/// A Game Boy frame in four colours, one per quarter: red top left, green top right, blue bottom left, white bottom
/// right.
fn quarters() -> Frame {
    frame(160, 144, |x, y| match (x < 80, y < 72) {
        (true, true) => 0xff0000,
        (false, true) => 0x00ff00,
        (true, false) => 0x0000ff,
        (false, false) => 0xffffff,
    })
}

/// The colour of a shot's pixel as 0xRRGGBB.
fn rgb(s: &Shot, x: u32, y: u32) -> u32 {
    let c = s.at(x, y).map(|v| (v * 255.0).round() as u32);
    c[0] << 16 | c[1] << 8 | c[2]
}

#[test]
fn a_turned_picture_stands_upright_for_the_pocket_held_that_way() {
    let Some((mut r, _h)) = renderer() else { return };
    let f = quarters();
    // Held turned right, the picture is drawn a quarter counter-clockwise, 6x of its 144x160 turned shape: 864x960 at
    // (188, 60). Its top (red, green) runs down the left side, green at the top.
    let right = draw(&mut r, "gb", &f, 160.0 / 144.0, &settings(&[("orientation", "right")]));
    let rect = r.placement(W, H, 160.0 / 144.0, &settings(&[("orientation", "right")])).unwrap().0;
    assert_eq!((rect.x, rect.y, rect.w, rect.h), (188, 60, 864, 960));
    let corners = |s: &Shot| [rgb(s, 200, 70), rgb(s, 1040, 70), rgb(s, 200, 1010), rgb(s, 1040, 1010)];
    assert_eq!(corners(&right), [0x00ff00, 0xffffff, 0xff0000, 0x0000ff], "top left, top right, bottom left, bottom right");
    // Turned left, the other way: red top right.
    let left = draw(&mut r, "gb", &f, 160.0 / 144.0, &settings(&[("orientation", "left")]));
    assert_eq!(corners(&left), [0x0000ff, 0xff0000, 0xffffff, 0x00ff00]);
    // Beside it the panel stays black, and every texel is a whole 6x6 block (Sharp, whole scale on both sides).
    assert_eq!((rgb(&right, 187, 500), rgb(&right, 1052, 500), rgb(&right, 600, 59)), (0, 0, 0));
    for y in 60..60 + 960 {
        let at = |x| rgb(&right, x, y);
        // The edge between red and green lies 80 texels (480 px) from the rectangle's bottom: rows 60..540 green.
        assert_eq!(at(400), if y < 540 { 0x00ff00 } else { 0xff0000 }, "row {y}");
    }
}

#[test]
fn a_cores_own_turn_and_the_pockets_add_up() {
    let Some((mut r, _h)) = renderer() else { return };
    let f = quarters();
    let plain = draw(&mut r, "gb", &f, 0.0, &settings(&[]));
    // The core turns its picture a quarter (SET_ROTATION 1); the Pocket held turned left turns it back: as it is.
    r.set_rotation(1);
    let both = draw(&mut r, "gb", &f, 0.0, &settings(&[("orientation", "left")]));
    for (x, y) in [(70, 50), (1170, 50), (70, 1030), (1170, 1030), (620, 540), (30, 540)] {
        assert_eq!(rgb(&both, x, y), rgb(&plain, x, y), "({x}, {y})");
    }
    // The core's turn alone: upright for a Pocket held as usual, green top left.
    let core = draw(&mut r, "gb", &f, 0.0, &settings(&[]));
    assert_eq!(rgb(&core, 200, 70), 0x00ff00);
    r.set_rotation(0);
}

#[test]
fn scanlines_turn_with_the_picture() {
    let Some((mut r, _h)) = renderer() else { return };
    // SNES 256x224, alternating dark and bright lines; held turned right the lines run down the panel: the colour
    // changes across a panel row and stays down a panel column.
    let f = frame(256, 224, |_, y| if y % 2 == 0 { 0x303030 } else { 0xe0e0e0 });
    let shot = draw(&mut r, "snes", &f, 4.0 / 3.0, &settings(&[("effect", "scanlines"), ("orientation", "right")]));
    let across: Vec<f32> = (600..616).map(|x| shot.at(x, 540)[1]).collect();
    let (hi, lo) = (across.iter().cloned().fold(0.0, f32::max), across.iter().cloned().fold(9.0, f32::min));
    assert!(hi - lo > 0.3, "lines across the panel: {across:?}");
    let down: Vec<f32> = (500..580).map(|y| shot.at(605, y)[1]).collect();
    let spread = down.iter().cloned().fold(0.0, f32::max) - down.iter().cloned().fold(9.0, f32::min);
    assert!(spread < 0.02, "each line is even along its length: {down:?}");
}

#[test]
fn smooth_pixels_round_a_stair_and_leave_flat_areas_and_straight_edges_alone() {
    let Some((mut r, _h)) = renderer() else { return };
    // SNES 256×224 at Integer (4×, from x 108, y 92): the left half dark with a one-texel stair going up to the
    // right (a 45° edge), and a straight vertical edge further right.
    let (dark, light) = (0x202020u32, 0xe0e0e0u32);
    let f = frame(256, 224, |x, y| {
        let stair = x as i32 - 100 >= y as i32 - 100;
        if x >= 200 { dark } else if stair { light } else { dark }
    });
    let plain = draw(&mut r, "snes", &f, 256.0 / 224.0, &settings(&[("frame", "none"), ("effect", "none")]));
    let smooth = draw(&mut r, "snes", &f, 256.0 / 224.0, &settings(&[("frame", "none"), ("effect", "smooth")]));
    let (x0, y0) = (108u32, 92u32);
    let px = |s: &Shot, tx: u32, ty: u32, dx: u32, dy: u32| s.at(x0 + tx * 4 + dx, y0 + ty * 4 + dy)[1];
    // Texel (99, 100) is a dark step of the stair, light above and to its right: its upper-right corner (a triangle with legs of half a texel) takes that
    // light, its lower-left corner stays dark, the cut running through the middle.
    assert!(px(&smooth, 99, 100, 3, 0) > 0.5 && px(&plain, 99, 100, 3, 0) < 0.2, "upper right: lit by the neighbours");
    assert!(px(&smooth, 99, 100, 0, 3) < 0.2, "lower left stays dark");
    // Flat areas and the straight edge are identical.
    for (tx, ty) in [(30, 150), (150, 40), (199, 120), (200, 120), (230, 10)] {
        for (dx, dy) in [(0, 0), (3, 3), (1, 2)] {
            let (a, b) = (px(&plain, tx, ty, dx, dy), px(&smooth, tx, ty, dx, dy));
            assert!((a - b).abs() < 2.0 / 255.0, "texel {tx},{ty}+{dx},{dy}: {a} vs {b}");
        }
    }
    // On the stair the picture changed somewhere inside the texel.
    let changed = (0..4).flat_map(|dy| (0..4).map(move |dx| (dx, dy))).filter(|&(dx, dy)| (px(&plain, 99, 100, dx, dy) - px(&smooth, 99, 100, dx, dy)).abs() > 0.1).count();
    assert!((2..=6).contains(&changed), "{changed} of 16 pixels changed in the stair's texel");
}

#[test]
fn soft_glow_lights_the_dark_next_to_bright_and_keeps_far_dark_and_flat_grey() {
    let Some((mut r, _h)) = renderer() else { return };
    // A white square in the middle of black, and a flat dark grey: below the knee. Square texels (aspect 256:224).
    let sq = frame(256, 224, |x, y| if (96..160).contains(&x) && (64..160).contains(&y) { 0xffffff } else { 0x000000 });
    let plain = draw(&mut r, "snes", &sq, 256.0 / 224.0, &settings(&[("frame", "none"), ("effect", "none")]));
    let glow = draw(&mut r, "snes", &sq, 256.0 / 224.0, &settings(&[("frame", "none"), ("effect", "softglow")]));
    // Just outside the square (1.5 texels from its edge): lit; far away (corner of the picture): black.
    let (x, y) = (108 + 160 * 4 + 6, 92 + 112 * 4);
    assert!(plain.at(x, y)[1] < 0.01 && glow.at(x, y)[1] > 0.05, "halo: {} vs {}", plain.at(x, y)[1], glow.at(x, y)[1]);
    assert!(glow.at(108 + 4, 92 + 4)[1] < 0.01, "far corner stays black");
    let grey = frame(256, 224, |_, _| 0x333333);
    let g = draw(&mut r, "snes", &grey, 256.0 / 224.0, &settings(&[("frame", "none"), ("effect", "softglow")]));
    let p = draw(&mut r, "snes", &grey, 256.0 / 224.0, &settings(&[("frame", "none"), ("effect", "none")]));
    assert!((g.at(600, 500)[1] - p.at(600, 500)[1]).abs() < 2.0 / 255.0, "a dark flat grey is untouched");
}


/// A bezel set made for 640x480 handhelds whose screen sits off the middle: the frame red, the name band 53 rows below the
/// game (`"bottom":53`), the hole clear. `damaged`: only the PNG's header is kept, the picture is gone.
fn off_centre_set(damaged: bool) -> tempfile::TempDir {
    let dir = tempfile::Builder::new().prefix("bezel-offcentre-").tempdir().unwrap();
    let set = dir.path().join("grids/systems");
    std::fs::create_dir_all(&set).unwrap();
    let (w, h) = (640u32, 480u32);
    let px: Vec<u8> = (0..h).flat_map(|y| (0..w).flat_map(move |_| if y < 427 { [0, 0, 0, 0] } else { [255, 0, 0, 255] })).collect();
    let mut png = Vec::new();
    let mut enc = png::Encoder::new(&mut png, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&px).unwrap();
    if damaged {
        // The header still says 640x480; the picture itself is gone.
        png.truncate(40);
    }
    std::fs::write(set.join("gba-640x480.png"), png).unwrap();
    std::fs::write(set.join("gba-640x480.info"), r#"{"width":640,"height":480,"top":0,"left":0,"bottom":53,"right":0}"#).unwrap();
    dir
}

/// The GBA picture in a set whose screen sits off the middle, as a player sees it on a 640x480 screen with Aspect: the
/// game from the top row down, the whole red name band below it, and touch where the game is. A damaged set's picture:
/// the game centred as without the set, and touch with it.
#[test]
fn a_bezel_set_with_its_screen_off_the_middle_shows_the_game_in_its_window() {
    let Some((mut r, _h)) = renderer() else { return };
    let (vw, vh) = (640u32, 480u32);
    let green = frame(240, 160, |_, _| 0x00ff00);
    let s = settings(&[("frame", "auto"), ("scaling", "aspect")]);
    let rgb = |shot: &[u8], x: u32, y: u32| {
        let i = ((y * vw + x) * 4) as usize;
        (shot[i], shot[i + 1], shot[i + 2])
    };
    let set = off_centre_set(false);
    r.set_frame_source("gba", &[set.path().to_path_buf()]);
    r.upload(&green);
    let shot = r.render_offscreen(vw, vh, 1.5, &s);
    for y in [0, 1, 200, 425] {
        assert_eq!(rgb(&shot, 320, y), (0, 255, 0), "the game at row {y}");
    }
    for y in [428, 453, 479] {
        let (red, g, _) = rgb(&shot, 320, y);
        assert!(red > 200 && g < 40, "the band at row {y}: {:?}", rgb(&shot, 320, y));
    }
    let p = r.picture(vw, vh, 1.5, &s).unwrap();
    assert_eq!((p.x, p.y, p.w, p.h), (0.0, 0.0, 640.0, 427.0), "touch where the game is drawn");

    let set = off_centre_set(true);
    r.set_frame_source("gba", &[set.path().to_path_buf()]);
    let shot = r.render_offscreen(vw, vh, 1.5, &s);
    let p = r.picture(vw, vh, 1.5, &s).unwrap();
    assert_eq!((p.x, p.y, p.w, p.h), (0.0, 26.0, 640.0, 427.0), "centred as without the set");
    assert_eq!(rgb(&shot, 320, 30), (0, 255, 0));
    assert_eq!(rgb(&shot, 320, 451), (0, 255, 0), "the game's last rows, not a band");
}
